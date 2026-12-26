// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every kind of fact on small hand-built documents: where it holds, where it does not, and
//! the edges (lines in a cell, spans, one text in two cells). All text is invented.

mod common;

use common::*;
use rezzer_model::Document;
use scorecard::check::{Place, Verdict, check};
use scorecard::doc::View;
use scorecard::facts::parse;
use serde_json::json;

/// Whether the one fact of `line` holds in `doc`.
fn holds(doc: &Document, line: &str) -> bool {
    outcome(doc, line).0
}

fn outcome(doc: &Document, line: &str) -> (bool, Place) {
    let facts = parse(line).unwrap_or_else(|e| panic!("{line}: {e}"));
    assert_eq!(facts.len(), 1, "{line}");
    let outcome = check(&View::of(doc), &facts[0].fact);
    (outcome.pass(), outcome.place)
}

/// What the read says about the one fact of `line`.
fn verdict(doc: &Document, line: &str) -> Verdict {
    let facts = parse(line).unwrap_or_else(|e| panic!("{line}: {e}"));
    assert_eq!(facts.len(), 1, "{line}");
    check(&View::of(doc), &facts[0].fact).verdict
}

/// Each line with its verdict.
fn judge(doc: &Document, lines: &[(&str, Verdict)]) {
    for (line, want) in lines {
        assert_eq!(verdict(doc, line), *want, "{line}");
    }
}

use Verdict::{Held, Missing, Wrong};

/// Each line with whether it holds.
fn expect(doc: &Document, lines: &[(&str, bool)]) {
    for (line, want) in lines {
        assert_eq!(holds(doc, line), *want, "{line}");
    }
}

fn items() -> Document {
    doc(vec![
        table(
            "p1:t1",
            1,
            &[
                &["Pos", "Artikel", "Menge", "Preis", "Summe"],
                &["1", "Muster A\nblau", "2", "10,00", "20,00"],
                &["2", "Muster B", "2", "1.234,56", "2.469,12"],
                &["", "Summe", "", "", "2.489,12"],
            ],
        ),
        table("p1:t2", 0, &[&["Muster C", "5,00"]]),
    ])
}

#[test]
fn row_texts_stand_in_one_row_in_column_order() {
    expect(
        &items(),
        &[
            ("row: 1 | 2 | 10,00 | 20,00 [table]", true),
            // Other cells may lie between.
            ("row: Pos | Summe [table]", true),
            ("row: Muster B | 2.469,12 [table]", true),
            // One text alone, as a cell.
            ("row: Muster B [table]", true),
            // The column order counts.
            ("row: 20,00 | 10,00 [table]", false),
            ("row: Muster B | 2 | 2 [table]", false),
            // Never over two rows, never over two tables.
            ("row: Muster A blau | 2.469,12 [table]", false),
            ("row: Muster B | 5,00 [table]", false),
            // A text is the whole text of its cell.
            ("row: Muster | 2.469,12 [table]", false),
            ("row: ~Muster | 2.469,12 [table]", true),
            // An amount is compared by value.
            ("row: Muster B | #1234.56 | #2469.12 [table]", true),
            ("row: Muster B | #1234.5 [table]", false),
            // A text that is no cell at all.
            ("row: Fehlt | 2 [table]", false),
        ],
    );
}

#[test]
fn a_cell_keeps_its_lines() {
    let doc = doc(vec![table_of(
        "p1:t1",
        0,
        vec![vec![
            cell("Muster A\nblau"),
            // A break written as text and an empty line.
            json!({ "inlines": [{ "type": "text", "text": "oben<br><br>unten" }],
                    "row_span": 1, "col_span": 1 }),
        ]],
    )]);
    expect(
        &doc,
        &[
            // The whole cell, its lines joined by white space.
            ("row: Muster A blau | oben unten [table]", true),
            ("row: Muster A<br>blau [table]", true),
            // One line of the cell is not the cell.
            ("row: Muster A [table]", false),
            ("row: Muster A@1 | unten@3 [table]", true),
            ("row: blau@2 [table]", true),
            ("row: blau@1 [table]", false),
            ("row: Muster A blau@1 [table]", false),
            ("row: unten@2 [table]", false),
            ("row: unten@9 [table]", false),
            ("row: ~Muster@1 | ~unt@3 [table]", false),
            ("row: ~Muster@1 | ~unten@3 [table]", true),
        ],
    );
}

#[test]
fn one_text_in_two_cells_needs_two_cells() {
    let doc = doc(vec![table(
        "p1:t1",
        0,
        &[&["A", "10,00", "10,00"], &["B", "10,00", "5,00"]],
    )]);
    expect(
        &doc,
        &[
            ("row: A | 10,00 | 10,00 [table]", true),
            ("row: B | 10,00 | 10,00 [table]", false),
            ("same_row: #10 | #10 | A [table]", true),
            ("same_row: #10 | #10 | B [table]", false),
            ("same_row: #5 | B | #10 [table]", true),
        ],
    );
}

#[test]
fn same_row_takes_any_column_order() {
    expect(
        &items(),
        &[
            ("same_row: #20 | ~Muster A | #2 | #10 [table]", true),
            ("same_row: ~Muster B | #2469.12 [table]", true),
            ("same_row: ~Muster A | #2469.12 [table]", false),
            ("same_row: ~Muster C | #2 [table]", false),
        ],
    );
}

#[test]
fn spans_put_a_cell_in_every_row_and_column_it_covers() {
    // | Gruppe (2 rows) | a | 1 |
    // |                 | b | 2 |
    // | Kopf over two columns  | 3 |
    let doc = doc(vec![table_of(
        "p1:t1",
        0,
        vec![
            vec![spanned("Gruppe", 2, 1), cell("a"), cell("1")],
            vec![cell("b"), cell("2")],
            vec![spanned("Kopf", 1, 2), cell("3")],
        ],
    )]);
    expect(
        &doc,
        &[
            ("row: Gruppe | a | 1 [table]", true),
            // The cell that spans down stands in the second row too, left of its cells.
            ("row: Gruppe | b | 2 [table]", true),
            ("row: b | Gruppe [table]", false),
            ("row: Gruppe | 3 [table]", false),
            // `b` is in the second column, under `a`, not in the first.
            ("cell_under: a => b [table]", true),
            ("cell_under: Gruppe => b [table]", false),
            ("cell_under: 1 => 2 [table]", true),
            ("cell_under: 1 => 3 [table]", true),
            // A cell over two columns stands under neither of their headers.
            ("cell_under: a => Kopf [table]", false),
            ("cell_under: Gruppe => Kopf [table]", false),
        ],
    );
}

#[test]
fn not_row_fails_on_a_shared_row_and_on_a_glued_cell() {
    let glued = doc(vec![table("p1:t1", 0, &[&["x", "Muster A Muster B"]])]);
    expect(
        &items(),
        &[
            ("not_row: Muster A | Muster B [table]", true),
            ("not_row: 20,00 | 2.469,12 [table]", true),
            ("not_row: Muster B | 2.469,12 [table]", false),
            // A text that is lost is never a pass.
            ("not_row: Fehlt | Muster B [table]", false),
            ("not_row: Muster B | Fehlt [table]", false),
            // Texts of two tables share no row.
            ("not_row: Muster C | Muster B [table]", true),
        ],
    );
    assert!(!holds(&glued, "not_row: Muster A | Muster B [table]"));
}

#[test]
fn cell_under_goes_by_the_header_row_and_the_column() {
    let unmarked = doc(vec![table(
        "p1:t1",
        0,
        &[&["Name", "Ort"], &["Erika Mustermann", "Musterstadt"]],
    )]);
    let two_heads = doc(vec![table_of(
        "p1:t1",
        2,
        vec![
            vec![spanned("Betrag", 1, 2), cell("Datum")],
            vec![cell("netto"), cell("brutto"), cell("")],
            vec![cell("10,00"), cell("11,90"), cell("01.02.2026")],
        ],
    )]);
    expect(
        &items(),
        &[
            ("cell_under: Preis => 10,00 [table]", true),
            ("cell_under: Preis => #1234.56 [table]", true),
            ("cell_under: Summe => 10,00 [table]", false),
            ("cell_under: Artikel => Muster A blau [table]", true),
            // A cell of the body is no header.
            ("cell_under: Muster B => Summe [table]", false),
            // Not in another table.
            ("cell_under: Preis => 5,00 [table]", false),
        ],
    );
    expect(
        &unmarked,
        &[
            // No header row marked: the first row is one.
            ("cell_under: Ort => Musterstadt [table]", true),
            ("cell_under: Name => Musterstadt [table]", false),
        ],
    );
    expect(
        &two_heads,
        &[
            ("cell_under: Betrag => 10,00 [table]", true),
            ("cell_under: Betrag => 11,90 [table]", true),
            ("cell_under: Betrag => 01.02.2026 [table]", false),
            ("cell_under: brutto => 11,90 [table]", true),
            ("cell_under: netto => 11,90 [table]", false),
            ("cell_under: Datum => 01.02.2026 [table]", true),
            // A header cell of the second header row stands under the first.
            ("cell_under: Betrag => netto [table]", true),
        ],
    );
}

#[test]
fn a_pair_is_a_two_cell_row_or_a_line_of_the_body() {
    let doc = document(
        vec![
            table("p1:t1", 0, &[&["Pers.-Nr.:", "00123"], &["Name", ""]]),
            // A row of four cells in a table read as pairs.
            table(
                "p1:t2",
                0,
                &[
                    &["Eintritt", "01.01.80", "Austritt", "31.12.99"],
                    &["Leer", "", "Kinder", "0,5"],
                ],
            ),
            // The same shape in a plain table is no pair.
            table("p1:t3", 0, &[&["Brutto", "100,00", "Netto", "80,00"]]),
            // Two amounts side by side.
            table("p1:t5", 0, &[&["100,00 EUR", "80,00 EUR"]]),
            // A totals row in a table: a label over two columns and its amount.
            table_of(
                "p1:t4",
                0,
                vec![
                    vec![cell("7%"), cell("160,00"), cell("11,20")],
                    vec![spanned("Summe USt:", 1, 2), cell("75,04 EUR")],
                ],
            ),
            paragraph(
                "p1:b1",
                "Muster GmbH\nUSt-IdNr.: DE000000000\nIBAN DE00 0000 0000",
            ),
            spatial(
                "p1:b2",
                &[&["Gesamt:", "1.234,56"], &["Zahlbar", "30 Tage"]],
                &[],
            ),
            paragraph("p1:b3", "Uhrzeit 10:30"),
        ],
        vec![
            region("p1:t1", "label_value", "rule", "pdf.strips"),
            region("p1:t2", "label_value", "rule", "pdf.strips"),
            region("p1:t3", "table", "rule", "pdf.ruled"),
        ],
        vec![
            field("form[0].Vorname[0]", None, "Erika"),
            field("f2", Some("Nachname:"), "Mustermann"),
        ],
    );
    expect(
        &doc,
        &[
            // A two-cell row; the colon at the end of a label does not count.
            ("pair: Pers.-Nr. == 00123 [pair]", true),
            ("pair: Pers.-Nr.: == 00123 [pair]", true),
            ("pair: 00123 == Pers.-Nr. [pair]", false),
            ("pair: Pers.-Nr. == 0012 [pair]", false),
            // A label with no value is no pair.
            ("pair: Name == 00123 [pair]", false),
            // Side by side in a table read as pairs, by place.
            ("pair: Eintritt == 01.01.80 [pair]", true),
            ("pair: Austritt == 31.12.99 [pair]", true),
            ("pair: 01.01.80 == Austritt [pair]", false),
            ("pair: Kinder == 0,5 [pair]", true),
            ("pair: Leer == Kinder [pair]", false),
            // Not in a table of another kind.
            ("pair: Brutto == 100,00 [pair]", false),
            // Two cells with text in a wider row.
            ("pair: Summe USt == 75,04 EUR [pair]", true),
            ("pair: * == #75.04 [pair]", true),
            ("pair: 7% == 160,00 [pair]", false),
            // Any label is text with a letter and no digit: an amount beside an amount is no
            // pair.
            ("pair: * == #11.2 [pair]", false),
            ("pair: * == #80 [pair]", false),
            // A line `Key: value`, also as one line of a block and in a block kept as laid
            // out.
            ("pair: USt-IdNr. == DE000000000 [pair]", true),
            ("pair: * == DE000000000 [pair]", true),
            ("pair: Gesamt == #1234.56 [pair]", true),
            // No colon, no pair.
            ("pair: IBAN == DE00 0000 0000 [pair]", false),
            ("pair: Zahlbar == 30 Tage [pair]", false),
            // The value is all that follows the colon.
            ("pair: USt-IdNr. == DE [pair]", false),
            ("pair: * == #30 [pair]", false),
            // A form field listed beside the body is no pair: the body must show it.
            ("pair: Vorname == Erika [pair]", false),
            ("pair: Nachname == Mustermann [pair]", false),
            ("pair: f2 == Mustermann [pair]", false),
        ],
    );
}

#[test]
fn a_value_ends_where_the_next_label_starts() {
    let doc = doc(vec![
        paragraph("p1:b1", "Netto: 100,00 Brutto: 119,00"),
        paragraph("p1:b2", "Rabatt: Skonto: 2,50"),
        paragraph("p1:b3", "Name: Erika Mustermann Ort: Musterstadt"),
        paragraph(
            "p1:b4",
            "Menge: 3 Stk Preis: 4,50 EUR Zeit 10:30 Summe: 13,50",
        ),
    ]);
    expect(
        &doc,
        &[
            ("pair: Netto == #100 [pair]", true),
            ("pair: Netto == 100,00 [pair]", true),
            ("pair: Brutto == #119 [pair]", true),
            ("pair: * == #119 [pair]", true),
            // Never the value of the next label.
            ("pair: Netto == #119 [pair]", false),
            ("pair: Netto == ~119,00 [pair]", false),
            ("pair: Netto == ~Brutto [pair]", false),
            ("pair: Netto == 100,00 Brutto: 119,00 [pair]", false),
            // A label with no value takes none from the label after it.
            ("pair: Rabatt == #2.5 [pair]", false),
            ("pair: Rabatt == Skonto [pair]", false),
            ("pair: Skonto == #2.5 [pair]", true),
            // Words alone before another label: where the value ends is not stated, so no
            // part of them is taken as the value or as the label.
            ("pair: Name == Erika [pair]", false),
            ("pair: Name == Erika Mustermann [pair]", false),
            ("pair: Ort == Musterstadt [pair]", false),
            ("pair: Mustermann Ort == Musterstadt [pair]", false),
            // The words after the last digit are the next label.
            ("pair: Menge == #3 [pair]", true),
            ("pair: Menge == #4.5 [pair]", false),
            ("pair: Stk Preis == #4.5 [pair]", true),
            ("pair: Preis == #13.5 [pair]", false),
            // A colon between digits parts nothing: the time is part of the value.
            ("pair: Stk Preis == 4,50 EUR Zeit 10:30 [pair]", true),
            // A contained text stands at the start of the value, an amount is its first.
            ("pair: Stk Preis == ~4,50 EUR [pair]", true),
            ("pair: Stk Preis == ~10:30 [pair]", false),
            ("pair: Stk Preis == #10 [pair]", false),
            ("pair: Summe == #13.5 [pair]", true),
            ("pair: Zeit 10 == #30 [pair]", false),
        ],
    );
}

#[test]
fn a_next_label_without_a_colon_gives_its_value_to_no_other_label() {
    let doc = doc(vec![
        paragraph("p1:b1", "Netto: 100,00 Brutto 119,00"),
        spatial("p1:b2", &[&["Summe:", "1 234,56 EUR", "Rest", "7,00"]], &[]),
    ]);
    expect(
        &doc,
        &[
            ("pair: Netto == #100 [pair]", true),
            ("pair: Netto == #119 [pair]", false),
            ("pair: Netto == ~Brutto [pair]", false),
            ("pair: Netto == ~100,00 [pair]", true),
            ("pair: Netto == ~100,00 Brutto [pair]", true),
            ("pair: Netto == ~119,00 [pair]", false),
            // The whole rest of the line is still the exact value.
            ("pair: Netto == 100,00 Brutto 119,00 [pair]", true),
            ("pair: Netto == 100,00 [pair]", false),
            // The first amount may be groups of three digits.
            ("pair: Summe == #1234.56 [pair]", true),
            ("pair: Summe == #7 [pair]", false),
            ("pair: Summe == ~Rest [pair]", false),
        ],
    );
}

#[test]
fn an_amount_keeps_its_sign_and_reads_as_its_document_reads() {
    let german = doc(vec![table(
        "p1:t1",
        0,
        &[
            &["Gutschrift", "-12,50"],
            &["Menge", "1.234"],
            &["Rest", "5,00-"],
        ],
    )]);
    expect(
        &german,
        &[
            ("pair: Gutschrift == #-12.5 [pair]", true),
            ("pair: Gutschrift == #12.5 [pair]", false),
            ("pair: Rest == #-5 [pair]", true),
            // The document parts decimals with a comma: the point parts thousands.
            ("pair: Menge == #1234 [pair]", true),
            ("pair: Menge == #1.234 [pair]", false),
        ],
    );
    let english = doc(vec![table(
        "p1:t1",
        0,
        &[&["Price", "12.50"], &["Weight", "1.234"]],
    )]);
    expect(
        &english,
        &[
            ("pair: Weight == #1.234 [pair]", true),
            ("pair: Weight == #1234 [pair]", false),
        ],
    );
}

#[test]
fn a_heading_is_a_heading_block_with_this_text() {
    let doc = doc(vec![
        heading("p1:b1", 1, "Entgeltabrechnung"),
        heading("p1:b2", 2, "Bezüge  und\nAbzüge"),
        paragraph("p1:b3", "Kein Titel"),
    ]);
    expect(
        &doc,
        &[
            ("heading: Entgeltabrechnung [heading]", true),
            ("heading: Entgeltabrechnung level 1 [heading]", true),
            ("heading: Entgeltabrechnung level 2 [heading]", false),
            ("heading: Bezüge und Abzüge level 2 [heading]", true),
            ("heading: Bezüge [heading]", false),
            ("heading: Kein Titel [heading]", false),
            ("heading: Fehlt [heading]", false),
        ],
    );
}

#[test]
fn order_goes_by_the_text_of_the_whole_document() {
    let doc = doc(vec![
        paragraph("p1:b1", "Erster Absatz mit Text"),
        table("p1:t1", 0, &[&["Zelle eins", "Zelle zwei"]]),
        paragraph("p1:b2", "Zweiter Absatz, Summe 12,50"),
        paragraph("p1:b3", "Erster Absatz mit Text"),
    ]);
    expect(
        &doc,
        &[
            ("order: Zelle eins << Zelle zwei [order]", true),
            ("order: Zelle zwei << Zelle eins [order]", false),
            ("order: Erster Absatz << Zelle eins [order]", true),
            ("order: Zelle eins << Zweiter Absatz [order]", true),
            // A text that goes on over the end of a block is still text in order.
            ("order: mit Text Zelle << Zweiter [order]", true),
            // A text that stands twice counts by its first place.
            ("order: Zweiter Absatz << Erster Absatz [order]", false),
            ("order: Erster Absatz << Zweiter Absatz [order]", true),
            ("order: Zelle eins << #12.5 [order]", true),
            ("order: #12.5 << Zelle eins [order]", false),
            ("order: Fehlt << Zelle eins [order]", false),
            ("order: Zelle eins << Fehlt [order]", false),
            // Only at word bounds.
            ("order: Zell << Zweiter [order]", false),
        ],
    );
}

#[test]
fn a_text_is_in_one_block_and_rezzers_own_words_are_no_text() {
    let doc = doc(vec![
        json!({ "type": "paragraph", "role": "page",
                "inlines": [{ "type": "status", "text": "Page 1", "color": "grey" }] }),
        json!({ "type": "paragraph", "role": "found-by", "anchor": "p1:b1",
                "inlines": [{ "type": "text", "text": "Found by: Regel" }] }),
        paragraph("p1:b2", "Muster GmbH liefert"),
        paragraph("p1:b3", "die bestellte Ware"),
        table_of(
            "p1:t1",
            0,
            vec![vec![
                cell("in der Zelle"),
                json!({ "inlines": [{ "type": "status", "text": "empty", "color": "grey" }],
                        "row_span": 1, "col_span": 1 }),
            ]],
        ),
        json!({ "type": "list", "ordered": false, "anchor": "p1:b4",
                "items": [[paragraph("p1:b5", "erster Punkt")]] }),
        spatial("p1:b6", &[&["links", "rechts"], &["unten"]], &[]),
    ]);
    expect(
        &doc,
        &[
            ("text: Muster GmbH liefert [text]", true),
            ("text: GmbH [text]", true),
            ("text: in der Zelle [text]", true),
            ("text: erster Punkt [text]", true),
            // Lines of a block kept as laid out are one block.
            ("text: rechts unten [text]", true),
            // Split over two blocks.
            ("text: liefert die bestellte [text]", false),
            // Words Rezzer adds are not text of the file.
            ("text: Page 1 [text]", false),
            ("text: Found by [text]", false),
            ("text: empty [text]", false),
            ("row: in der Zelle | empty [table]", false),
        ],
    );
}

#[test]
fn a_link_has_exactly_this_target() {
    let doc = doc(vec![
        json!({ "type": "paragraph", "anchor": "p1:b1", "inlines": [
            { "type": "text", "text": "siehe " },
            { "type": "link", "target": "https://example.org/a", "internal": false,
              "inlines": [{ "type": "text", "text": "hier" }] }
        ] }),
        spatial("p1:b2", &[&["Kontakt"]], &["mailto:info@example.org"]),
    ]);
    expect(
        &doc,
        &[
            ("link: https://example.org/a [link]", true),
            ("link: mailto:info@example.org [link]", true),
            ("link: https://example.org/ [link]", false),
            ("link: https://example.org/a/b [link]", false),
            // The text of a link is text of its block.
            ("text: siehe hier [text]", true),
        ],
    );
}

#[test]
fn a_fact_stands_in_the_region_of_its_first_text_the_document_holds() {
    let doc = document(
        vec![
            table("p1:t1", 0, &[&["Brutto", "100,00"]]),
            json!({ "type": "list", "ordered": false, "anchor": "p1:b1",
                    "items": [[paragraph("p1:b2", "erster Punkt")]] }),
            paragraph("p1:b3", "ohne Region"),
            spatial("p1:b4", &[&["wie", "gesetzt"]], &["https://example.org/"]),
        ],
        vec![
            region("p1:t1", "label_value", "rule", "pdf.strips"),
            // The list has the region, not the paragraph of its item.
            region("p1:b1", "list", "exact", "given.file_states"),
            region("p1:b4", "spatial", "unsure", "pdf.spatial"),
        ],
        Vec::new(),
    );
    let place = |line: &str| outcome(&doc, line).1.name();
    assert_eq!(place("pair: Brutto == 100,00 [pair]"), "label_value");
    // The first text is nowhere: the second decides.
    assert_eq!(place("row: Fehlt | 100,00 [table]"), "label_value");
    assert_eq!(place("text: erster Punkt [text]"), "list");
    assert_eq!(place("text: ohne Region [text]"), "(no region)");
    assert_eq!(place("text: wie gesetzt [text]"), "spatial");
    assert_eq!(place("link: https://example.org/ [link]"), "spatial");
    assert_eq!(
        place("link: https://example.org/fehlt [link]"),
        "(not found)"
    );
    assert_eq!(place("heading: Fehlt [heading]"), "(not found)");
    assert_eq!(place("pair: * == Fehlt [pair]"), "(not found)");
}

#[test]
fn a_fact_written_twice_counts_once() {
    use scorecard::facts::Class;
    use scorecard::report::score_file;
    use scorecard::split::Half;
    let doc = doc(vec![table("p1:t1", 0, &[&["Brutto", "100,00"]])]);
    // The same fact three times (once written another way), and one that fails twice.
    let facts = parse(
        "pair: Brutto == 100,00 [pair]\npair: Brutto == 100,00 [pair]\n\
         pair:  Brutto  ==  100,00 [pair]\ntext: Fehlt [text]\ntext: Fehlt [text]\n",
    )
    .unwrap();
    let score = score_file("muster.pdf.facts", 1, Half::Dev, &facts, &doc);
    assert_eq!(score.classes[&Class::Pair].total, 1);
    assert_eq!(score.classes[&Class::Pair].passed, 1);
    assert_eq!(score.classes[&Class::Text].total, 1);
    assert_eq!(score.failing.len(), 1);
}

// Held, missing and wrong for every kind. All words are invented.

/// A two-cell table, a line pair and two loose paragraphs.
fn pairs() -> Document {
    doc(vec![
        table("p1:t1", 0, &[&["Colour", "Teal"], &["Size", "Large"]]),
        paragraph("p1:b1", "Shade: Amber"),
        paragraph("p1:b2", "Weight"),
        paragraph("p1:b3", "Heavy"),
    ])
}

#[test]
fn pair_held() {
    judge(
        &pairs(),
        &[
            ("pair: Colour == Teal [pair]", Held),
            ("pair: Shade == Amber [pair]", Held),
        ],
    );
}

#[test]
fn pair_wrong() {
    judge(
        &pairs(),
        &[
            // The label with another value.
            ("pair: Colour == Large [pair]", Wrong),
            ("pair: Shade == Heavy [pair]", Wrong),
            // The value with another label.
            ("pair: Weight == Teal [pair]", Wrong),
            ("pair: Weight == Amber [pair]", Wrong),
        ],
    );
}

#[test]
fn pair_missing() {
    judge(&pairs(), &[("pair: Weight == Heavy [pair]", Missing)]);
}

#[test]
fn pair_lost_is_wrong() {
    judge(
        &pairs(),
        &[
            ("pair: Weight == Feather [pair]", Wrong),
            ("pair: * == Feather [pair]", Wrong),
        ],
    );
}

/// A table with a marked header row and two loose paragraphs.
fn fruit() -> Document {
    doc(vec![
        table(
            "p1:t1",
            1,
            &[&["Name", "Count"], &["Apple", "7"], &["Pear", "9"]],
        ),
        paragraph("p1:b1", "Plum"),
        paragraph("p1:b2", "Fig"),
    ])
}

#[test]
fn row_held() {
    judge(
        &fruit(),
        &[
            ("row: Apple | 7 [table]", Held),
            ("same_row: 9 | Pear [table]", Held),
        ],
    );
}

#[test]
fn row_wrong() {
    judge(
        &fruit(),
        &[
            ("row: Apple | 9 [table]", Wrong),
            ("row: 7 | Apple [table]", Wrong),
            ("same_row: Apple | 9 [table]", Wrong),
            ("row: Apple | Quince [table]", Wrong),
        ],
    );
}

#[test]
fn row_missing() {
    judge(
        &fruit(),
        &[
            ("row: Plum | Fig [table]", Missing),
            ("row: Apple | Plum [table]", Missing),
            ("row: Plum [table]", Missing),
            ("same_row: Plum | Fig [table]", Missing),
        ],
    );
}

#[test]
fn cell_under_held() {
    judge(&fruit(), &[("cell_under: Count => 7 [table]", Held)]);
    // A table that marks no header row has its first row as one.
    let unmarked = doc(vec![table(
        "p1:t1",
        0,
        &[&["Name", "Count"], &["Apple", "7"]],
    )]);
    judge(&unmarked, &[("cell_under: Count => 7 [table]", Held)]);
}

#[test]
fn cell_under_wrong() {
    judge(
        &fruit(),
        &[
            ("cell_under: Count => Apple [table]", Wrong),
            ("cell_under: Count => Quince [table]", Wrong),
        ],
    );
}

#[test]
fn cell_under_missing() {
    judge(
        &fruit(),
        &[
            ("cell_under: Plum => Fig [table]", Missing),
            ("cell_under: Count => Fig [table]", Missing),
        ],
    );
}

#[test]
fn not_row_held() {
    judge(&fruit(), &[("not_row: Apple | 9 [table]", Held)]);
}

#[test]
fn not_row_wrong() {
    judge(
        &fruit(),
        &[
            ("not_row: Apple | 7 [table]", Wrong),
            // A lost text never holds a fact, not even one that says something is not so.
            ("not_row: Apple | Quince [table]", Wrong),
        ],
    );
}

/// A value glued to the label after it on its line, as a reader that joins two runs reads it.
fn glued_pay() -> Document {
    doc(vec![
        table(
            "p1:t1",
            0,
            &[
                &["Brim", "Nay Quill", "", "3"],
                &["Dorn", "1 Tarn", "", "101"],
            ],
        ),
        paragraph("p1:b1", "Wick: 5,00 Moss"),
    ])
}

/// The same lines read right: each text in a cell of its own, and a line `LABEL: VALUE`.
fn apart_pay() -> Document {
    doc(vec![
        table(
            "p1:t1",
            0,
            &[
                &["Brim", "Nay", "Quill", "3"],
                &["Dorn", "1", "Tarn", "101"],
            ],
        ),
        paragraph("p1:b1", "Wick: 5,00"),
        paragraph("p1:b2", "Moss"),
    ])
}

#[test]
fn not_cell_wrong_on_a_value_glued_to_the_next_label() {
    judge(
        &glued_pay(),
        &[
            ("not_cell: Nay | Quill [pair]", Wrong),
            ("not_cell: Quill | Nay [pair]", Wrong),
            ("not_cell: #1 | Tarn [pair]", Wrong),
            // One pair value of a line `LABEL: VALUE` holds both.
            ("not_cell: #5 | Moss [pair]", Wrong),
        ],
    );
}

#[test]
fn not_cell_held_when_both_texts_stand_apart() {
    judge(
        &apart_pay(),
        &[
            ("not_cell: Nay | Quill [pair]", Held),
            ("not_cell: #1 | Tarn [pair]", Held),
            ("not_cell: #5 | Moss [pair]", Held),
            // One row holds both, in two cells: that is no glued cell.
            ("not_cell: Brim | 3 [pair]", Held),
        ],
    );
}

#[test]
fn not_cell_missing_when_a_text_is_lost() {
    judge(
        &apart_pay(),
        &[
            ("not_cell: Nay | Fehlt [pair]", Missing),
            ("not_cell: Fehlt | Quill [pair]", Missing),
        ],
    );
}

#[test]
fn not_cell_reads_back_as_written() {
    let facts = parse("not_cell: ~A b | #1.5 [pair]").unwrap();
    assert_eq!(facts[0].fact.to_string(), "not_cell: ~A b | #1.5 [pair]");
    assert!(facts[0].fact.is_negative());
}

/// A heading and a paragraph.
fn headed() -> Document {
    doc(vec![
        heading("p1:b1", 2, "Overview"),
        paragraph("p1:b2", "Summary"),
    ])
}

#[test]
fn heading_held() {
    judge(
        &headed(),
        &[
            ("heading: Overview [heading]", Held),
            ("heading: Overview level 2 [heading]", Held),
        ],
    );
}

#[test]
fn heading_wrong() {
    judge(
        &headed(),
        &[
            ("heading: Overview level 3 [heading]", Wrong),
            ("heading: Outline [heading]", Wrong),
        ],
    );
}

#[test]
fn heading_missing() {
    judge(
        &headed(),
        &[
            ("heading: Summary [heading]", Missing),
            ("heading: Summary level 2 [heading]", Missing),
        ],
    );
}

#[test]
fn order_held_and_wrong() {
    judge(
        &headed(),
        &[
            ("order: Overview << Summary [order]", Held),
            ("order: Summary << Overview [order]", Wrong),
            ("order: Summary << Summary [order]", Wrong),
            ("order: Outline << Summary [order]", Wrong),
        ],
    );
}

#[test]
fn text_held() {
    judge(&headed(), &[("text: Summary [text]", Held)]);
}

#[test]
fn text_lost_is_wrong() {
    judge(&headed(), &[("text: Outline [text]", Wrong)]);
}

#[test]
fn link_held_and_missing() {
    let linked = doc(vec![spatial(
        "p1:b1",
        &[&["Contact"]],
        &["https://example.org/a"],
    )]);
    judge(
        &linked,
        &[
            ("link: https://example.org/a [link]", Held),
            ("link: https://example.org/b [link]", Missing),
        ],
    );
}

#[test]
fn the_line_pairs_are_read_once_per_view() {
    use scorecard::check::line_pairs_of;
    let view = View::of(&pairs());
    let first = line_pairs_of(&view);
    assert_eq!(first, &[("Shade".to_string(), "Amber".to_string())]);
    // The second call gives the same list, not a new one.
    assert!(std::ptr::eq(first, line_pairs_of(&view)));
}

// A text over adjacent units, hyphens, bullets and a short value in several columns. All
// words are invented.

#[test]
fn a_text_over_two_adjacent_units_is_split_and_missing() {
    let d = doc(vec![table("p1:t1", 0, &[&["Amount due:", "12.34"]])]);
    judge(&d, &[("text: Amount due: 12.34 [text]", Missing)]);
}

#[test]
fn a_split_over_a_row_with_a_third_cell_is_lost() {
    let d = doc(vec![table(
        "p1:t1",
        0,
        &[&["Amount due:", "12.34", "Brim"]],
    )]);
    judge(&d, &[("text: Amount due: 12.34 [text]", Wrong)]);
}

#[test]
fn a_text_glued_to_other_text_is_still_lost() {
    let d = doc(vec![
        paragraph("p1:b1", "Filed as"),
        paragraph("p1:b2", "alone, b Further sums"),
    ]);
    judge(&d, &[("text: ~Filed as alone, [text]", Wrong)]);
}

#[test]
fn a_whole_block_must_end_where_the_term_ends() {
    let ends = doc(vec![
        paragraph("p1:b1", "Swirl"),
        paragraph("p1:b2", "Lorem ipsum dolor sit amet"),
    ]);
    judge(
        &ends,
        &[("text: Swirl Lorem ipsum dolor sit amet [text]", Missing)],
    );
    let runs_on = doc(vec![
        paragraph("p1:b1", "Swirl"),
        paragraph("p1:b2", "Lorem ipsum dolor sit amet more"),
    ]);
    judge(
        &runs_on,
        &[("text: Swirl Lorem ipsum dolor sit amet [text]", Wrong)],
    );
}

#[test]
fn a_long_lead_may_end_inside_its_last_unit() {
    let d = doc(vec![
        paragraph("p1:b1", "Wimble trent sorrow quell"),
        paragraph(
            "p1:b2",
            "dorn brask varrow plinth zimble fenwick and so it goes",
        ),
    ]);
    judge(
        &d,
        &[(
            "text: ~Wimble trent sorrow quell dorn brask varrow plinth zimble fenwick [text]",
            Missing,
        )],
    );
}

#[test]
fn a_soft_hyphen_and_a_line_end_hyphen_read_alike() {
    use scorecard::text::{norm, norm_truth};
    let cell = doc(vec![table("p1:t1", 0, &[&["QUILL-\nWORK"]])]);
    judge(&cell, &[("row: QUILL-WORK [table]", Held)]);
    let lines = doc(vec![paragraph("p1:b1", "the quill-\nwork goes on")]);
    judge(
        &lines,
        &[
            ("text: the quill\u{AD} work goes on [text]", Held),
            ("text: the quill-work goes on [text]", Held),
        ],
    );
    assert_eq!(norm("a - b"), "a - b");
    // The truth: a soft hyphen inside a word broke nothing; one before a space or at the end
    // broke the word there and is kept as the mark.
    assert_eq!(norm_truth("mid\u{AD}way"), "midway");
    assert_eq!(norm_truth("quill\u{AD} work"), "quill\u{AD}work");
    assert_eq!(norm_truth("quill\u{AD}"), "quill\u{AD}");
    // A read keeps what it wrote.
    assert_eq!(norm("quill\u{AD} work"), "quill\u{AD} work");
}

/// A word the source broke with a soft hyphen holds joined and with a hyphen, and in no other
/// way: not parted by a space, not with the soft hyphen written.
#[test]
fn a_word_broken_by_a_soft_hyphen_holds_joined_or_hyphened() {
    let truth = [
        "text: the quill\u{AD} work goes on [text]",
        "row: Brand\u{AD} halter | twelve [table]",
        "pair: Quill\u{AD} anteil: == 12 [pair]",
    ];
    let read = |word: &str| {
        doc(vec![
            paragraph("p1:b1", &format!("the {} goes on", word.to_lowercase())),
            table(
                "p1:t1",
                0,
                &[&[
                    &word.replace("quill", "Brand").replace("work", "halter"),
                    "twelve",
                ]],
            ),
            paragraph(
                "p1:b2",
                &format!(
                    "{}: 12",
                    word.replace("quill", "Quill").replace("work", "anteil")
                ),
            ),
        ])
    };
    for (word, want) in [
        ("quillwork", Held),
        ("quill-work", Held),
        ("quill-\nwork", Held),
        ("quill work", Missing),
        ("quill\u{AD}work", Missing),
        ("quill\u{AD} work", Missing),
        ("quill\u{AD}\nwork", Missing),
        ("quill_work", Missing),
    ] {
        let d = read(word);
        for line in truth {
            // A label and its value are read on one line only.
            if word.contains('\n') && line.starts_with("pair:") {
                continue;
            }
            assert_eq!(verdict(&d, line) == Held, want == Held, "{word:?}: {line}");
        }
    }
    // A text compared by its start that the truth cut at the break: the word goes on after
    // the cut, joined or with a hyphen; nothing else holds it, not the end of a block.
    for (text, want) in [
        ("the quillwork goes on", true),
        ("the quill-work goes on", true),
        ("the quill-", false),
        ("the quill", false),
        ("the quill- und ink", false),
        ("the quill- work goes on", false),
        ("the quill work goes on", false),
        ("the quill\u{AD}work goes on", false),
        ("the quill\u{AD} work goes on", false),
    ] {
        let d = doc(vec![
            paragraph("p1:b1", text),
            paragraph("p1:b2", "and ink lay on the desk"),
        ]);
        for line in [
            "order: ~the quill\u{AD} << ~and ink lay [order]",
            "text: ~the quill\u{AD} [text]",
        ] {
            assert_eq!(verdict(&d, line) == Held, want, "{text:?}: {line}");
        }
    }
    // A read that splits the word over two blocks: the order of the cut text is wrong.
    let split = doc(vec![
        paragraph("p1:b1", "the quill"),
        paragraph("p1:b2", "work goes on"),
        paragraph("p1:b3", "and ink lay on the desk"),
    ]);
    assert_eq!(
        verdict(&split, "order: ~the quill\u{AD} << ~and ink lay [order]"),
        Wrong
    );
    assert_ne!(verdict(&split, "text: ~the quill\u{AD} [text]"), Held);
    // A fact that says two texts are no one cell: a joined read that puts them in one cell
    // is wrong, not missing (the joined way's texts stand there).
    let joined = doc(vec![table("p1:t1", 0, &[&["quillwork twelve"]])]);
    assert_eq!(
        verdict(&joined, "not_cell: quill\u{AD} work | twelve [table]"),
        Wrong
    );
    // A fact with no soft hyphen is read one way only.
    let d = read("quillwork");
    assert_ne!(verdict(&d, "text: the quill-work goes on [text]"), Held);
}

#[test]
fn a_leading_bullet_is_no_text() {
    use scorecard::text::norm;
    let d = doc(vec![
        json!({ "type": "list", "ordered": false, "anchor": "p1:b1",
        "items": [[paragraph("p1:b2", "Guide 17")]] }),
    ]);
    judge(&d, &[("text: \u{2022} Guide 17 [text]", Held)]);
    assert_eq!(norm("a \u{2022} b"), "a \u{2022} b");
}

#[test]
fn cell_under_a_value_in_two_columns_is_wrong() {
    // The header and the value are cells of one table, and no cell under the header holds
    // the value: the read says otherwise, however often the value stands.
    let twice = doc(vec![table(
        "p1:t1",
        1,
        &[&["Test A", "Test B", "Test C"], &["", "7.", "7."]],
    )]);
    judge(&twice, &[("cell_under: Test A => 7. [table]", Wrong)]);
    let once = doc(vec![table(
        "p1:t1",
        1,
        &[&["Test A", "Test B"], &["", "7."]],
    )]);
    judge(&once, &[("cell_under: Test A => 7. [table]", Wrong)]);
}

#[test]
fn a_word_broken_at_the_end_of_a_unit_is_split() {
    // A line-end hyphen joins the next block as it joins the next line (see `norm`).
    let d = doc(vec![
        paragraph("p1:b1", "BRIM QUILL-"),
        paragraph("p1:b2", "WORK"),
        paragraph("p1:b3", "Fenwick"),
    ]);
    judge(
        &d,
        &[
            ("text: BRIM QUILL-WORK [text]", Missing),
            ("row: BRIM QUILL-WORK | Fenwick [table]", Missing),
        ],
    );
}

#[test]
fn not_row_on_a_split_text_is_missing() {
    // No row holds both: the read does not say them as one text, so it does not say the fact.
    let d = doc(vec![
        paragraph("p1:b1", "(1A) Varrow pay to"),
        paragraph("p1:b2", "the plinth"),
        paragraph("p1:b3", "Dorn"),
    ]);
    judge(
        &d,
        &[("not_row: Dorn | Varrow pay to the plinth [table]", Missing)],
    );
}

#[test]
fn a_label_cut_over_two_rows_is_lost_for_a_row() {
    // The read cuts the label over two rows and sets its second half beside the value.
    let d = doc(vec![table(
        "p1:t1",
        0,
        &[&["Brim", "Amount"], &["due", "12.34"]],
    )]);
    judge(
        &d,
        &[
            ("row: Amount due | 12.34 [table]", Wrong),
            // As a text it stands, cut over cells: missing.
            ("text: Amount due 12.34 [text]", Missing),
        ],
    );
}

#[test]
fn not_row_with_the_head_of_a_text_in_a_row_is_wrong() {
    // A row holds Dorn and the head of the other text.
    let cut = doc(vec![table(
        "p1:t1",
        0,
        &[&["Dorn", "Varrow pay to"], &["the plinth", ""]],
    )]);
    judge(
        &cut,
        &[("not_row: Dorn | Varrow pay to the plinth [table]", Wrong)],
    );
    let out_of_table = doc(vec![
        table("p1:t1", 0, &[&["Dorn", "Varrow pay to"]]),
        paragraph("p1:b1", "the plinth"),
    ]);
    judge(
        &out_of_table,
        &[("not_row: Dorn | Varrow pay to the plinth [table]", Wrong)],
    );
}

#[test]
fn a_text_cut_into_two_cells_is_lost_for_a_structure_fact() {
    // A structure fact names a cell by its whole text: a read that has it only cut into two
    // cells has no such cell. A text fact takes the cut as missing.
    let d = doc(vec![table(
        "p1:t1",
        1,
        &[&["Brim", ""], &["Amount due:", "12.34"]],
    )]);
    judge(
        &d,
        &[
            ("cell_under: Brim => Amount due: 12.34 [table]", Wrong),
            ("row: Amount due: 12.34 [table]", Wrong),
            ("text: Amount due: 12.34 [text]", Missing),
        ],
    );
}

/// A table under one wide title: `rows` below it, the title as wide as the longest of them.
fn titled_table(anchor: &str, title: &str, rows: &[&[&str]]) -> serde_json::Value {
    let wide = rows.iter().map(|r| r.len()).max().unwrap_or(1) as u32;
    let mut all = vec![vec![spanned(title, 1, wide)]];
    all.extend(
        rows.iter()
            .map(|r| r.iter().map(|c| cell(c)).collect::<Vec<_>>()),
    );
    table_of(anchor, 1, all)
}

/// A document of one [`titled_table`].
fn titled(title: &str, rows: &[&[&str]]) -> Document {
    doc(vec![titled_table("p1:t1", title, rows)])
}

/// `rows` as a table with no header, under a heading of the title.
fn below_a_heading(title: &str, rows: &[&[&str]]) -> Document {
    doc(vec![heading("p1:b1", 2, title), table("p1:t1", 0, rows)])
}

/// The fact the tests of a value beside its label ask for.
const BESIDE: &str = "cell_under: Brim Test => Quill Mark: 12 of 15 [table]";

#[test]
fn a_value_cut_from_its_label_is_missing_without_a_table_that_says_otherwise() {
    // The title stands over the table as a heading.
    let shapes: [&[&[&str]]; 4] = [
        &[&["Quill Mark:", "12 of 15"]],
        &[&["19.", "Quill Mark:", "12 of 15", "Fenwick"]],
        &[&["Quill Mark:", "", "12 of 15"]],
        &[&["Fenwick", ""], &["Quill Mark:", "12 of 15"]],
    ];
    for rows in shapes {
        let d = below_a_heading("Brim Test", rows);
        assert_eq!(verdict(&d, BESIDE), Missing, "{rows:?}");
    }
    // The known limit: the table of the header has neither the label nor the value, and the
    // title over the pair is not looked at.
    let right: &[&[&str]] = &[&["Quill Mark:", "12 of 15"]];
    let brim = titled_table("p1:t1", "Brim Test", &[&["Mark:", "7 of 15"]]);
    for other in [
        table("p1:t2", 0, right),
        titled_table("p1:t2", "Dorn Test", right),
    ] {
        judge(&doc(vec![brim.clone(), other]), &[(BESIDE, Missing)]);
    }
    // A header that is lost stays lost.
    judge(&doc(vec![table("p1:t2", 0, right)]), &[(BESIDE, Wrong)]);
}

#[test]
fn a_value_cut_from_its_label_is_never_held() {
    let shapes: [&[&[&str]]; 4] = [
        &[&["Quill Mark:", "12 of 15"]],
        &[&["Quill Mark:", "", "12 of 15"]],
        &[&["Quill Mark:", "12 of 15", "Dorn Mark:", "7"]],
        &[&["Quill Mark:", "12 of 15"], &["Quill Mark:", "9 of 10"]],
    ];
    for rows in shapes {
        assert_eq!(
            verdict(&titled("Brim Test", rows), BESIDE),
            Wrong,
            "{rows:?}"
        );
    }
}

#[test]
fn a_value_that_is_not_right_beside_its_label_is_lost() {
    let shapes: [&[&[&str]]; 10] = [
        // In another row.
        &[&["Quill Mark:", ""], &["", "12 of 15"]],
        &[&["Quill Mark:", "9 of 10"], &["Dorn Mark:", "12 of 15"]],
        // Beside another label, or a text that is no label.
        &[&["Mark:", "12 of 15"]],
        &[&["Second Quill Mark:", "12 of 15"]],
        &[&["Quill Mark", "12 of 15"]],
        // A filled cell between them, or swapped.
        &[&["Quill Mark:", "Fenwick", "12 of 15"]],
        &[&["12 of 15", "Quill Mark:"]],
        // Another value that holds the value, or a part of the value.
        &[&["Quill Mark:", "12 of 15 Fenwick"]],
        &[&["Quill Mark:", "of 15"]],
        &[&["Quill Mark:", "12", "of 15"]],
    ];
    for rows in shapes {
        for d in [
            titled("Brim Test", rows),
            below_a_heading("Brim Test", rows),
        ] {
            assert_eq!(verdict(&d, BESIDE), Wrong, "{rows:?}");
        }
    }
}

#[test]
fn a_right_pair_in_another_table_does_not_hide_a_wrong_one() {
    let right: &[&[&str]] = &[&["Quill Mark:", "12 of 15"]];
    let under_brim: [&[&[&str]]; 7] = [
        &[&["Quill Mark:", "9 of 10"]],
        &[&["Quill Mark", "9 of 10"]],
        &[&["Quill Mark (max): 9 of 10", ""]],
        &[&["12 of 15", "Quill Mark:"]],
        &[&["Dorn Mark:", "12 of 15"]],
        &[&["Fenwick 12 of 15", "7"]],
        right,
    ];
    // Also a header glued to another title names its table.
    for title in ["Brim Test", "Brim Test Dorn Test", "Dorn Test: Brim Test"] {
        for rows in under_brim {
            let brim = titled_table("p1:t1", title, rows);
            let other = table("p1:t2", 0, right);
            for tables in [[brim.clone(), other.clone()], [other, brim]] {
                let mut body = vec![heading("p1:b1", 2, "Brim Test")];
                body.extend(tables);
                assert_eq!(verdict(&doc(body), BESIDE), Wrong, "{title}: {rows:?}");
            }
        }
    }
    // A longer word is not the title.
    let d = doc(vec![
        heading("p1:b1", 2, "Brim Test"),
        titled_table("p1:t1", "Brim Tests", &[&["Quill Mark:", "9 of 10"]]),
        table("p1:t2", 0, right),
    ]);
    judge(&d, &[(BESIDE, Missing)]);
}

#[test]
fn a_part_title_does_not_part_a_whole_value_from_its_header() {
    // The same label in each part of one test.
    let d = doc(vec![table_of(
        "p1:t1",
        1,
        vec![
            vec![spanned("Brim Test", 1, 2)],
            vec![spanned("Scenario 1", 1, 2)],
            vec![cell("5."), cell("Quill Mark: 9 of 10")],
            vec![spanned("Scenario 2", 1, 2)],
            vec![cell("6."), cell("Quill Mark: 12 of 15")],
        ],
    )]);
    judge(&d, &[(BESIDE, Held)]);
}

#[test]
fn only_a_whole_text_with_one_label_colon_may_be_cut_into_two_cells() {
    let d = below_a_heading(
        "Brim Test",
        &[
            &["Quill Mark:", "12 of 15"],
            &["Start: Fenwick:", "7"],
            &["Start:", "Fenwick: 7"],
            &["Begin:", "10:30"],
            &["10:", "45"],
        ],
    );
    judge(
        &d,
        &[
            (
                "cell_under: Brim Test => ~Quill Mark: 12 of 15 [table]",
                Wrong,
            ),
            (
                "cell_under: Brim Test => Quill Mark: 12 of 15@1 [table]",
                Wrong,
            ),
            // Which of two colons parts the label is not known.
            ("cell_under: Brim Test => Start: Fenwick: 7 [table]", Wrong),
            // The colon of a time parts nothing.
            ("cell_under: Brim Test => Begin: 10:30 [table]", Missing),
            ("cell_under: Brim Test => 10:45 [table]", Wrong),
        ],
    );
}

#[test]
fn a_row_fact_still_asks_for_label_and_value_in_one_cell() {
    // A row fact names the cells of a row: a row with one cell more is another row.
    let d = doc(vec![table(
        "p1:t1",
        0,
        &[&["Fenwick", "Quill Mark:", "12 of 15"], &["Dorn", "", ""]],
    )]);
    judge(
        &d,
        &[
            ("row: Fenwick | Quill Mark: 12 of 15 [table]", Wrong),
            ("same_row: Fenwick | Quill Mark: 12 of 15 [table]", Wrong),
            ("not_row: Dorn | Quill Mark: 12 of 15 [table]", Wrong),
            // Nor is a header read out of two cells.
            ("cell_under: Quill Mark: 12 of 15 => Dorn [table]", Wrong),
        ],
    );
    // The text stands whole outside the table: the two cells beside Fenwick are not its cell,
    // so the table does not contradict the row.
    let outside = doc(vec![
        paragraph("p1:b1", "Quill Mark: 12 of 15"),
        table("p1:t1", 0, &[&["Fenwick", "Quill Mark:", "12 of 15"]]),
    ]);
    judge(
        &outside,
        &[("row: Fenwick | Quill Mark: 12 of 15 [table]", Missing)],
    );
}

#[test]
fn a_suspended_hyphen_stays_apart() {
    use scorecard::text::norm;
    // A hyphen and a space inside one line are text: only a line or block end joins.
    assert_eq!(norm("Brim- und Quill"), "Brim- und Quill");
    let glued = doc(vec![paragraph("p1:b1", "Brim-und Quill")]);
    judge(&glued, &[("text: Brim- und Quill [text]", Wrong)]);
    let apart = doc(vec![paragraph("p1:b1", "Brim- und Quill")]);
    judge(&apart, &[("text: Brim- und Quill [text]", Held)]);
}

#[test]
fn a_list_item_is_matched_with_and_without_its_number() {
    let d = doc(vec![list(
        "p1:l1",
        Some(16),
        &["Plain wages", "Brim share"],
    )]);
    judge(
        &d,
        &[
            ("text: 16. Plain wages [text]", Held),
            ("text: Plain wages [text]", Held),
            ("text: 17. Brim share [text]", Held),
            // The read gives another number: it says something else.
            ("text: 1. Plain wages [text]", Wrong),
            ("order: 16. Plain wages << 17. Brim share [order]", Held),
        ],
    );
    // A bullet list gives no number.
    let bullets = doc(vec![list("p1:l1", None, &["Plain wages"])]);
    judge(
        &bullets,
        &[
            ("text: Plain wages [text]", Held),
            ("text: 1. Plain wages [text]", Wrong),
        ],
    );
    // A term that names a line is compared with that line alone.
    let lined = doc(vec![list("p1:l1", Some(3), &["Plain wages\nof the yard"])]);
    judge(
        &lined,
        &[
            ("text: 3. Plain wages of the yard [text]", Held),
            ("text: Plain wages of the yard [text]", Held),
        ],
    );
}

#[test]
fn a_table_text_with_a_number_is_missing_beside_a_list_item() {
    let d = doc(vec![
        list("p1:l1", Some(1), &["Period"]),
        paragraph("p1:b1", "from - to"),
    ]);
    judge(&d, &[("row: 1. Period | from - to [table]", Missing)]);
}

#[test]
fn a_closing_parenthesis_number_reads_as_a_point() {
    use scorecard::text::norm;
    assert_eq!(norm("22) Ink"), "22. Ink");
    assert_eq!(norm("123456789) Ink"), "123456789. Ink");
    // Ten digits, no space after it, a letter or text before it: no list number.
    assert_eq!(norm("1234567890) Ink"), "1234567890) Ink");
    assert_eq!(norm("22)Ink"), "22)Ink");
    assert_eq!(norm("a) Ink"), "a) Ink");
    assert_eq!(norm("Ink 22) Ink"), "Ink 22) Ink");
    // A list label and a cell that prints the number with a parenthesis compare alike.
    let d = doc(vec![
        list("p1:l1", Some(22), &["Ink"]),
        table("p1:t1", 0, &[&["22) Ink", "Quill"]]),
    ]);
    judge(
        &d,
        &[
            ("text: 22) Ink [text]", Held),
            ("row: 22. Ink | Quill [table]", Held),
        ],
    );
}

#[test]
fn a_list_number_is_no_amount_and_no_text_of_its_own() {
    // The amount 10 is lost; only an item numbered 10 stands.
    let d = doc(vec![
        list("p1:l1", Some(10), &["Plain wages"]),
        table("p1:t1", 0, &[&["Brim", "7"]]),
    ]);
    judge(
        &d,
        &[
            ("text: #10 [text]", Wrong),
            ("text: 10. [text]", Wrong),
            ("not_row: Brim | #10 [table]", Wrong),
            ("not_row: Brim | 10. [table]", Wrong),
            ("order: #10 << Brim [order]", Wrong),
            ("order: 10. << Brim [order]", Wrong),
            ("row: Brim | #10 [table]", Wrong),
            ("row: Brim | 10. [table]", Wrong),
            // A fact that names the item's text with its number still sees it.
            ("text: 10. Plain wages [text]", Held),
            ("not_row: 10. Plain wages | Brim [table]", Held),
            ("order: 10. Plain wages << Brim [order]", Held),
        ],
    );
    // A lost cell value that is a bare number is not found in a list label.
    let d = doc(vec![
        list("p1:l1", Some(1), &["Plain wages"]),
        table("p1:t1", 1, &[&["Brim"], &["Quill"]]),
    ]);
    judge(
        &d,
        &[
            ("cell_under: Brim => 1. [table]", Wrong),
            ("cell_under: Brim => #1 [table]", Wrong),
        ],
    );
    // An order term that is only the number of an item is not found in its label.
    let d = doc(vec![
        list("p1:l1", Some(3), &["Plain wages"]),
        paragraph("p1:b1", "Brim"),
    ]);
    judge(&d, &[("order: 3. << Brim [order]", Wrong)]);
}

// A table kept as laid out, aligned, one block a line: a cell of several lines stands down one
// stack of pieces. All words are invented.

/// A cell of three lines beside a cell of one line, and a short piece under that one.
fn kept_grid() -> Document {
    doc(laid_run(
        "p1:b1",
        &[
            &[(0, "Mark if"), (20, "(a) Aye")],
            &[(0, "kept by"), (20, "(b) Bee")],
            &[(0, "you"), (40, "Brim")],
        ],
    ))
}

#[test]
fn a_cell_text_down_one_stack_is_missing_not_lost() {
    judge(
        &kept_grid(),
        &[("text: Mark if kept by you [text]", Missing)],
    );
}

#[test]
fn a_stack_never_makes_a_fact_held() {
    judge(
        &kept_grid(),
        &[
            ("text: Mark if kept by you [text]", Missing),
            (
                "row: Mark if kept by you | (a) Aye (b) Bee [table]",
                Missing,
            ),
            ("cell_under: Mark if kept by you => Brim [table]", Missing),
        ],
    );
}

#[test]
fn a_term_may_start_at_a_later_piece_of_its_stack() {
    judge(
        &kept_grid(),
        &[
            ("text: kept by you [text]", Missing),
            ("text: (b) Bee [text]", Held),
            // A whole text still ends where a piece ends.
            ("text: Mark if kept [text]", Wrong),
            ("text: ~Mark if kept [text]", Missing),
        ],
    );
}

/// A side note laid out in its column beside a column of heads, each head of one or more
/// lines; the lines of the two columns interleave, so some lines have text in one column only.
fn noted_heads() -> Document {
    doc(laid_run(
        "p1:b1",
        &[
            &[(0, "Brood"), (30, "Kin 1")],
            &[(0, "(see notes)"), (14, "(1) First tag")],
            &[(14, "(2) Last tag")],
            &[(0, "Should many"), (14, "(3) Mark")],
            &[(0, "wards appear,"), (14, "sign")],
            &[(0, "see notes")],
            &[(14, "(5) Tick if")],
            &[(0, "and tick"), (14, "dwelt here")],
            &[(0, "there")],
            &[(14, "half year")],
        ],
    ))
}

#[test]
fn a_line_with_text_only_in_another_column_does_not_break_a_stack() {
    judge(
        &noted_heads(),
        &[
            (
                "text: ~Should many wards appear, see notes and tick there [text]",
                Missing,
            ),
            ("text: (3) Mark sign [text]", Missing),
            ("text: (5) Tick if dwelt here half year [text]", Missing),
            ("text: ~Brood (see notes) [text]", Missing),
        ],
    );
}

/// The lines of `noted_heads` read as paragraphs, line by line: the side note mixed into the
/// heads.
fn mixed_heads() -> Document {
    doc(vec![
        paragraph(
            "p1:b1",
            "Brood Kin 1 (see notes) (1) First tag (2) Last tag Should many (3) Mark",
        ),
        paragraph("p1:b2", "wards appear, sign"),
        paragraph("p1:b3", "and tick dwelt here"),
    ])
}

#[test]
fn not_cell_wrong_when_one_paragraph_holds_both() {
    judge(
        &mixed_heads(),
        &[
            ("not_cell: ~Should many | ~(3) Mark [table]", Wrong),
            ("not_cell: ~and tick | ~dwelt here [table]", Wrong),
            ("not_cell: ~Brood | ~Kin 1 [table]", Wrong),
            // Two paragraphs: apart.
            ("not_cell: ~Should many | ~dwelt here [table]", Held),
            ("not_cell: ~Should many | ~Fehlt [table]", Missing),
        ],
    );
}

#[test]
fn not_cell_sees_no_paragraph_in_a_laid_out_line() {
    // A line kept as laid out holds both in two columns: no paragraph, no cell.
    judge(
        &noted_heads(),
        &[
            ("not_cell: ~Should many | ~(3) Mark [table]", Held),
            ("not_cell: ~and tick | ~dwelt here [table]", Held),
        ],
    );
}

#[test]
fn a_row_over_a_laid_out_run_is_missing() {
    judge(
        &kept_grid(),
        &[
            (
                "row: Mark if kept by you | (a) Aye (b) Bee [table]",
                Missing,
            ),
            (
                "same_row: (a) Aye (b) Bee | Mark if kept by you [table]",
                Missing,
            ),
        ],
    );
}

#[test]
fn a_stack_needs_a_run_of_blocks_in_one_grid() {
    // The same lines as blocks that are no run (no grid): no stack, the cell's text is lost.
    let lone = doc(vec![
        spatial("p1:b1", &[&["Mark if", "(a) Aye"]], &[]),
        spatial("p1:b2", &[&["kept by", "(b) Bee"]], &[]),
        spatial("p1:b3", &[&["you", "", "Brim"]], &[]),
    ]);
    judge(&lone, &[("text: Mark if kept by you [text]", Wrong)]);
}
