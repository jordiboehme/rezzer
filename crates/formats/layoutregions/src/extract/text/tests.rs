// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::input::{FontKind, Shift, TextRun};
use crate::line::{text_line, text_lines};
use std::ops::Range;

fn run(text: &str, line: u32, y: f32, size: f32) -> TextRun {
    TextRun {
        text: text.into(),
        x: 72.0,
        y,
        w: 100.0,
        h: size,
        size,
        font: 0,
        font_kind: FontKind::Unknown,
        bold: false,
        italic: false,
        color: None,
        shift: Shift::Base,
        line,
        off_axis: false,
        gaps: Vec::new(),
    }
}

/// The blocks of `lines` as a reader walks them: the list stays open after an item, a heading
/// or a paragraph closes it, a line without text leaves it as it is.
fn walk(lines: &[TextLine<'_, TextRun>], cx: &TextCx<'_>) -> Vec<(TextBlock, Range<usize>)> {
    let mut out = Vec::new();
    let mut open = None;
    let mut i = 0;
    while i < lines.len() {
        let (block, j) = next_block(lines, i, open, cx);
        assert!(j > i, "the walk goes on");
        match &block {
            TextBlock::Empty => {}
            TextBlock::Item { mark, .. } => open = Some(*mark),
            _ => open = None,
        }
        out.push((block, i..j));
        i = j;
    }
    out
}

fn no_amount(_: &str) -> bool {
    false
}

/// Heading levels against a body of 10 points, with the heading sizes `heading_sizes`.
fn levels(heading_sizes: &[f32]) -> Levels<'_> {
    Levels {
        body_size: 10.0,
        heading_sizes,
        text_sizes: &[],
        ends_in_amount: &no_amount,
    }
}

#[test]
fn markers() {
    assert_eq!(list_marker("\u{2022} one"), Some((ListMark::Bullet, 4)));
    assert_eq!(list_marker("- two"), Some((ListMark::Bullet, 2)));
    assert_eq!(list_marker("\u{2013} three"), Some((ListMark::Bullet, 4)));
    assert_eq!(list_marker("12) four"), Some((ListMark::Number(12), 4)));
    assert_eq!(list_marker("3. five"), Some((ListMark::Number(3), 3)));
    assert_eq!(list_marker("-5 degrees"), None);
    assert_eq!(list_marker("2024 was"), None);
    assert_eq!(list_marker("1.5 litres"), None);
    // Padding after a star or a dash: a mark set into a form field, no bullet.
    assert_eq!(list_marker("*     Betrag"), None);
    assert_eq!(list_marker("-  keine"), None);
    // A star closed by a lone star on its line encloses an item, no bullet;
    // a star bullet over text with a star in a word still is one.
    assert_eq!(list_marker("* A123456B * x/y"), None);
    assert_eq!(list_marker("* Erste Position"), Some((ListMark::Bullet, 2)));
    assert_eq!(
        list_marker("* Rabatt 5* auf alles"),
        Some((ListMark::Bullet, 2))
    );
    assert_eq!(list_marker("\u{2013}\t\tkeine"), None);
    assert_eq!(list_marker("* Punkt"), Some((ListMark::Bullet, 2)));
}

/// The minus after an amount with cents ends the amount; a hyphen after a word or a whole
/// number cuts a word or a range. Text of other scripts is read char by
/// char, never cut inside a char.
#[test]
fn a_minus_after_an_amount_is_no_word_cut() {
    for signed in ["10,00-", "Rabatt 1 10,00-", "1.234,56-", "12.50-"] {
        assert!(signed_amount(signed), "{signed}");
        assert!(!word_cut(signed), "{signed}");
    }
    for cut in [
        "Page-",
        "Rechnungs-",
        "2025-",
        "1,5-",
        "\u{201c}ab-",
        "\u{20ac}1,00-",
        "-",
    ] {
        assert!(!signed_amount(cut), "{cut}");
        assert!(word_cut(cut), "{cut}");
    }
}

#[test]
fn a_star_parted_by_a_piece_gap_is_no_bullet() {
    let mark = TextRun {
        w: 6.0,
        ..run("* ", 0, 700.0, 10.0)
    };
    let far = TextRun {
        x: 120.0,
        ..run("Betrag", 0, 700.0, 10.0)
    };
    let near = TextRun {
        x: 80.0,
        ..run("Punkt", 0, 700.0, 10.0)
    };
    let padded = [mark.clone(), far];
    assert!(padded_mark(&text_line(&padded)));
    let bullet = [mark, near];
    assert!(!padded_mark(&text_line(&bullet)));
    // A dash bullet at a tab stop: its space stands before the text.
    let dash = TextRun {
        w: 6.0,
        ..run("-", 0, 700.0, 10.0)
    };
    let tabbed = TextRun {
        x: 120.0,
        ..run(" Punkt", 0, 700.0, 10.0)
    };
    let tab_stop = [dash, tabbed];
    assert!(!padded_mark(&text_line(&tab_stop)));
}

#[test]
fn address_shapes() {
    assert!(address_shaped(&[
        "Erika Mustermann",
        "Musterweg 1",
        "12345 Musterstadt"
    ]));
    // An IBAN in groups is one word.
    assert!(address_shaped(&[
        "Muster GmbH",
        "IBAN DE00 0000 0000 0000 0000 00",
        "BIC MUSTDEXXXXX"
    ]));
    assert_eq!(word_count("IBAN DE00 0000 0000 0000 0000 00"), 2);
    // Two lines, no digit after the first, prose.
    assert!(!address_shaped(&["Erika Mustermann", "Musterweg 1"]));
    assert!(!address_shaped(&[
        "Muster GmbH",
        "Abteilung Einkauf",
        "Musterstadt"
    ]));
    assert!(!address_shaped(&[
        "die Ware wird",
        "am 1. Mai geliefert",
        "und bezahlt"
    ]));
    assert!(!address_shaped(&["Muster GmbH", "12345", "00000"]));
}

/// A list between two paragraphs: an item takes the indented line that goes on it, the
/// second item joins the first, and the paragraph after the gap stands on its own.
#[test]
fn a_list_between_paragraphs() {
    let runs = vec![
        run("Shopping", 0, 700.0, 10.0),
        run("- apples", 1, 688.0, 10.0),
        run("- pears and", 2, 676.0, 10.0),
        TextRun {
            x: 80.0,
            ..run("plums", 3, 664.0, 10.0)
        },
        run("After the list.", 4, 630.0, 10.0),
    ];
    let lines = text_lines(&runs);
    let block = vec![None; lines.len()];
    let cx = TextCx {
        levels: &levels(&[]),
        block: &block,
        own: &[],
    };
    assert_eq!(
        walk(&lines, &cx),
        [
            (TextBlock::Paragraph { breaks: Vec::new() }, 0..1),
            (
                TextBlock::Item {
                    mark: ListMark::Bullet,
                    cut: 2,
                    joins: false
                },
                1..2
            ),
            (
                TextBlock::Item {
                    mark: ListMark::Bullet,
                    cut: 2,
                    joins: true
                },
                2..4
            ),
            (TextBlock::Paragraph { breaks: Vec::new() }, 4..5),
        ]
    );
}

/// Every line of a page of a heading, prose, a list and a line without text stands in one
/// block, once, in order; a line in another block of its own goes on no paragraph.
#[test]
fn extractors_return_every_prim_once() {
    let runs = vec![
        run("Einleitung", 0, 760.0, 16.0),
        run("Dies ist ein Satz, der weiter", 1, 730.0, 10.0),
        run("geht und endet hier.", 2, 718.0, 10.0),
        run("1. Erster Punkt", 3, 690.0, 10.0),
        run("2. Zweiter Punkt", 4, 678.0, 10.0),
        run(" ", 5, 666.0, 10.0),
        run("Muster GmbH", 6, 640.0, 10.0),
        run("Musterweg 1", 7, 628.0, 10.0),
    ];
    let lines = text_lines(&runs);
    // The last line stands in a block of its own the table pass read.
    let mut block = vec![None; lines.len()];
    block[7] = Some(0);
    let cx = TextCx {
        levels: &levels(&[16.0]),
        block: &block,
        own: &[],
    };
    let blocks = walk(&lines, &cx);
    let mut seen = vec![0; lines.len()];
    for (_, range) in &blocks {
        for k in range.clone() {
            seen[k] += 1;
        }
    }
    assert_eq!(seen, vec![1; lines.len()]);
    let ends: Vec<usize> = blocks.iter().map(|b| b.1.end).collect();
    assert!(ends.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(
        blocks,
        [
            (
                TextBlock::Heading {
                    level: 1,
                    demoted: None,
                    breaks: Vec::new()
                },
                0..1
            ),
            (TextBlock::Paragraph { breaks: Vec::new() }, 1..3),
            (
                TextBlock::Item {
                    mark: ListMark::Number(1),
                    cut: 3,
                    joins: false
                },
                3..4
            ),
            (
                TextBlock::Item {
                    mark: ListMark::Number(2),
                    cut: 3,
                    joins: true
                },
                4..5
            ),
            (TextBlock::Empty, 5..6),
            (TextBlock::Paragraph { breaks: Vec::new() }, 6..7),
            (TextBlock::Paragraph { breaks: Vec::new() }, 7..8),
        ]
    );
}

/// The blocks of `runs` with no blocks of their own, on a body of 10 points with headings of
/// 16 and 12 points.
fn blocks_of(runs: &[TextRun]) -> Vec<(TextBlock, Range<usize>)> {
    let lines = text_lines(runs);
    let block = vec![None; lines.len()];
    let cx = TextCx {
        levels: &levels(&[16.0, 12.0]),
        block: &block,
        own: &[],
    };
    walk(&lines, &cx)
}

/// The short lines of an address at one left edge are one paragraph with a break before each
/// line after the first.
#[test]
fn an_address_keeps_its_lines() {
    let runs = vec![
        run("Muster GmbH", 0, 700.0, 10.0),
        run("Musterweg 1", 1, 688.0, 10.0),
        run("12345 Musterstadt", 2, 676.0, 10.0),
    ];
    assert_eq!(
        blocks_of(&runs),
        [(
            TextBlock::Paragraph {
                breaks: vec![(0, 1), (0, 2)]
            },
            0..3
        )]
    );
}

/// Bold lines a little larger than the body that are the lines of an address are no heading:
/// a paragraph with its breaks.
#[test]
fn a_small_bold_address_is_no_heading() {
    let bold = |text: &str, line: u32, y: f32| TextRun {
        bold: true,
        ..run(text, line, y, 12.0)
    };
    let runs = vec![
        bold("Muster GmbH", 0, 700.0),
        bold("Musterweg 1", 1, 686.0),
        bold("12345 Musterstadt", 2, 672.0),
    ];
    assert_eq!(
        blocks_of(&runs),
        [(
            TextBlock::Heading {
                level: 2,
                demoted: Some(Demotion::LinesApart),
                breaks: vec![(0, 1), (0, 2)]
            },
            0..3
        )]
    );
}

/// A bold title under plain lines, farther from them than their pitch, ends their paragraph
/// though it is near enough to go on it.
#[test]
fn a_bold_title_under_a_block_stands_alone() {
    let runs = vec![
        run("Muster GmbH", 0, 700.0, 10.0),
        run("Musterweg 1", 1, 690.0, 10.0),
        TextRun {
            bold: true,
            ..run("Rechnung", 2, 677.0, 10.0)
        },
    ];
    assert_eq!(
        blocks_of(&runs),
        [
            (
                TextBlock::Paragraph {
                    breaks: vec![(0, 1)]
                },
                0..2
            ),
            (TextBlock::Paragraph { breaks: Vec::new() }, 2..3),
        ]
    );
}

/// The address branch of [`heading_block`]: bold lines a little larger than the body that
/// share a left edge and have the shape of an address read as a paragraph. It is reached only
/// where the column over the block (a line a box cut off it) is no list of short items, so
/// that no pair of lines is apart, and every line wraps.
#[test]
fn an_address_under_a_line_of_prose_is_demoted_as_an_address() {
    let bold = |text: &str, line: u32, y: f32| TextRun {
        bold: true,
        ..run(text, line, y, 12.0)
    };
    let runs = vec![
        bold("die Firma liefert die Ware an", 0, 714.0),
        bold("Muster GmbH", 1, 700.0),
        bold("Musterweg 1", 2, 686.0),
        bold("12345 Musterstadt", 3, 672.0),
    ];
    let lines = text_lines(&runs);
    let levels = levels(&[16.0, 12.0]);
    assert_eq!(levels.level(&lines[1]), Some(2));
    assert_eq!(
        heading_block(&lines, 1, 2, &levels),
        (4, Some(Demotion::Address))
    );
    // Without the line over it the short lines are apart: the same block is demoted for that.
    assert_eq!(
        heading_block(&lines[1..], 0, 2, &levels),
        (3, Some(Demotion::LinesApart))
    );
}

/// The path of a public form (irs-f6744 untagged page 174). A value
/// at the right end of a row of boxes, and far left of it, 4.4 points lower at a size of
/// 5.4, the second line of the label of the first box. Read one after the other they are
/// lines of one paragraph for the walk, but no text of one line: the second starts after a
/// line break. The lines of a block stand a size apart or more, and these two share no
/// stretch of the width.
#[test]
fn a_line_left_of_the_line_over_it_and_closer_than_a_line_starts_after_a_break() {
    let at = |text: &str, line: u32, x: f32, w: f32, y: f32| TextRun {
        x,
        w,
        ..run(text, line, y, 5.4)
    };
    let breaks = |second: TextRun| {
        let runs = [at("3", 0, 218.6, 2.0, 389.0), second];
        let lines = text_lines(&runs);
        assert!(continues(&lines[0], &lines[1]));
        line_breaks(&lines, 0, 2, &[], &no_amount)
    };
    assert_eq!(breaks(at("code", 1, 45.0, 12.0, 384.6)), [(0, 1)]);
    // The step moved both ways (`LINE_STEP`, one size: 5.4 points): 0.1 points closer than
    // a size the line stands in another column, 0.1 points farther it goes on as before.
    assert_eq!(breaks(at("code", 1, 45.0, 12.0, 389.0 - 5.3)), [(0, 1)]);
    assert_eq!(breaks(at("code", 1, 45.0, 12.0, 389.0 - 5.5)), []);
    // The white space moved both ways (`BESIDE_GAP`, one size): a line that ends 5.5 points
    // before the value starts is apart from it, one that ends 5.3 points before it is not.
    assert_eq!(breaks(at("code", 1, 201.1, 12.0, 384.6)), [(0, 1)]);
    assert_eq!(breaks(at("code", 1, 201.3, 12.0, 384.6)), []);
    // The predicate alone: a line under the line over it, however close, is a line of its
    // block (the two lines of a label set tight), and so is a line right of it.
    assert!(other_column((218.6, 220.6), (45.0, 57.0), 4.4, 5.4));
    assert!(!other_column((45.0, 59.0), (45.0, 61.0), 4.4, 5.4));
    assert!(!other_column((45.0, 57.0), (218.6, 220.6), 4.4, 5.4));
}

/// A bold name a little larger than the
/// body over the smaller lines of its address at the address's own pitch is the first line of
/// the address, a paragraph and no heading. A heading that stands farther over the lines than
/// they stand from each other, lines of one shape, lines at another edge, one line under the
/// name or lines without a number keep the heading.
#[test]
fn a_name_over_its_smaller_address_lines_opens_the_address() {
    // The name at `size` and `x`, its first address line `lead` under it, the address lines
    // at 8 points and `pitch` apart.
    let page = |texts: &[&str], size: f32, x: f32, lead: f32, pitch: f32| -> Vec<TextRun> {
        let mut runs = vec![TextRun {
            bold: true,
            x,
            ..run(texts[0], 0, 700.0, size)
        }];
        for (k, t) in texts[1..].iter().enumerate() {
            runs.push(run(t, 1 + k as u32, 700.0 - lead - pitch * k as f32, 8.0));
        }
        runs
    };
    let levels = levels(&[12.0]);
    let read = |runs: &[TextRun]| {
        let lines = text_lines(runs);
        let block = vec![None; lines.len()];
        let cx = TextCx {
            levels: &levels,
            block: &block,
            own: &[],
        };
        match next_block(&lines, 0, None, &cx) {
            (
                TextBlock::Heading {
                    demoted, breaks, ..
                },
                j,
            ) => (j, demoted, breaks.len()),
            other => panic!("{other:?}"),
        }
    };
    let address = ["Sample Trading", "Mill Lane 4", "20481 Oldtown"];
    // The name is a heading by its own style, and the three lines are one address with a
    // break before each line under the name.
    assert_eq!(
        read(&page(&address, 12.0, 72.0, 10.4, 10.4)),
        (3, Some(Demotion::Address), 2)
    );
    // The pitch of the lines against the lead of the name, each in its own size: the lead
    // may be `TITLE_STEP` (1.1) times the pitch. 10.4 / 8 = 1.3 sizes, so 1.43 sizes of 12
    // is the bound: 17.1 points holds, 17.2 is a heading over the address.
    assert_eq!(
        read(&page(&address, 12.0, 72.0, 17.1, 10.4)).1,
        Some(Demotion::Address)
    );
    assert_eq!(read(&page(&address, 12.0, 72.0, 17.2, 10.4)), (1, None, 0));
    // The name at another left edge than its lines (an edge is 0.1 sizes: 1.2 points).
    assert_eq!(read(&page(&address, 12.0, 73.1, 10.4, 10.4)).0, 3);
    assert_eq!(read(&page(&address, 12.0, 73.3, 10.4, 10.4)), (1, None, 0));
    // One line under the name shows no pitch and no address.
    assert_eq!(
        read(&page(&address[..2], 12.0, 72.0, 10.4, 10.4)),
        (1, None, 0)
    );
    // Lines without a number, and lines of one shape (a title over fields set alike).
    let plain = ["Sample Trading", "Mill Lane", "Oldtown"];
    assert_eq!(read(&page(&plain, 12.0, 72.0, 10.4, 10.4)), (1, None, 0));
    let fields = ["Chapter 1", "Part 2", "Annex 3"];
    assert_eq!(read(&page(&fields, 12.0, 72.0, 10.4, 10.4)), (1, None, 0));
    // The shape of an address without a street and a town: a heading over rows of short
    // fields with numbers, and over a short note that wraps, keeps its heading.
    let rows = [
        "Staff and office",
        "Number: 20481 Born: 01.01.1990",
        "Class: 1 Rate: 0.0",
    ];
    assert_eq!(read(&page(&rows, 12.0, 72.0, 10.4, 10.4)), (1, None, 0));
    let note = ["Income", "Attach Form A-2", "here. Also", "attach Forms"];
    assert_eq!(read(&page(&note, 12.0, 72.0, 10.4, 10.4)), (1, None, 0));
    // A bold line over a complete address, one that has its own
    // name line (a line without a digit over its street), is a heading over it: an address
    // has one name. The label of an invoice (`Delivery address`) keeps its heading.
    let headed = [
        "Delivery address",
        "Sample Trading",
        "Mill Lane 4",
        "20481 Oldtown",
    ];
    assert_eq!(read(&page(&headed, 12.0, 72.0, 10.4, 10.4)), (1, None, 0));
    // The same label over an address without a name line reads as the first line of the
    // address, by design: the geometry cannot tell such a label
    // from a name (both are short lines without a digit at the address's edge and pitch).
    // One block with the bold first line kept bold: no value and no order moves, and the
    // heading lost is the accepted cost (recorded for after 0.1.0).
    let label = ["Delivery address", "Mill Lane 4", "20481 Oldtown"];
    assert_eq!(
        read(&page(&label, 12.0, 72.0, 10.4, 10.4)),
        (3, Some(Demotion::Address), 2)
    );
    // The longest run of lines that is an address: prose after the town is no line of it,
    // and a country under the town is.
    let longer = [
        "Sample Trading",
        "Mill Lane 4",
        "20481 Oldtown",
        "Northland",
        "we send the goods as agreed in the order of the first of the month",
    ];
    assert_eq!(read(&page(&longer, 12.0, 72.0, 10.4, 10.4)).0, 4);
    // A line under the address at another pitch is no line of it.
    let mut apart = page(&longer[..4], 12.0, 72.0, 10.4, 10.4);
    apart[3].y -= 2.0;
    assert_eq!(read(&apart).0, 3);
    // At most `NAME_ADDRESS_LINES` (8) lines, the name counted.
    let many = [
        "Sample Trading",
        "Hall 1",
        "Gate 2",
        "Dock 3",
        "Mill Lane 4",
        "20481 Oldtown",
        "Room 6",
        "Desk 7",
        "Tray 8",
    ];
    assert_eq!(
        read(&page(&many, 12.0, 72.0, 10.4, 10.4)).0,
        NAME_ADDRESS_LINES
    );
    // A name much larger than the body (1.5 times the body of 10 and over) keeps its
    // heading: a company's name set large over its address is the head of the letter.
    assert_eq!(
        read(&page(&address, 14.9, 72.0, 10.4, 10.4)).1,
        Some(Demotion::Address)
    );
    assert_eq!(read(&page(&address, 15.0, 72.0, 10.4, 10.4)), (1, None, 0));
    // The address in another block of its own than the name (a box between them): the name
    // stays what it was.
    let runs = page(&address, 12.0, 72.0, 10.4, 10.4);
    let lines = text_lines(&runs);
    let block = [Some(0), Some(1), Some(1)];
    let cx = TextCx {
        levels: &levels,
        block: &block,
        own: &[],
    };
    assert!(matches!(
        next_block(&lines, 0, None, &cx),
        (TextBlock::Heading { demoted: None, .. }, 1)
    ));
}

/// A line the reader names as a line of its own (a line of blocks side by side read as
/// columns, see [`TextCx::own`]) starts after a line break, though it goes on the sentence of
/// the line over it; the lines stay one paragraph. Without the name the sentence is joined,
/// and a name for the first line alone breaks nothing.
#[test]
fn a_line_of_its_own_is_never_joined_to_the_line_over_it() {
    let runs = vec![
        run("washer for the nut and the bolt, flat, set", 0, 730.0, 10.0),
        run("of twelve pieces, zinc plated, in a paper", 1, 718.0, 10.0),
        run("bag of the mill", 2, 706.0, 10.0),
    ];
    let lines = text_lines(&runs);
    let block = vec![None; lines.len()];
    let breaks = |own: &[bool]| {
        let cx = TextCx {
            levels: &levels(&[]),
            block: &block,
            own,
        };
        match walk(&lines, &cx).as_slice() {
            [(TextBlock::Paragraph { breaks }, range)] if *range == (0..3) => breaks.clone(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(breaks(&[]), []);
    assert_eq!(breaks(&[false, false, false]), []);
    assert_eq!(breaks(&[true, false, false]), []);
    assert_eq!(breaks(&[false, true, false]), [(0, 1)]);
    assert_eq!(breaks(&[true, true, true]), [(0, 1), (0, 2)]);
}

/// The breaks of the block of `lines` (text, width), one run each at the left edge of the
/// body, a pitch of 12 points apart in a body of 10 points; `face` sets the face of a line by
/// its index.
fn breaks_with(lines: &[(&str, f32)], face: &dyn Fn(usize, &mut TextRun)) -> Vec<(u32, u32)> {
    let runs: Vec<TextRun> = lines
        .iter()
        .enumerate()
        .map(|(k, &(text, w))| {
            let mut r = TextRun {
                w,
                ..run(text, k as u32, 700.0 - 12.0 * k as f32, 10.0)
            };
            face(k, &mut r);
            r
        })
        .collect();
    let lines = text_lines(&runs);
    line_breaks(&lines, 0, lines.len(), &[], &no_amount)
}

/// The breaks of the block of `lines` (text, width), all in one plain face.
fn breaks_of(lines: &[(&str, f32)]) -> Vec<(u32, u32)> {
    breaks_with(lines, &|_, _| {})
}

/// A colon line under a line of prose that ends with no end mark at the edge another line of
/// the block also ends at (the measure) goes on the sentence of that line: no break before
/// it, though it opens with a capital. Without the line that shows the measure the same two
/// lines prove nothing and keep the break (no text is lost by it).
#[test]
fn a_colon_line_inside_a_wrapped_sentence_gets_no_break() {
    let full = (
        "The mill makes tools of steel. We ship goods to many lands",
        300.0,
    );
    let over = ("far and near, and the largest share goes north, and", 298.0);
    let colon = ("Northland: 40 percent of all goods", 200.0);
    assert_eq!(breaks_of(&[full, over, colon]), []);
    assert_eq!(breaks_of(&[over, colon]), [(0, 1)]);
}

/// The line over a label line is the widest line of its block, but no other line ends at its
/// edge: it shows no measure, so it is no wrapped line and the label line keeps its break.
/// Each shape goes through `label_line` alone: its lines are too long for an address
/// (`short`), the line over the label line is too wide to be short (`fits`), and the block
/// reads as no row of fields (`lines_apart`).
#[test]
fn a_widest_line_with_no_second_line_at_its_edge_keeps_the_break() {
    let phone = ("Phone: 12345", 70.0);
    // A long company name.
    assert_eq!(
        breaks_of(&[
            ("Lorem Ipsum and Dolor Amet Works of the North", 250.0),
            phone
        ]),
        [(0, 1)]
    );
    // A signature line over a date label line.
    assert_eq!(
        breaks_of(&[
            ("Signature of the person in charge of the works", 230.0),
            ("Date: 12.03.2024", 80.0),
        ]),
        [(0, 1)]
    );
    // A street and town line.
    assert_eq!(
        breaks_of(&[("Long Mill Road 12 Amet", 150.0), phone]),
        [(0, 1)]
    );
    // A long label and value line whose value does not part by the pair rule.
    assert_eq!(
        breaks_of(&[
            (
                "Terms: free delivery to the door of the buyer in all lands",
                280.0
            ),
            phone,
        ]),
        [(0, 1)]
    );
    // A name, then the street (the widest line), then the label line. The name ends 30 points
    // short of the street: under the wrap room (12.5 + 35 = 47.5 points with the first word of
    // the label line), so it is no short line for `wraps`, but over a space and `SPARE` (12.5
    // points), so it does not end at the street's edge and shows no measure.
    assert_eq!(
        breaks_of(&[
            ("Quill Works of the North", 170.0),
            ("Long Mill Road 12 in the Old Amet Town", 200.0),
            phone,
        ]),
        [(0, 2)]
    );
}

/// The second line at the measure moved both ways: a line that ends 12 points short of the
/// widest line (within a space and `SPARE`, 12.5 points) shows the measure and the label line
/// under the widest line goes on its sentence; 13 points short it shows none and the break
/// stays.
#[test]
fn a_second_line_at_the_edge_shows_the_measure() {
    let breaks = |short: f32| {
        breaks_of(&[
            (
                "The mill makes tools of steel. We ship goods to",
                300.0 - short,
            ),
            ("many lands far and near, and the largest share", 300.0),
            ("Northland: 40 percent of all goods", 200.0),
        ])
    };
    assert_eq!(breaks(12.0), []);
    assert_eq!(breaks(13.0), [(0, 2)]);
}

/// The lines of a block that reads as sentences: a full line, then a line of `width` that ends
/// with `end`, then a colon line. The colon line's first word is 200 / 34 * 10 = 58.8 points
/// wide.
fn over_colon_line(end: &str, width: f32) -> Vec<(u32, u32)> {
    let middle = format!("far and near, and{end}");
    breaks_of(&[
        (
            "The mill makes tools of steel. We ship goods to many lands",
            300.0,
        ),
        (&middle, width),
        ("Northland: 40 percent of all goods", 200.0),
    ])
}

/// A wrapped line reaches the right edge of its block within the room `wraps` leaves for a
/// space, [`SPARE`] and the next line's first word: 12.5 + 58.8 = 71.3 points, and the first
/// line ends at that edge too. The line over the colon line moved both ways: 70 points short
/// of the edge it is wrapped and the colon line goes on its sentence, 73 points short it is a
/// short line and the break stays.
#[test]
fn a_colon_line_loses_its_break_only_under_a_wrapped_line() {
    assert_eq!(over_colon_line("", 300.0), []);
    assert_eq!(over_colon_line("", 300.0 - 70.0), []);
    assert_eq!(over_colon_line("", 300.0 - 73.0), [(0, 2)]);
}

/// The lines over a lowercase colon line: a full line, then a line 90 points short of the
/// edge (over the wrap room, 71.3 points, under the room of a short line for `fits`: 2.5 +
/// 58.8 + 45 = 106.3 points) that ends with `end`, then the colon line, in the monospaced face
/// when `code`.
fn over_small_letter(end: &str, code: bool) -> Vec<(u32, u32)> {
    let middle = format!("far and near{end}");
    breaks_with(
        &[
            (
                "The mill makes tools of steel. We ship goods to many lands",
                300.0,
            ),
            (&middle, 300.0 - 90.0),
            ("northland: 40 percent of all goods", 200.0),
        ],
        &|k, r| {
            if k == 2 && code {
                r.font_kind = FontKind::Monospace;
            }
        },
    )
}

/// A colon line that opens with a small letter in the monospaced face (a code span) goes on the
/// sentence of a line with no end mark however short that line is: ragged prose whose next
/// words, the span, did not fit. In a proportional face the small letter proves nothing (a
/// short line over `web:` or `tel:`) and the break stays; over a sentence end it stays too.
#[test]
fn a_small_letter_goes_on_a_short_line_only_in_code() {
    assert_eq!(over_small_letter("", true), []);
    assert_eq!(over_small_letter("", false), [(0, 2)]);
    assert_eq!(over_small_letter(".", true), [(0, 2)]);
}

/// A town line over a label line that opens with a small letter keeps its break.
#[test]
fn a_town_line_over_a_small_label_keeps_the_break() {
    assert_eq!(
        breaks_of(&[
            ("40123 Dolor Town", 90.0),
            ("web: www.ipsum.example", 120.0)
        ]),
        [(0, 1)]
    );
}

/// A semicolon ends the line over a colon line as today: the break stays, however full the
/// line.
#[test]
fn a_semicolon_ends_like_today() {
    assert_eq!(over_colon_line(";", 300.0), [(0, 2)]);
}

/// A full stop (or `!`, `?`, `:`) at the end of the line over a colon line ends its sentence:
/// the break stays, however full the line.
#[test]
fn a_sentence_end_keeps_the_break() {
    for end in [".", "!", "?", ":"] {
        assert_eq!(over_colon_line(end, 300.0), [(0, 2)], "{end}");
    }
}

/// A line in bold at the measure of its block (a name) over a plain colon line is no sentence
/// that goes on: the break stays. The same line in the plain face loses it.
#[test]
fn a_colon_line_under_a_line_in_another_face_keeps_the_break() {
    let breaks = |bold: bool| {
        breaks_with(
            &[
                (
                    "The mill makes tools of steel. We ship goods to many lands",
                    300.0,
                ),
                ("Lorem Ipsum and Dolor Amet Works of the North and", 300.0),
                ("Northland: 40 percent of all goods", 200.0),
            ],
            &|k, r| r.bold = bold && k == 1,
        )
    };
    assert!(breaks(true).contains(&(0, 2)));
    assert!(!breaks(false).contains(&(0, 2)));
}

#[test]
fn a_list_marker_keeps_its_number() {
    assert_eq!(list_marker("16. Alpha"), Some((ListMark::Number(16), 4)));
    assert_eq!(list_marker("22) Beta"), Some((ListMark::Number(22), 4)));
    assert_eq!(list_marker("0. Gamma"), Some((ListMark::Number(0), 3)));
    assert_eq!(list_marker("- Delta"), Some((ListMark::Bullet, 2)));
    assert_eq!(list_marker("\u{2022} Delta"), Some((ListMark::Bullet, 4)));
}

#[test]
fn a_number_of_ten_digits_is_no_list_marker() {
    assert_eq!(list_marker("1234567890. Alpha"), None);
    assert_eq!(
        list_marker("123456789. Alpha"),
        Some((ListMark::Number(123_456_789), 11))
    );
}

#[test]
fn a_list_mark_runs_on_by_one() {
    use ListMark::{Bullet, Number};
    assert!(Bullet.runs_on_to(Bullet));
    assert!(Number(16).runs_on_to(Number(17)));
    assert!(!Number(16).runs_on_to(Number(20)));
    assert!(!Number(17).runs_on_to(Number(16)));
    assert!(!Number(16).runs_on_to(Number(16)));
    assert!(!Number(1).runs_on_to(Bullet));
    assert!(!Bullet.runs_on_to(Number(1)));
    assert!(!Number(u32::MAX).runs_on_to(Number(0)));
}

#[test]
fn an_item_whose_number_does_not_run_on_starts_a_new_list() {
    let joins = |second: &str| {
        let runs = vec![
            run("16. Alpha", 0, 700.0, 10.0),
            run(second, 1, 688.0, 10.0),
        ];
        let lines = text_lines(&runs);
        let block = vec![None; lines.len()];
        let cx = TextCx {
            levels: &levels(&[]),
            block: &block,
            own: &[],
        };
        let blocks = walk(&lines, &cx);
        let [_, (TextBlock::Item { joins, .. }, _)] = &blocks[..] else {
            panic!("{blocks:?}");
        };
        *joins
    };
    assert!(!joins("20. Beta"));
    assert!(joins("17. Beta"));
    assert!(!joins("- Beta"));
}

#[test]
fn a_number_with_a_leading_zero_keeps_its_label() {
    // A list start in the model has no leading zero, so the label stays in the text.
    assert_eq!(list_marker("07. Alpha"), Some((ListMark::Padded(7), 0)));
    assert_eq!(list_marker("007) Alpha"), Some((ListMark::Padded(7), 0)));
    assert_eq!(list_marker("0. Alpha"), Some((ListMark::Number(0), 3)));
    assert!(ListMark::Padded(7).runs_on_to(ListMark::Padded(8)));
    assert!(!ListMark::Padded(9).runs_on_to(ListMark::Number(10)));
    assert!(!ListMark::Padded(7).ordered());
}

/// The work of the line breaks of one block of `n` lines, each a colon line that fills the
/// measure, so that every line asks whether the line over it is wrapped (see [`filled`]).
fn line_break_steps(n: usize) -> u64 {
    let lines: Vec<(&str, f32)> = (0..n)
        .map(|_| ("Wexel: brim of the tarn and the plim", 300.0))
        .collect();
    let before = crate::work::work_steps();
    breaks_of(&lines);
    let after = crate::work::work_steps();
    after.zip(before).map_or(0, |(a, b)| a - b)
}

/// The line breaks of a block are linear in its lines: whether a line fills its measure looks
/// at the largest right edges of the column, found once per block, not at every edge again for
/// every line. Twice the lines cost about twice the work (a walk of all edges per line would
/// cost four times as much).
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn the_line_breaks_of_a_block_grow_with_its_lines() {
    let (one, two) = (line_break_steps(400), line_break_steps(800));
    assert!(one > 0);
    assert!(
        10 * two <= 23 * one,
        "{one} steps for 400 lines, {two} for 800"
    );
}

/// [`filled`] as it was first written, a walk of all other edges per line: the reference the
/// form with [`top_right_edges`] must agree with.
fn filled_by_walk(edges: &[(f32, f32)], at: usize, size: f32, word: f32) -> bool {
    let others = || {
        edges
            .iter()
            .enumerate()
            .filter(move |&(m, _)| m != at && m != at + 1)
            .map(|(_, e)| e.1)
    };
    let Some(&(_, end)) = edges.get(at) else {
        return false;
    };
    let measure = others().fold(end, f32::max);
    end + (0.25 + SPARE) * size + word > measure
        && others().any(|e| e + (0.25 + SPARE) * size > measure)
}

/// The largest right edges found once give the same answer as a walk of all edges, for every
/// line of columns of one to seven lines whose edges tie, stand close or far apart.
#[test]
fn filled_by_the_largest_edges_agrees_with_a_walk_of_all_edges() {
    let rights = [100.0, 300.0, 299.0, 288.0, 300.0, 240.0, 310.0];
    let mut seen = 0;
    for n in 1..=rights.len() {
        for shift in 0..rights.len() {
            let edges: Vec<(f32, f32)> = (0..n)
                .map(|m| (0.0, rights[(m + shift) % rights.len()]))
                .collect();
            let top = top_right_edges(&edges);
            for at in 0..=n {
                for word in [0.0, 5.0, 20.0] {
                    assert_eq!(
                        filled(&edges, &top, at, 10.0, word),
                        filled_by_walk(&edges, at, 10.0, word),
                        "{edges:?} at {at}, word {word}"
                    );
                    seen += usize::from(filled_by_walk(&edges, at, 10.0, word));
                }
            }
        }
    }
    assert!(seen > 0, "some line fills its measure");
}

/// A run of `text` from `x`, `w` wide, on baseline `y`.
fn placed(text: &str, x: f32, w: f32, y: f32, size: f32, line: u32) -> TextRun {
    TextRun {
        x,
        w,
        ..run(text, line, y, size)
    }
}

/// The lines of a letter's head: the name line from its runs, over a street and a town
/// line at 9 points (`Lane 1` ends at 67, `12345 Townly` at 94, so the right edge of the
/// lines under the name is 94).
fn head(name: Vec<TextRun>, under: &[(&str, f32)]) -> Vec<TextRun> {
    let mut runs = name;
    for (k, (text, w)) in under.iter().enumerate() {
        let k = k as u32 + 1;
        runs.push(placed(text, 40.0, *w, 720.0 - 11.7 * k as f32, 9.0, k));
    }
    runs
}

/// A date label with its date far right on the name's baseline is no part of the address:
/// the address test works on the pieces of the name's line, and the piece far right of the
/// name and of every line under it is left out. The address holds the three lines without
/// it. A piece that starts left of the right edge of the lines under the name stands over
/// them and stays (both ways of that edge, 94).
#[test]
fn a_piece_far_right_of_the_name_is_no_part_of_the_address() {
    let under = [("Lane 1", 27.0), ("12345 Townly", 54.0)];
    let at = |day: f32| {
        head(
            vec![
                placed("Alma Quint", 40.0, 45.0, 720.0, 9.0, 0),
                placed("Day", day, 12.0, 720.0, 8.0, 0),
                placed("01.02.2026", day + 20.0, 40.0, 720.0, 8.0, 0),
            ],
            &under,
        )
    };
    let runs = at(400.0);
    let lines = text_lines(&runs);
    assert_eq!(address_far_piece(&lines), Some((0, 1)));
    // The right edge of the lines under the name is 94: a piece from 94.5 is right of it,
    // one from 93.5 stands over the town line.
    assert_eq!(address_far_piece(&text_lines(&at(94.5))), Some((0, 1)));
    assert_eq!(address_far_piece(&text_lines(&at(93.5))), None);
}

/// A word set a word gap after the name, right of the lines under the name, stays on the
/// name, even with a number in it. The gap test moves both ways: the piece gap is 0.8 of the
/// larger size (7.2 points at 9), a piece just under it stays, just over it goes.
#[test]
fn a_second_word_of_the_name_at_a_word_gap_stays() {
    // `Almaberta` ends at 80.5, right of the street (67) and the town (`1234 Town`, 80.5).
    let under = [("Lane 1", 27.0), ("1234 Town", 40.5)];
    let at = |gap: f32| {
        head(
            vec![
                placed("Almaberta", 40.0, 40.5, 720.0, 9.0, 0),
                placed("No 47110815", 80.5 + gap, 45.0, 720.0, 9.0, 0),
            ],
            &under,
        )
    };
    assert_eq!(address_far_piece(&text_lines(&at(2.7))), None, "a word gap");
    assert_eq!(
        address_far_piece(&text_lines(&at(7.1))),
        None,
        "under the piece gap"
    );
    assert_eq!(
        address_far_piece(&text_lines(&at(7.3))),
        Some((0, 1)),
        "over the piece gap"
    );
}

/// A piece far right of a name with fewer than two lines under it, or over lines that are
/// no postal address, stays on its line: the test needs the support of two lines under the
/// name for their right edge, and an address.
#[test]
fn a_far_piece_with_no_address_under_it_stays_on_its_line() {
    let name = || {
        vec![
            placed("Alma Quint", 40.0, 45.0, 720.0, 9.0, 0),
            placed("Day", 400.0, 12.0, 720.0, 8.0, 0),
            placed("01.02.2026", 420.0, 40.0, 720.0, 8.0, 0),
        ]
    };
    let one = head(name(), &[("12345 Townly", 54.0)]);
    assert_eq!(
        address_far_piece(&text_lines(&one)),
        None,
        "one line under it"
    );
    let two = head(name(), &[("Lane 1", 27.0), ("12345 Townly", 54.0)]);
    assert_eq!(
        address_far_piece(&text_lines(&two)),
        Some((0, 1)),
        "two lines under it"
    );
    let notes = head(name(), &[("Some notes", 45.0), ("More notes", 45.0)]);
    assert_eq!(address_far_piece(&text_lines(&notes)), None, "no address");
    // The lines under the name start at its left edge: an indented street is no line of it.
    let mut indented = head(name(), &[("Lane 1", 27.0), ("12345 Townly", 54.0)]);
    indented[3].x = 60.0;
    assert_eq!(address_far_piece(&text_lines(&indented)), None, "indented");
}

/// The lines of a head at 9 points from the runs of its name line, over `Lane 1` (40..70)
/// and `12345 Townly` (40..100).
fn head_over_address(name: &[(&str, f32, f32)]) -> Vec<TextRun> {
    let runs = name
        .iter()
        .map(|&(t, x, w)| placed(t, x, w, 720.0, 9.0, 0))
        .collect();
    head(runs, &[("Lane 1", 30.0), ("12345 Townly", 60.0)])
}

/// A piece of letters far right of the name is a part of the name or of the address (a
/// given name in a name field, a legal form, a care-of line) or a box number: it stays on
/// the name's line. The far piece needs a digit and no address shape of its own: a date
/// pair and a phone number go. Both ways: a given name with a long customer number goes, a
/// box number or a care-of line with a number stays.
#[test]
fn a_piece_of_letters_or_an_address_line_beside_the_name_stays() {
    let far = |name: &[(&str, f32, f32)]| address_far_piece(&text_lines(&head_over_address(name)));
    let surname = ("Quintberg", 40.0, 45.0);
    assert!(
        far(&[surname, ("Alma", 150.0, 20.0)]).is_none(),
        "given name at 150"
    );
    assert!(
        far(&[surname, ("Alma Maria", 300.0, 50.0)]).is_none(),
        "given name at 300"
    );
    assert!(
        far(&[("Muster", 40.0, 30.0), ("GmbH", 120.0, 20.0)]).is_none(),
        "legal form"
    );
    assert!(
        far(&[("Muster GmbH", 40.0, 55.0), ("c/o Bert Ruhm", 300.0, 65.0)]).is_none(),
        "c/o"
    );
    assert!(
        far(&[("Muster GmbH", 40.0, 55.0), ("Postfach 12 34", 300.0, 70.0)]).is_none(),
        "box"
    );
    assert!(
        far(&[
            ("Muster GmbH", 40.0, 55.0),
            ("c/o Bert Ruhm 4", 300.0, 75.0)
        ])
        .is_none(),
        "c/o number"
    );
    assert!(
        far(&[surname, ("Day 01.02.2026", 300.0, 70.0)]).is_some(),
        "date pair"
    );
    assert!(
        far(&[surname, ("Tel. 0123 456789", 300.0, 80.0)]).is_some(),
        "phone"
    );
    assert!(
        far(&[surname, ("Alma 47110815", 300.0, 65.0)]).is_some(),
        "with a number"
    );
}

/// The lines of a block at 9 points from the left edge 40, each `(text, width)`, with the
/// date pair `Day 01.02.2026` from 300 on line `name`.
fn block_with_date(lines: &[(&str, f32)], name: usize) -> Vec<TextRun> {
    let mut runs = Vec::new();
    for (k, (text, w)) in lines.iter().enumerate() {
        let (k, y) = (k as u32, 720.0 - 11.7 * k as f32);
        runs.push(placed(text, 40.0, *w, y, 9.0, k));
        if k as usize == name {
            runs.push(placed("Day 01.02.2026", 300.0, 70.0, y, 9.0, k));
        }
    }
    runs
}

/// English and US letters: a street with its number first and a town with its postcode at
/// the end (a UK postcode of two parts, a US state and ZIP code). The date pair beside the
/// name leaves the address. Lines that look close but are no address keep it on the name's
/// line: a street in small letters, a town without its postcode or with a short one, a
/// sentence that ends in a number, rows of a table with numbers first.
#[test]
fn a_date_beside_an_english_or_us_name_leaves_the_address() {
    let far = |lines: &[(&str, f32)]| address_far_piece(&text_lines(&block_with_date(lines, 0)));
    let name = ("Alma Quint", 45.0);
    let uk = [
        name,
        ("10 Lane Road", 55.0),
        ("Townly", 30.0),
        ("AB1 2CD", 35.0),
    ];
    assert_eq!(far(&uk), Some((0, 1)), "UK");
    let uk_town = [name, ("10 Lane Road", 55.0), ("Townly AB1 2CD", 65.0)];
    assert_eq!(far(&uk_town), Some((0, 1)), "UK on the town line");
    let us = [
        name,
        ("123 Main St", 55.0),
        ("Springfield, IL 62704", 100.0),
    ];
    assert_eq!(far(&us), Some((0, 1)), "US");
    let zip4 = [
        name,
        ("123 Main St.", 55.0),
        ("Springfield, IL 62704-1234", 120.0),
    ];
    assert_eq!(far(&zip4), Some((0, 1)), "US with nine digits");
    let small = [name, ("10 lane road", 55.0), ("Townly AB1 2CD", 65.0)];
    assert_eq!(far(&small), None, "a street in small letters");
    let no_code = [name, ("10 Lane Road", 55.0), ("Townly", 30.0)];
    assert_eq!(far(&no_code), None, "no postcode");
    let short_zip = [name, ("123 Main St", 55.0), ("Springfield, IL 6270", 100.0)];
    assert_eq!(far(&short_zip), None, "a ZIP code of four digits");
    let sentence = [name, ("we paid it in 2026", 90.0), ("Townly AB1 2CD", 65.0)];
    assert_eq!(far(&sentence), None, "a sentence that ends in a number");
    let rows = [
        ("Parts", 30.0),
        ("12 Bolts", 40.0),
        ("4 Nuts", 30.0),
        ("Total 4500", 50.0),
    ];
    assert_eq!(far(&rows), None, "rows of a table");
}

/// A line over the name (a salutation of a letter) is a line of the block: the row that
/// holds the piece is asked, not only the first row. Both ways: the piece beside the name or
/// beside the line over it leaves the address; beside the street, with one line under it,
/// it stays.
#[test]
fn the_row_of_the_name_is_asked_under_a_line_over_it() {
    let lines = [
        ("Herrn", 25.0),
        ("Alma Quint", 45.0),
        ("Lane 1", 30.0),
        ("12345 Townly", 60.0),
    ];
    let far = |name: usize| address_far_piece(&text_lines(&block_with_date(&lines, name)));
    assert_eq!(far(1), Some((1, 1)), "beside the name");
    assert_eq!(far(0), Some((0, 1)), "beside the line over the name");
    assert_eq!(far(2), None, "beside the street");
}

/// A street without its number, the number far right on its row (the street and number
/// fields of a printed form), over a town and a country line: the number stays with its
/// street. The street and the town of an address are two lines: a town line alone (`12345
/// Townly`, a number and a capitalised word) is no street too. Both ways: the street with
/// its number on it and a date far right of the name still part the date.
#[test]
fn a_house_number_far_right_of_its_street_stays() {
    let lines = |street: &str, w: f32, number: bool, date: bool| {
        let mut runs = vec![placed("Alma Quintberg", 40.0, 70.0, 720.0, 9.0, 0)];
        if date {
            runs.push(placed("Day 01.02.2026", 300.0, 70.0, 720.0, 9.0, 0));
        }
        runs.push(placed(street, 40.0, w, 708.3, 9.0, 1));
        if number {
            runs.push(placed("12", 300.0, 10.0, 708.3, 9.0, 1));
        }
        runs.push(placed("12345 Townly", 40.0, 60.0, 696.6, 9.0, 2));
        runs.push(placed("GERMANY", 40.0, 40.0, 684.9, 9.0, 3));
        runs
    };
    let far = |runs: Vec<TextRun>| address_far_piece(&text_lines(&runs));
    assert_eq!(
        far(lines("Lane", 20.0, true, false)),
        None,
        "the house number"
    );
    assert_eq!(
        far(lines("Lane 12", 35.0, false, true)),
        Some((0, 1)),
        "the date"
    );
}

/// A date beside the name that the engine's value shapes read as a date is no address line,
/// whatever its words: `Day 3/3/2026` goes. A date with its month in words is not read by
/// them (`March 3, 2026`, `Mai 2026` take the shape of a street with its number):
/// `address_far_piece` gives `None` because the piece is unsure (see
/// `a_piece_in_the_shape_of_a_street_beside_the_name_is_unsure`), and the block is kept as
/// laid out. A street named like a month with its house number stays.
#[test]
fn a_date_beside_the_name_is_no_address_line() {
    let far = |piece: &str| {
        let name = &[("Quintberg", 40.0, 45.0), (piece, 300.0, 70.0)];
        address_far_piece(&text_lines(&head_over_address(name)))
    };
    assert_eq!(far("Day 3/3/2026"), Some((0, 1)), "a date in figures");
    assert_eq!(far("March 3, 2026"), None, "a month in words: unsure");
    assert_eq!(far("Mai 2026"), None, "a month and a year: unsure");
    assert_eq!(far("May Lane 12"), None, "a street named like a month");
}

/// A far piece beside the name in the shape of a street with its number, with a digit (a date
/// with its month in words, a month and a year, a short number after a label word) is read as
/// unsure: not parted, not proven a line of the address. Both ways: a date in figures is
/// parted, a given name without a digit belongs to the block, a care-of line belongs.
#[test]
fn a_piece_in_the_shape_of_a_street_beside_the_name_is_unsure() {
    let read = |label: &str, value: &str| {
        let name = &[
            ("Quintberg", 40.0, 45.0),
            (label, 300.0, 25.0),
            (value, 340.0, 30.0),
        ];
        // The value run starts with its blank, as a producer sets it after the label.
        let value = format!(" {value}");
        let name = &[name[0], name[1], (value.as_str(), 340.0, 30.0)];
        far_piece_of_address(&text_lines(&head_over_address(name)))
    };
    for (label, value) in [
        ("March", "3, 2026"),
        ("Mai", "2026"),
        ("Tel", "0301"),
        ("Tel.", "0301 2345"),
    ] {
        assert_eq!(
            read(label, value),
            Some(FarPiece::Unsure),
            "{label} {value}"
        );
    }
    assert_eq!(
        read("Day", "01.02.2026"),
        Some(FarPiece::Apart { line: 0, run: 1 })
    );
    assert_eq!(read("Alma", "Maria"), None, "a given name");
    assert_eq!(read("c/o", "Bert 4"), None, "a care-of line");
}
