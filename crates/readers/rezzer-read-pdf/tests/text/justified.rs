// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Prose set full (justified): each line but the last of a paragraph is stretched to the
//! width of its column, by word spacing (`Tw`), by character spacing (`Tc`) or by positioned
//! runs (offsets in `TJ`). The stretched gaps differ from line to line and are wider than the
//! gaps of ragged prose; they line up by chance only. Such prose reads as paragraphs, in one
//! column and in two or three, never as a block kept as laid out; a table of short cells in
//! aligned columns stays a table or kept as laid out, never a paragraph.

use super::common;
use rezzer_model::{Block, ReadOutcome};

/// How a justified line is stretched to its column's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stretch {
    /// Not at all: ragged right.
    Ragged,
    /// Word spacing (`Tw`) set for the line.
    Words,
    /// Character spacing (`Tc`) set for the line, up to a fifth of the size (a producer
    /// spreads its letters that little at most), the rest of the room by word spacing.
    Chars,
    /// The words of a line in one `TJ`, the extra room as offsets after its spaces.
    Offsets,
}

/// Paragraphs of invented prose, one per column at most.
pub(crate) const PROSE: [&str; 3] = [
    "The Quill office sends each order of ink to the Bran depot before noon, and the clerk \
     writes the tally of every crate into the ledger so that the buyer can check it at once. \
     A late order waits for the next cart, which leaves the yard at dawn and comes back with \
     the empty crates in the evening.",
    "Every crate of the Ink works carries a label with the name of the shop, the weight of the \
     load and the day it was filled. The carter signs the sheet when the crates are on the \
     cart, and the shop signs it again when they arrive, so that no crate is lost between the \
     two and the bill is paid for what came.",
    "A shop that wants more than the cart can take in one day asks the Tally desk for a second \
     cart. The desk answers within a week and names the day, and the shop keeps the room free \
     for the crates. Broken crates go back with the cart and are mended at the works before \
     they are filled again.",
];

/// The lines of `text` set in Helvetica at `size` in `width` points.
pub(crate) fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let cand = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if cur.is_empty() || common::font_width("FL", &cand, size) <= width {
            cur = cand;
        } else {
            lines.push(std::mem::replace(&mut cur, word.to_string()));
        }
    }
    lines.push(cur);
    lines
}

/// The content of `lines` set at `x`, from the baseline `top` down, at `size` with a leading
/// of 1.2 sizes, each line but the last stretched to `width` the way `stretch` says.
pub(crate) fn set(
    lines: &[String],
    x: f32,
    top: f32,
    size: f32,
    width: f32,
    stretch: Stretch,
) -> String {
    let mut c = String::new();
    let n = lines.len();
    for (k, l) in lines.iter().enumerate() {
        let y = top - 1.2 * size * k as f32;
        let slack = (width - common::font_width("FL", l, size)).max(0.0);
        let last = k + 1 == n;
        let spaces = l.matches(' ').count().max(1) as f32;
        let glyphs = l.chars().count().saturating_sub(1).max(1) as f32;
        let esc = |s: &str| s.replace('(', "\\(").replace(')', "\\)");
        c += &match (stretch, last) {
            (Stretch::Ragged, _) | (_, true) => {
                format!("BT /F1 {size} Tf 0 Tw 0 Tc {x} {y} Td ({}) Tj ET\n", esc(l))
            }
            (Stretch::Words, false) => format!(
                "BT /F1 {size} Tf 0 Tc {} Tw {x} {y} Td ({}) Tj ET\n",
                slack / spaces,
                esc(l)
            ),
            (Stretch::Chars, false) => {
                let tc = (slack / glyphs).min(0.2 * size);
                let tw = (slack - tc * glyphs).max(0.0) / spaces;
                format!(
                    "BT /F1 {size} Tf {tc} Tc {tw} Tw {x} {y} Td ({}) Tj ET\n",
                    esc(l)
                )
            }
            (Stretch::Offsets, false) => {
                let off = -(slack / spaces) * 1000.0 / size;
                let words: Vec<String> = l.split(' ').map(|w| format!("({})", esc(w))).collect();
                format!(
                    "BT /F1 {size} Tf 0 Tc 0 Tw {x} {y} Td [{}] TJ ET\n",
                    words.join(&format!(" ( ) {off} "))
                )
            }
        };
    }
    c
}

/// The texts of the paragraphs of `out` but the page markers, white space collapsed.
pub(crate) fn paragraphs(out: &ReadOutcome) -> Vec<String> {
    let mut found = Vec::new();
    for b in &out.document.body {
        if let Block::Section { blocks, .. } = b {
            for b in blocks {
                if let Block::Paragraph { role, .. } = b
                    && role.as_deref() != Some("page")
                {
                    let mut t = String::new();
                    common::block_text(b, &mut t);
                    found.push(t.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
        }
    }
    found
}

/// Whether `out` holds a block kept as laid out.
pub(crate) fn laid_out(out: &ReadOutcome) -> bool {
    out.document.body.iter().any(|b| match b {
        Block::Section { blocks, .. } => blocks.iter().any(|b| matches!(b, Block::Spatial { .. })),
        _ => false,
    })
}

/// The left edges of `n` columns at `size` across the page and their width: from 50 to 545
/// points, a gutter of 1.6 sizes between two.
fn grid(n: usize, size: f32) -> (Vec<f32>, f32) {
    let (left, right, gutter) = (50.0f32, 545.0f32, 1.6 * size);
    let width = (right - left - gutter * (n - 1) as f32) / n as f32;
    let xs = (0..n).map(|k| left + k as f32 * (width + gutter)).collect();
    (xs, width)
}

/// A page of `n` columns of [`PROSE`] at `size`, each column stretched as `stretches` says
/// (the last stretch repeats): the page's content, and the text of each column's paragraph.
fn columns(n: usize, size: f32, stretches: &[Stretch]) -> (String, Vec<String>) {
    let (xs, width) = grid(n, size);
    let mut c = String::new();
    let mut texts = Vec::new();
    for (k, x) in xs.into_iter().enumerate() {
        let stretch = stretches[k.min(stretches.len() - 1)];
        let lines = wrap(PROSE[k], size, width);
        c += &set(&lines, x, 760.0, size, width, stretch);
        texts.push(collapsed(PROSE[k]));
    }
    (c, texts)
}

/// `text` with its white space collapsed.
fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What is wrong with the read of `content` (one page), whose paragraphs must be `texts`:
/// a block kept as laid out, or a paragraph that is not one of them whole.
fn wrong_read(content: &str, texts: &[String]) -> Option<String> {
    let out = common::read(&common::pdf(&[common::Page::text(content)], ""));
    let found = paragraphs(&out);
    let missing = texts.iter().filter(|t| !found.contains(t)).count();
    (laid_out(&out) || missing > 0).then(|| {
        format!(
            "laid out {}, {missing} of {} paragraphs missing: {found:?}",
            laid_out(&out),
            texts.len()
        )
    })
}

/// Justified prose in one, two and three columns, sizes 8 to 12, stretched by word spacing,
/// by character spacing and by offsets, its last line not stretched, reads as one paragraph
/// per column, every word once and in order, nothing kept as laid out. A ragged column beside
/// a justified one reads the same. Before, a line of few words in a narrow column (three
/// columns at 11 and 12 points), whose gaps the stretch made wider than a cell gap, parted
/// its column into a block kept as laid out; and a line set full by its letters at 12 points
/// read each letter as a word.
#[test]
fn a_justified_column_with_stretched_gaps_reads_as_paragraphs() {
    let mut wrong = Vec::new();
    for n in 1..=3 {
        for size in [8.0f32, 9.0, 10.0, 11.0, 12.0] {
            for stretches in [
                &[Stretch::Words][..],
                &[Stretch::Chars],
                &[Stretch::Offsets],
                &[Stretch::Ragged, Stretch::Words],
                &[Stretch::Words, Stretch::Ragged],
            ] {
                if n == 1 && stretches.len() > 1 {
                    continue;
                }
                let (content, texts) = columns(n, size, stretches);
                if let Some(why) = wrong_read(&content, &texts) {
                    wrong.push(format!("{n} columns, {size} pt, {stretches:?}: {why}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The three columns that a stretched line parted before, scaled, moved, and with each line
/// shown in two parts, read the same: one paragraph per column.
#[test]
fn stretched_columns_keep_their_read_when_scaled_moved_or_split() {
    for stretch in [Stretch::Words, Stretch::Chars, Stretch::Offsets] {
        let (content, texts) = columns(3, 12.0, &[stretch]);
        // Each line shown as two shows: the first word, then the rest from where the pen is.
        let split: String = content
            .lines()
            .map(|l| match (l.find(" Td ("), stretch) {
                (Some(at), Stretch::Words | Stretch::Chars) => {
                    let body = &l[at + 5..l.len() - " Tj ET".len() - 1];
                    match body.split_once(' ') {
                        Some((first, rest)) => {
                            format!("{} Td ({first}) Tj ( {rest}) Tj ET\n", &l[..at])
                        }
                        None => format!("{l}\n"),
                    }
                }
                _ => format!("{l}\n"),
            })
            .collect();
        for (name, c) in [
            ("scaled up", format!("q 1.1 0 0 1.1 0 -80 cm\n{content}Q\n")),
            (
                "scaled down",
                format!("q 0.7 0 0 0.7 20 200 cm\n{content}Q\n"),
            ),
            ("moved", format!("q 1 0 0 1 -30 -250 cm\n{content}Q\n")),
            ("split", split),
        ] {
            if let Some(why) = wrong_read(&c, &texts) {
                panic!("{stretch:?}, {name}: {why}");
            }
        }
    }
}

/// A line of a justified column that ends in a hyphen (a word broken at the line end) is a
/// line of the paragraph like any other: the third of three columns at 12 points, whose
/// hyphenated line and the line after it hold few words (the stretch parts their words by
/// more than a cell gap), reads as one paragraph, the broken word joined as the hyphen rule
/// joins it, never as a block kept as laid out. Before, the two lines parted the column into a
/// block kept as laid out.
#[test]
fn a_justified_column_with_a_hyphenated_line_end_reads_as_one_paragraph() {
    let size = 12.0;
    let lines: Vec<String> = [
        "A shop that wants more",
        "than the cart can take in one",
        "day asks the Tally de-",
        "pot for a cart.",
        "The desk answers within a",
        "week and names the day,",
        "and the shop keeps the room",
        "free for the crates.",
    ]
    .iter()
    .map(|l| l.to_string())
    .collect();
    let want = collapsed(&lines.join(" ").replace("de- pot", "depot"));
    for stretch in [Stretch::Words, Stretch::Chars, Stretch::Offsets] {
        // The first two paragraphs of [`PROSE`] in the first two of three columns.
        let (xs, width) = grid(3, size);
        let mut c = String::new();
        for (k, x) in xs.iter().enumerate().take(2) {
            c += &set(
                &wrap(PROSE[k], size, width),
                *x,
                760.0,
                size,
                width,
                stretch,
            );
        }
        c += &set(&lines, xs[2], 760.0, size, width, stretch);
        let out = common::read(&common::pdf(&[common::Page::text(c)], ""));
        assert!(!laid_out(&out), "{stretch:?}: {:?}", paragraphs(&out));
        let found: Vec<String> = paragraphs(&out)
            .into_iter()
            .map(|p| p.replace("de-pot", "depot").replace("de- pot", "depot"))
            .collect();
        assert!(found.contains(&want), "{stretch:?}: {found:?}");
        assert!(
            found.contains(&collapsed(PROSE[0])),
            "{stretch:?}: {found:?}"
        );
    }
}

/// A table of two columns of short cells (a name and a price), set to the full measure, and
/// one of three columns whose gaps are even on every row, are no prose: no row of either is
/// read as a line of a paragraph, set full or not. A table never becomes a paragraph.
#[test]
fn a_table_of_short_cells_never_reads_as_a_stretched_paragraph() {
    for size in [8.0f32, 10.0, 12.0] {
        table_of_short_cells(size);
    }
}

/// The tables of [`a_table_of_short_cells_never_reads_as_a_stretched_paragraph`] at `size`.
fn table_of_short_cells(size: f32) {
    let rows2 = [
        ("Quill pens", "4.50"),
        ("Ink bottles", "12.00"),
        ("Bran sacks", "7.25"),
        ("Tally sticks", "1.10"),
        ("Crate lids", "3.40"),
    ];
    let mut two = String::new();
    for (k, (name, price)) in rows2.iter().enumerate() {
        let y = 700.0 - 1.4 * size * k as f32;
        let w = common::font_width("FL", price, size);
        two += &common::show("F1", size, 50.0, y, name);
        two += &common::show("F1", size, 300.0 - w, y, price);
    }
    // Three columns of short words, every gap of a row one width: words of one length.
    let rows3 = [
        ["Quill", "Bran", "Tally"],
        ["Ink", "Cart", "Yard"],
        ["Crate", "Lid", "Sack"],
        ["Pen", "Desk", "Shop"],
    ];
    let mut three = String::new();
    for (k, row) in rows3.iter().enumerate() {
        let y = 600.0 - 1.4 * size * k as f32;
        for (c, word) in row.iter().enumerate() {
            three += &common::show("F1", size, 50.0 + 90.0 * c as f32, y, word);
        }
    }
    for (name, c, words) in [
        (
            "two columns",
            &two,
            rows2.iter().map(|r| r.0).collect::<Vec<_>>(),
        ),
        (
            "three columns",
            &three,
            vec!["Quill", "Ink", "Crate", "Pen"],
        ),
    ] {
        let out = common::read(&common::pdf(&[common::Page::text(c.clone())], ""));
        let found = paragraphs(&out);
        // No paragraph holds the first cells of two rows: no rows were joined as prose.
        for p in &found {
            let held = words.iter().filter(|w| p.contains(*w)).count();
            assert!(held <= 1, "{name} at {size}: {p:?} in {found:?}");
        }
    }
}

/// The work of reading columns of justified prose whose lines of few words are stretched
/// into pieces grows with their lines, not faster: each stretched line is checked against
/// the edges and counts of its block, found once. Three columns at 12 points (the shape
/// that parted a column before), drawn at half size so that 40 and 80 lines fit the page.
#[test]
fn stretched_lines_are_checked_in_work_linear_in_the_lines() {
    let size = 12.0;
    let page = |n: usize| {
        let (xs, width) = grid(3, size);
        let mut c = String::from("q 0.5 0 0 0.5 0 0 cm\n");
        for (k, x) in xs.iter().enumerate() {
            let mut lines = wrap(&[PROSE[k]; 12].join(" "), size, width);
            lines.truncate(n);
            lines.push("the end.".to_string());
            c += &set(&lines, *x, 1640.0, size, width, Stretch::Words);
        }
        common::pdf(&[common::Page::text(c + "Q\n")], "")
    };
    let steps = |n: usize| {
        let file = page(n);
        let before = rezzer_read_pdf::layoutregions::work_steps();
        let out = common::read(&file);
        assert!(!laid_out(&out), "{n} lines: {:?}", paragraphs(&out));
        before
            .zip(rezzer_read_pdf::layoutregions::work_steps())
            .map(|(b, a)| a - b)
    };
    let (Some(small), Some(large)) = (steps(40), steps(80)) else {
        // A release build does not count work.
        return;
    };
    assert!(
        large * 10 < 25 * small,
        "{small} steps for 40 lines, {large} for 80"
    );
}

/// A line in pieces reads as a stretched line of prose only when its gaps are even and it
/// fills the measure, each within half its size ([`STRETCH_SHARE`] in the region engine): the
/// short line of the third of three columns at 12 points with its gaps 0.3 sizes apart, or
/// ending 0.3 sizes short of the right edge, still reads as prose; at 0.7 sizes it is no line
/// set full, and the column is kept as laid out, as before.
#[test]
fn a_stretched_line_must_be_even_and_full_within_half_its_size() {
    let size = 12.0;
    let (xs, width) = grid(3, size);
    let lines: Vec<String> = [
        "A shop that wants more",
        "than the cart can take in one",
        "day asks the Tally desk",
        "for a big cart.",
        "The desk answers within a",
        "week and names the day,",
        "and the shop keeps the room",
        "free for the crates.",
    ]
    .iter()
    .map(|l| l.to_string())
    .collect();
    // The line `for a big cart.` (index 3) set by offsets in one `TJ`, its gaps apart by
    // `spread` sizes and its end `short` sizes short of the right edge.
    let page = |spread: f32, short: f32| {
        let mut c = String::new();
        for (k, x) in xs.iter().enumerate().take(2) {
            c += &set(
                &wrap(PROSE[k], size, width),
                *x,
                760.0,
                size,
                width,
                Stretch::Words,
            );
        }
        for (k, l) in lines.iter().enumerate() {
            let one = std::slice::from_ref(l);
            let y = 760.0 - 1.2 * size * k as f32;
            if k == 3 {
                let words: Vec<&str> = l.split(' ').collect();
                let slack = width - short * size - common::font_width("FL", l, size);
                let base = slack / (words.len() - 1) as f32;
                // The first gap wider by two thirds of the spread, the others narrower by a
                // third each: the line keeps its width.
                let e = spread * size / 3.0;
                let extra = [base + 2.0 * e, base - e, base - e];
                let mut tj = format!("({})", words[0]);
                for (w, x) in words[1..].iter().zip(extra) {
                    tj += &format!(" ( ) {} ({w})", -x * 1000.0 / size);
                }
                c += &format!("BT /F1 {size} Tf 0 Tw 0 Tc {} {y} Td [{tj}] TJ ET\n", xs[2]);
            } else if k + 1 == lines.len() {
                c += &set(one, xs[2], y, size, width, Stretch::Ragged);
            } else {
                // A line of one, set full: `set` leaves the last line of what it is given
                // ragged, so the line goes with a stand-in after it, which is dropped.
                let two = [l.clone(), String::from("x")];
                let set_two = set(&two, xs[2], y, size, width, Stretch::Words);
                c += set_two.lines().next().unwrap_or("");
                c += "\n";
            }
        }
        common::read(&common::pdf(&[common::Page::text(c)], ""))
    };
    let want = collapsed(&lines.join(" "));
    for (spread, short) in [(0.0, 0.0), (0.3, 0.0), (0.0, 0.3)] {
        let out = page(spread, short);
        assert!(
            !laid_out(&out) && paragraphs(&out).contains(&want),
            "spread {spread}, short {short}: {:?}",
            paragraphs(&out)
        );
    }
    for (spread, short) in [(0.7, 0.0), (0.0, 0.7)] {
        let out = page(spread, short);
        assert!(
            laid_out(&out),
            "spread {spread}, short {short}: {:?}",
            paragraphs(&out)
        );
    }
}

/// Letter spacing set for a whole show (`Tc`) is no word gap: a word of four letters or more
/// spread by it reads as one word, at a spacing over the word gap of the size (0.15 sizes)
/// and under a quarter of it ([`SPACING_MOST`] in the reader). A word of three letters gives
/// two gaps only, too few to tell its spacing ([`SPACING_PAIRS`]): its letters stay apart as
/// before; and so do the letters of a word spread by 0.3 sizes, as wide as a space. Two words
/// in one show set apart by an offset keep their gap: the offset is one gap, not the show's
/// spacing.
#[test]
fn letter_spacing_of_a_show_is_no_word_gap() {
    let size = 10.0;
    let read = |content: String| {
        let out = common::read(&common::pdf(&[common::Page::text(content)], ""));
        collapsed(&common::all_text(&out).replace("Page 1", ""))
    };
    for words in ["Quill", "Bran", "Quill pens"] {
        let got = read(format!("BT /F1 {size} Tf 2 Tc 50 700 Td ({words}) Tj ET\n"));
        assert_eq!(got, words);
    }
    let got = read(format!("BT /F1 {size} Tf 2 Tc 50 700 Td (Ink) Tj ET\n"));
    assert_eq!(got, "I n k");
    let got = read(format!("BT /F1 {size} Tf 3 Tc 50 700 Td (Quill) Tj ET\n"));
    assert_eq!(got, "Q u i l l");
    let got = read(format!(
        "BT /F1 {size} Tf 50 700 Td [(Quill) -400 (Bran)] TJ ET\n"
    ));
    assert_eq!(got, "Quill Bran");
}

/// Values of one character set apart by equal offsets in one show (a scale from 1 to 5, a row
/// of letters) are words of their own: equal gaps between single glyphs are no letter spacing.
#[test]
fn single_glyphs_apart_by_equal_offsets_stay_apart() {
    for (show, want) in [
        ("[(1) -600 (2) -600 (3) -600 (4) -600 (5)]", "1 2 3 4 5"),
        ("[(A) -600 (B) -600 (C) -600 (D) -600 (E)]", "A B C D E"),
        ("[(1) -300 (2) -300 (3) -300 (4) -300 (5)]", "1 2 3 4 5"),
    ] {
        let c = format!("BT /F1 10 Tf 50 700 Td {show} TJ ET\n");
        let out = common::read(&common::pdf(&[common::Page::text(c)], ""));
        let got = collapsed(&common::all_text(&out).replace("Page 1", ""));
        assert_eq!(got, want);
    }
}

/// A row of three short cells right under a justified paragraph, at its leading, flush with
/// both edges of the measure and its gaps even, is no stretched line of the paragraph: the
/// last line of a paragraph is never taken for one, so its cells never end up in the
/// paragraph's text by that rule (8 to 10 points; the column is kept as laid out). At 11 and
/// 12 points the table rule's older reading of the whole region as a paragraph set full
/// (`grid::set_full`) takes the row in, with and without the stretched rule: a named limit.
#[test]
fn a_row_of_cells_under_justified_prose_stays_out_of_it() {
    let mut joined = Vec::new();
    for size in [8.0f32, 9.0, 10.0] {
        let (xs, width) = grid(3, size);
        let lines = wrap(PROSE[2], size, width);
        let mut c = set(&lines, xs[0], 760.0, size, width, Stretch::Words);
        // The cells: equal gaps, the last one ending at the measure.
        let words = ["Quill", "Ink", "Bran"];
        let inked: f32 = words
            .iter()
            .map(|w| common::font_width("FL", w, size))
            .sum();
        let gap = (width - inked) / 2.0;
        let y = 760.0 - 1.2 * size * lines.len() as f32;
        let mut x = xs[0];
        for w in words {
            c += &common::show("F1", size, x, y, w);
            x += common::font_width("FL", w, size) + gap;
        }
        let file = common::pdf(&[common::Page::text(c)], "");
        let out = common::read(&file);
        if paragraphs(&out)
            .iter()
            .any(|p| p.contains("crates.") && p.contains("Quill"))
        {
            joined.push(size);
        }
    }
    assert!(joined.is_empty(), "{joined:?}");
}

/// `words` spread evenly across `width` at `x` on the baseline `y`: equal gaps, the first
/// flush left and the last flush right, as a row of cells set across a measure.
fn spread_row(words: &[&str], x: f32, y: f32, size: f32, width: f32) -> String {
    let inked: f32 = words
        .iter()
        .map(|w| common::font_width("FL", w, size))
        .sum();
    let gap = (width - inked) / (words.len() - 1) as f32;
    let mut c = String::new();
    let mut at = x;
    for w in words {
        c += &common::show("F1", size, at, y, w);
        at += common::font_width("FL", w, size) + gap;
    }
    c
}

/// The rows of a form or a table spread evenly across the measure of justified prose, flush
/// with both its edges and at its leading, stay out of the prose, between two paragraphs or
/// inside one, at 8 to 12 points: a label with its value, a number and a date, or prices in
/// a paragraph are a wrong read. Before, each of them read as a stretched line of the prose
/// next to it.
#[test]
fn a_row_of_cells_between_or_inside_justified_prose_stays_out_of_it() {
    let rows: [[&str; 4]; 3] = [
        ["Order no.", "4711", "Date", "12.12.2026"],
        ["Name:", "Quill", "Phone:", "0815"],
        ["12.50", "13.75", "14.00", "15.25"],
    ];
    let before = [
        "The Quill office sends each order of ink to the",
        "Bran depot before noon.",
    ];
    let after = [
        "The buyer can check it at once. A late order waits",
        "for the next cart, which leaves the yard at dawn and",
        "comes back with the empty crates in the evening.",
    ];
    let inside_a = [
        "The Quill office sends each order of ink to the",
        "Bran depot before noon, and the clerk writes the",
        "tally of every crate into the ledger so that the",
    ];
    let inside_b = [
        "buyer can check it at once. A late order waits for",
        "the next cart, which leaves the yard at dawn and",
        "comes back with the empty crates in the evening.",
    ];
    let own = |l: &[&str]| l.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let mut wrong = Vec::new();
    for size in [8.0f32, 9.0, 10.0, 11.0, 12.0] {
        let (x, width) = (50.0, 22.0 * size);
        for row in &rows {
            for (place, head, tail, head_full) in [
                ("between", &before[..], &after[..], false),
                ("inside", &inside_a[..], &inside_b[..], true),
            ] {
                let mut c = String::new();
                for (k, l) in head.iter().enumerate() {
                    // The head of one paragraph has its last line set full too.
                    let last = k + 1 == head.len() && !head_full;
                    let stretch = if last {
                        Stretch::Ragged
                    } else {
                        Stretch::Words
                    };
                    let y = 700.0 - 1.2 * size * k as f32;
                    c += &set(&own(&[l, "-"]), x, y, size, width, stretch)
                        .lines()
                        .next()
                        .map(|l| format!("{l}\n"))
                        .unwrap_or_default();
                }
                let y = 700.0 - 1.2 * size * head.len() as f32;
                c += &spread_row(row, x, y, size, width);
                c += &set(&own(tail), x, y - 1.2 * size, size, width, Stretch::Words);
                let out = common::read(&common::pdf(&[common::Page::text(c)], ""));
                if paragraphs(&out)
                    .iter()
                    .any(|p| p.contains(row[1]) && (p.contains("noon") || p.contains("buyer")))
                {
                    wrong.push(format!("{place} {} at {size}", row[0]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A word gap set by a `TJ` offset just over the word gap of the reader stays a word gap
/// when the show also spaces its letters a little: the spacing taken off each gap is the
/// median gap between its letters, the spacing the offset gap holds besides its own width,
/// so what is left is the offset. The same offset without letter spacing parts the words
/// too.
#[test]
fn a_narrow_offset_word_gap_stays_a_gap_under_letter_spacing() {
    let size = 10.0;
    // No letter spacing, and letter spacing of 0.06 sizes, under a quarter of the size, which
    // the reader takes off every gap of the show.
    for tc in [0.0f32, 0.06 * size] {
        // The offset gap is 0.17 sizes besides the letter spacing: just over the word gap of
        // the reader (0.15 sizes) once the spacing is taken off.
        let off = -(0.17 * size) * 1000.0 / size;
        let c = format!(
            "BT /F1 {size} Tf {tc} Tc 0 Tw 50 700 Td [(Quill) {off} (Bran) {off} (Tally)] TJ ET\n"
        );
        let out = common::read(&common::pdf(&[common::Page::text(c)], ""));
        let found = paragraphs(&out);
        assert!(
            found.iter().any(|p| p.contains("Quill Bran Tally")),
            "letter spacing {tc}: {found:?}"
        );
    }
}
