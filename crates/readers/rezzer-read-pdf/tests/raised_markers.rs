// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A raised marker right after a number is never read into the number: `100` with a raised
//! `1` is `100 1`, never the other number `1001`, in running text, a list item, a heading and a
//! table cell alike. With no legend on the page the marker is written apart after one space,
//! as a reference whose note is not written is; a legend that explains it makes it a footnote
//! reference. A raised ordinal (`21st`) and a raised power after a unit (`9 m2`) stay with
//! their word.

mod common;

use common::{Page, helvetica_width, markdown, pdf, read, show};
use rezzer_model::{Block, Inline, plain_text};

/// The text runs of one line from `x` on at `y`: each part in a size of 10 points, and each
/// raised part after it in 6 points, 3.5 points higher.
fn line_with_raised(font: &str, size: f32, x: f32, y: f32, parts: &[(&str, &str)]) -> String {
    let mut c = String::new();
    let mut x = x;
    for (text, raised) in parts {
        c += &show(font, size, x, y, text);
        x += width(font, text, size);
        if !raised.is_empty() {
            let small = 0.6 * size;
            c += &show(font, small, x, y + 0.35 * size, raised);
            x += width(font, raised, small);
        }
    }
    c
}

/// The width of `text` in the face of `font` at `size` (the bold face is a little wider).
fn width(font: &str, text: &str, size: f32) -> f32 {
    let w = helvetica_width(text, size);
    if font == "F2" { 1.06 * w } else { w }
}

/// Every block of the read, sections walked into, lists with their items.
fn blocks(out: &rezzer_model::ReadOutcome) -> Vec<&Block> {
    fn walk<'a>(blocks: &'a [Block], out: &mut Vec<&'a Block>) {
        for b in blocks {
            out.push(b);
            match b {
                Block::Section { blocks, .. }
                | Block::Quote { blocks, .. }
                | Block::Callout { blocks, .. } => walk(blocks, out),
                Block::List { items, .. } => {
                    for item in items {
                        walk(item, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut all = Vec::new();
    walk(&out.document.body, &mut all);
    all
}

/// The plain text of each paragraph of the read (no page marker).
fn paragraphs(out: &rezzer_model::ReadOutcome) -> Vec<String> {
    blocks(out)
        .into_iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, role, .. } if role.as_deref() != Some("page") => {
                Some(plain_text(inlines))
            }
            _ => None,
        })
        .collect()
}

/// The plain text of each heading of the read.
fn headings(out: &rezzer_model::ReadOutcome) -> Vec<String> {
    blocks(out)
        .into_iter()
        .filter_map(|b| match b {
            Block::Heading { inlines, .. } => Some(plain_text(inlines)),
            _ => None,
        })
        .collect()
}

/// The plain text of each item of each list of the read.
fn items(out: &rezzer_model::ReadOutcome) -> Vec<String> {
    blocks(out)
        .into_iter()
        .filter_map(|b| match b {
            Block::List { items, .. } => Some(items),
            _ => None,
        })
        .flatten()
        .map(|item| {
            item.iter()
                .filter_map(|b| match b {
                    Block::Paragraph { inlines, .. } => Some(plain_text(inlines)),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// The texts of the cells of every table of the read, row by row.
fn cells(out: &rezzer_model::ReadOutcome) -> Vec<Vec<String>> {
    blocks(out)
        .into_iter()
        .filter_map(|b| match b {
            Block::Table { rows, .. } => Some(rows),
            _ => None,
        })
        .flatten()
        .map(|row| row.iter().map(|c| plain_text(&c.inlines)).collect())
        .collect()
}

/// A paragraph line with a raised marker after an amount, a raised ordinal after a day and a
/// raised power after a unit: the marker is written apart, the ordinal and the power stay.
#[test]
fn a_raised_marker_after_a_number_in_running_text_reads_apart() {
    let c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("The mill sold 100", "1"),
            (" crates on the 21", "st"),
            (" of the yard of 9 m", "2"),
            (" and more.", ""),
        ],
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        paragraphs(&out),
        ["The mill sold 100 1 crates on the 21st of the yard of 9 m2 and more."],
        "{}",
        markdown(&out)
    );
}

/// A star after an amount is a marker too: written apart.
#[test]
fn a_raised_star_after_a_number_reads_apart() {
    let c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[("The mill sold 250", "*"), (" crates of plums.", "")],
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        paragraphs(&out),
        ["The mill sold 250 * crates of plums."],
        "{}",
        markdown(&out)
    );
}

/// The numbered items of a list, the first with a raised marker after its year: the item keeps
/// its year and the marker stands apart.
#[test]
fn a_raised_marker_after_a_number_in_a_list_item_reads_apart() {
    let mut c = show("F1", 10.0, 72.0, 760.0, "Zorbel list");
    c += &line_with_raised(
        "F1",
        10.0,
        72.0,
        730.0,
        &[("1. Plums picked in 2025", "3"), (" by hand", "")],
    );
    c += &show("F1", 10.0, 72.0, 716.0, "2. Pears picked in 2024 by hand");
    c += &show("F1", 10.0, 72.0, 702.0, "3. Quinces picked in 2023 by hand");
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = items(&out);
    assert!(
        found.iter().any(|i| i == "Plums picked in 2025 3 by hand"),
        "{found:?}\n{}",
        markdown(&out)
    );
}

/// A bold heading over prose that ends with a number and a raised marker: the heading keeps its
/// number, the marker stands apart.
#[test]
fn a_raised_marker_after_a_number_in_a_heading_reads_apart() {
    let mut c = line_with_raised("F2", 16.0, 72.0, 760.0, &[("Harvest 2026", "4")]);
    for (k, line) in [
        "The mill takes in plums and pears from the farms of the valley and",
        "sells them at the market in town on every day of the week but one.",
        "The carts leave the yard at dawn and come back late in the evening.",
    ]
    .iter()
    .enumerate()
    {
        c += &show("F1", 10.0, 72.0, 730.0 - 12.0 * k as f32, line);
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(headings(&out), ["Harvest 2026 4"], "{}", markdown(&out));
}

/// A table of three columns with no rules, its columns set apart by wide gaps: a raised marker
/// after a count in a cell stands apart from it.
#[test]
fn a_raised_marker_after_a_number_in_an_unruled_cell_reads_apart() {
    let rows = [
        ["Fruit", "Crates", "Price"],
        ["Plums", "100", "1.20"],
        ["Pears", "12", "0.80"],
        ["Quinces", "7", "2.05"],
    ];
    let mut c = String::new();
    for (r, row) in rows.iter().enumerate() {
        let y = 700.0 - 14.0 * r as f32;
        for (k, text) in row.iter().enumerate() {
            let x = 72.0 + 120.0 * k as f32;
            let raised = if (r, k) == (1, 1) { "5" } else { "" };
            c += &line_with_raised("F1", 10.0, x, y, &[(text, raised)]);
        }
    }
    let out = read(&pdf(&[Page::text(c)], ""));
    let found = cells(&out);
    assert!(
        found.iter().any(|row| row.iter().any(|c| c == "100 5")),
        "{found:?}\n{}",
        markdown(&out)
    );
    assert!(
        !found.iter().flatten().any(|c| c == "1005"),
        "{found:?}\n{}",
        markdown(&out)
    );
}

/// A page with a legend at its foot: a raised marker after a word refers to its note, and a
/// raised marker after a number is no reference (a number takes none, see the legend rule of
/// the engine), so it is written apart as a marker whose note is not linked, never read into
/// the number, and with no space more.
#[test]
fn a_raised_marker_after_a_number_on_a_page_with_a_legend_reads_apart() {
    let mut c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("The mill sold plums", "1"),
            (" in crates of 100", "2"),
            (" to the town.", ""),
        ],
    );
    c += &show("F1", 6.0, 72.0, 68.0, "1 Counted at the gate of the yard.");
    c += &show("F1", 6.0, 72.0, 60.0, "2 Each crate holds one tray.");
    let out = read(&pdf(&[Page::text(c)], ""));
    let para = blocks(&out)
        .into_iter()
        .find_map(|b| match b {
            Block::Paragraph { inlines, .. } if plain_text(inlines).contains("mill") => {
                Some(inlines.clone())
            }
            _ => None,
        })
        .expect("the paragraph");
    assert!(
        para.iter().any(|i| matches!(i, Inline::FootnoteRef { .. })),
        "{para:?}\n{}",
        markdown(&out)
    );
    let text = plain_text(&para);
    assert!(text.contains("of 100 2 to"), "{text}");
    assert!(!text.contains("1002") && !text.contains("  "), "{text}");
}

/// A sentence that ends in a year, and an amount before a comma, each followed by a raised
/// marker after the mark: the marker is written apart, never read into a number with the mark
/// (`2025.1`, `100,1`).
#[test]
fn a_raised_marker_after_a_number_and_its_stop_reads_apart() {
    let c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("The mill sold 100,", "1"),
            (" crates of plums in 2025.", "2"),
            (" More came later.", ""),
        ],
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        paragraphs(&out),
        ["The mill sold 100, 1 crates of plums in 2025. 2 More came later."],
        "{}",
        markdown(&out)
    );
}

/// Prices with raised cents after the comma or point (`12,⁵⁰`, `9.⁹⁹`): the cents join their
/// number. A single raised digit after the point stays a marker, written apart.
#[test]
fn raised_cents_after_a_price_join_it() {
    let c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("A crate costs 12,", "50"),
            (" and a tray 9.", "99"),
            (" since 2025.", "2"),
            (" Prices hold.", ""),
        ],
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        paragraphs(&out),
        ["A crate costs 12,50 and a tray 9.99 since 2025. 2 Prices hold."],
        "{}",
        markdown(&out)
    );
}

/// A raised group of two digits after a number and its comma that the page's legend names as
/// a note: a footnote reference, apart from the number, never its cents.
#[test]
fn raised_digits_after_a_number_and_its_comma_that_the_legend_names_are_a_reference() {
    let mut c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("The mill sold plums", "12"),
            (" in crates of 100,", "13"),
            (" to the town.", ""),
        ],
    );
    c += &show("F1", 6.0, 72.0, 68.0, "12 Counted at the gate of the yard.");
    c += &show("F1", 6.0, 72.0, 60.0, "13 Each crate holds one tray.");
    let out = read(&pdf(&[Page::text(c)], ""));
    let para = blocks(&out)
        .into_iter()
        .find_map(|b| match b {
            Block::Paragraph { inlines, .. } if plain_text(inlines).contains("mill") => {
                Some(inlines.clone())
            }
            _ => None,
        })
        .expect("the paragraph");
    let refs = para
        .iter()
        .filter(|i| matches!(i, Inline::FootnoteRef { .. }))
        .count();
    assert_eq!(refs, 2, "{para:?}\n{}", markdown(&out));
    let text = plain_text(&para);
    assert!(text.contains("of 100, to"), "{text}");
    assert!(!text.contains("100,13"), "{text}");
}

/// A decimal number and a number that could take a power, each with a raised digit after it:
/// the digit is a marker, written apart (the read today; a power after a number is not told
/// from a marker).
#[test]
fn a_raised_digit_after_a_decimal_and_after_a_power_base_reads_apart() {
    let c = line_with_raised(
        "F1",
        10.0,
        72.0,
        700.0,
        &[
            ("The yield rose by 1,5", "1"),
            (" to near 10", "6"),
            (" plums a year.", ""),
        ],
    );
    let out = read(&pdf(&[Page::text(c)], ""));
    assert_eq!(
        paragraphs(&out),
        ["The yield rose by 1,5 1 to near 10 6 plums a year."],
        "{}",
        markdown(&out)
    );
}
