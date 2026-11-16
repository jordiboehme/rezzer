// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The preformatted blocks of `segment::mono`: each constant moved both ways.

use std::collections::HashMap;

use layoutregions::extract::table::texted_per_line;
use layoutregions::segment::mono::{
    FLUSH_RIGHT_SHARE, GRID_TIE, MIN_BLOCK_LINES, MIN_INDENTED, MONO_LINE_SHARE, block_text,
    mono_blocks,
};
use layoutregions::{FontKind, Shift, TextRun};

/// The text size, and the advance of a character of the face at it.
const SIZE: f32 = 10.0;
const ADV: f32 = 6.0;
/// The pitch of the lines.
const PITCH: f32 = 12.0;

fn run(text: &str, x: f32, y: f32, line: u32, kind: FontKind) -> TextRun {
    let n = text.chars().count() as f32;
    TextRun {
        text: text.to_string(),
        x,
        y,
        w: n * if kind == FontKind::Monospace {
            ADV
        } else {
            5.0
        },
        h: SIZE,
        size: SIZE,
        font: 1,
        font_kind: kind,
        bold: false,
        italic: false,
        color: None,
        shift: Shift::Base,
        line,
        off_axis: false,
        gaps: Vec::new(),
    }
}

/// One run per line, in the monospaced face: each line its indentation in characters (may be
/// a share of one) and its text, a line every `step` sizes.
fn lines_at(lines: &[(f32, &str)], step: f32) -> Vec<TextRun> {
    lines
        .iter()
        .enumerate()
        .map(|(k, (indent, text))| {
            run(
                text,
                50.0 + indent * ADV,
                700.0 - k as f32 * step * SIZE,
                k as u32,
                FontKind::Monospace,
            )
        })
        .collect()
}

/// Whether the page of `texts` has preformatted blocks: on a page whose face is code its
/// blocks, on another page the listings that go on over a page break as code.
fn has_blocks(texts: &[TextRun]) -> bool {
    layoutregions::segment::mono::page_face(texts, &texted_per_line(texts), Default::default(), &[])
        .is_some_and(|f| !f.blocks.is_empty())
}

/// How the page of `texts` uses its monospaced face.
fn face_of(texts: &[TextRun]) -> Option<layoutregions::segment::mono::Face> {
    layoutregions::segment::mono::page_face(texts, &texted_per_line(texts), Default::default(), &[])
        .map(|f| f.face)
}

fn blocks(texts: &[TextRun]) -> Vec<Vec<u32>> {
    let ids: Vec<u32> = (0..texts.len() as u32).collect();
    mono_blocks(texts, &ids, &texted_per_line(texts), Default::default())
}

/// Whether all of `texts` is one block.
fn one_block(texts: &[TextRun]) -> bool {
    let b = blocks(texts);
    b.len() == 1 && b[0].len() == texts.len()
}

const CODE: [(f32, &str); 4] = [
    (0.0, "server:"),
    (2.0, "port: 8080"),
    (2.0, "hosts:"),
    (4.0, "- alpha"),
];

#[test]
fn indented_lines_in_a_monospaced_face_are_one_block_with_their_indentation() {
    let texts = lines_at(&CODE, PITCH / SIZE);
    assert!(one_block(&texts));
    let ids: Vec<u32> = (0..texts.len() as u32).collect();
    assert_eq!(
        block_text(&texts, &ids),
        ["server:", "  port: 8080", "  hosts:", "    - alpha"]
    );
}

#[test]
fn a_block_needs_enough_lines() {
    assert_eq!(MIN_BLOCK_LINES, 3);
    let three = lines_at(&[(0.0, "a:"), (2.0, "b: 1"), (2.0, "c: 2")], 1.2);
    assert!(one_block(&three));
    let two = lines_at(&[(0.0, "a:"), (2.0, "b: 1")], 1.2);
    assert!(blocks(&two).is_empty());
}

#[test]
fn a_block_needs_enough_indented_lines() {
    assert_eq!(MIN_INDENTED, 2);
    let two = lines_at(
        &[(0.0, "a:"), (2.0, "b: 1"), (0.0, "c:"), (2.0, "d: 2")],
        1.2,
    );
    assert!(one_block(&two));
    // One line indented: the second line of an address set one blank in.
    let one = lines_at(
        &[
            (0.0, "Muster GmbH"),
            (1.0, "Hauptweg 1"),
            (0.0, "Musterstadt"),
        ],
        1.2,
    );
    assert!(blocks(&one).is_empty());
}

#[test]
fn indented_lines_stand_on_the_grid_of_the_face() {
    let near = 1.0 + GRID_TIE * 0.8;
    let off = 1.0 + GRID_TIE * 1.6;
    let on = lines_at(&[(0.0, "a:"), (near, "b: 1"), (2.0, "c: 2")], 1.2);
    assert!(one_block(&on));
    let between = lines_at(&[(0.0, "a:"), (off, "b: 1"), (2.0, "c: 2")], 1.2);
    assert!(blocks(&between).is_empty());
}

#[test]
fn blank_space_between_lines_parts_no_listing_and_stands_as_a_blank_line() {
    use layoutregions::segment::mono::BLANK_STEP;
    // The lines of CODE with two blank lines over the third line: still one block.
    let mut texts = lines_at(&CODE, 1.2);
    for r in texts.iter_mut().skip(2) {
        r.y -= 2.4 * SIZE;
    }
    assert!(one_block(&texts));
    let ids: Vec<u32> = (0..texts.len() as u32).collect();
    assert_eq!(block_text(&texts, &ids)[2], "");
    // A step a little under BLANK_STEP pitches holds no blank line, a little over holds one.
    for (factor, blank) in [(BLANK_STEP * 0.9, false), (BLANK_STEP * 1.1, true)] {
        let mut texts = lines_at(&CODE, 1.2);
        for r in texts.iter_mut().skip(2) {
            r.y -= (factor - 1.0) * 1.2 * SIZE;
        }
        let lines = block_text(&texts, &ids);
        assert_eq!(
            lines.iter().any(String::is_empty),
            blank,
            "{factor}: {lines:?}"
        );
    }
    // Further apart than MAX_STEP sizes they are two things on the page.
    use layoutregions::segment::mono::MAX_STEP;
    for (step, one) in [(MAX_STEP * 0.95, true), (MAX_STEP * 1.05, false)] {
        let mut texts = lines_at(&CODE, 1.2);
        for r in texts.iter_mut().skip(2) {
            r.y -= (step - 1.2) * SIZE;
        }
        assert_eq!(one_block(&texts), one, "{step}");
    }
    // A line of other text between them parts them.
    let mut texts = lines_at(&CODE, 1.2);
    texts.insert(
        2,
        run(
            "Some words of text here",
            50.0,
            texts[1].y - 0.5 * SIZE,
            99,
            FontKind::Unknown,
        ),
    );
    assert!(blocks(&texts).iter().all(|b| b.len() < texts.len() - 1));
}

#[test]
fn a_line_with_any_other_face_in_it_is_a_line_of_text() {
    // A line of 20 ink characters with `k` of them in another face.
    let with_other = |k: usize| {
        let mut texts = lines_at(&CODE, 1.2);
        let mono = 20 - k;
        let line = &mut texts[1];
        line.text = "m".repeat(mono);
        line.w = mono as f32 * ADV;
        let mut other = run(
            &"p".repeat(k),
            line.x + line.w + ADV,
            line.y,
            1,
            FontKind::Unknown,
        );
        other.w = k as f32 * ADV;
        texts.insert(2, other);
        texts
    };
    // MONO_LINE_SHARE is all of a line's ink: with none in another face the line is a line of
    // the block; with one character in another face it is a line of text, and the block stops
    // over it.
    assert_eq!(MONO_LINE_SHARE, 1.0);
    assert!(one_block(&lines_at(&CODE, 1.2)));
    let b = blocks(&with_other(1));
    assert!(b.iter().all(|b| !b.contains(&1)), "{b:?}");
}

#[test]
fn comments_aligned_after_their_values_keep_a_block() {
    // Most lines with wide white space before an aligned comment.
    let lines = lines_at(
        &[
            (0.0, "db: alpha      # main"),
            (0.0, "schema: beta   # tables"),
            (0.0, "stage:         # files"),
            (2.0, "name: gamma"),
            (2.0, "url: s3://x/"),
        ],
        1.2,
    );
    assert!(one_block(&lines));
}

#[test]
fn a_run_is_a_block_as_a_whole_or_not_at_all() {
    // A run of lines in the face whose first line stands off the grid: the run is no block,
    // and its part from the second line on, which would be one alone, is none either.
    let off = lines_at(
        &[
            (0.5, "x"),
            (0.0, "a:"),
            (2.0, "b: 1"),
            (2.0, "c: 2"),
            (0.0, "d:"),
        ],
        1.2,
    );
    assert!(blocks(&off).is_empty());
    assert!(one_block(&off[1..]));
    // A run with its lines at the left edge first: one block, those lines included.
    let edge = lines_at(
        &[
            (0.0, "# spec"),
            (0.0, "db: alpha"),
            (0.0, "stage:"),
            (2.0, "name: g"),
            (2.0, "url: u"),
        ],
        1.2,
    );
    assert!(one_block(&edge));
}

#[test]
fn lines_set_flush_right_are_no_block() {
    // Amounts set flush right: they start in other columns and end in one.
    let amounts = lines_at(
        &[
            (2.0, "8,60"),
            (0.0, "121,74"),
            (1.0, "40,70"),
            (2.0, "3,10"),
        ],
        1.2,
    );
    const { assert!(4.0 > FLUSH_RIGHT_SHARE * 4.0) };
    assert!(blocks(&amounts).is_empty());
    // Two of four ending in one column is no flush right edge.
    let two = lines_at(
        &[(0.0, "ab:"), (2.0, "cd: 7"), (4.0, "e: 9"), (6.0, "f")],
        1.2,
    );
    const { assert!(2.0 <= FLUSH_RIGHT_SHARE * 4.0) };
    assert!(one_block(&two));
    // Three of four that end in one column from one start are lines of one length.
    let alike = lines_at(
        &[(0.0, "a:"), (2.0, "b: 1"), (2.0, "c: 2"), (2.0, "d: 3")],
        1.2,
    );
    assert!(one_block(&alike));
}

#[test]
fn a_line_that_is_a_column_of_a_wider_line_is_no_line_of_a_block() {
    let mut texts = lines_at(&CODE, 1.2);
    // Text far right on the line of the second line, outside the runs looked at.
    texts.push(run("99,00", 400.0, texts[1].y, 1, FontKind::Monospace));
    let ids: Vec<u32> = (0..CODE.len() as u32).collect();
    let per: HashMap<u32, u32> = texted_per_line(&texts);
    assert!(mono_blocks(&texts, &ids, &per, Default::default()).is_empty());
    // Looked at with it, the line has a column gap.
    assert!(blocks(&texts).is_empty() || blocks(&texts)[0].len() < texts.len());
}

#[test]
fn text_in_a_proportional_face_makes_no_block() {
    let texts: Vec<TextRun> = lines_at(&CODE, 1.2)
        .into_iter()
        .map(|mut r| {
            r.font_kind = FontKind::Unknown;
            r
        })
        .collect();
    assert!(blocks(&texts).is_empty());
}

/// A page with the block of [`CODE`] and `alone` lines in the monospaced face that stand
/// alone (an address under a line of text under the block).
fn page_with_lines_alone(alone: usize) -> Vec<TextRun> {
    let mut texts = lines_at(&CODE, 1.2);
    // A line of text parts the block from the lines alone.
    texts.push(run(
        "Some words of text",
        50.0,
        500.0,
        CODE.len() as u32,
        FontKind::Unknown,
    ));
    for k in 0..alone {
        let line = CODE.len() as u32 + 1 + k as u32;
        texts.push(run(
            "Musterweg 1",
            50.0,
            400.0 - k as f32 * 4.0 * SIZE,
            line,
            FontKind::Monospace,
        ));
    }
    texts
}

#[test]
fn a_page_has_blocks_when_most_of_its_monospaced_lines_stand_in_them() {
    use layoutregions::segment::mono::BLOCKED_SHARE;
    let lines = CODE.len();
    // As many lines alone as in the block: half of them in the block.
    let even = page_with_lines_alone(lines);
    assert!(lines as f32 >= BLOCKED_SHARE * (2 * lines) as f32);
    assert!(has_blocks(&even));
    // One more alone: the face is the face of the page's data.
    let more = page_with_lines_alone(lines + 1);
    assert!((lines as f32) < BLOCKED_SHARE * (2 * lines + 1) as f32);
    assert!(!has_blocks(&more));
}

#[test]
fn rows_of_columns_are_no_block() {
    use layoutregions::segment::mono::{COLUMNED_SHARE, WIDE_GAP};
    let cell = " ".repeat(WIDE_GAP.ceil() as usize);
    let row = format!("a{cell}1,00{cell}10 %");
    let mut lines: Vec<(f32, &str)> = vec![
        (0.0, "x:"),
        (2.0, "y"),
        (2.0, "z"),
        (4.0, "w"),
        (0.0, "v:"),
        (2.0, "u"),
        (2.0, "t"),
        (0.0, "s"),
    ];
    // Two of eight lines rows of three cells: a quarter.
    lines[1] = (2.0, row.as_str());
    lines[2] = (2.0, row.as_str());
    const { assert!(2.0 <= COLUMNED_SHARE * 8.0) };
    assert!(one_block(&lines_at(&lines, 1.2)));
    // Three: a table set in the face.
    lines[5] = (2.0, row.as_str());
    const { assert!(3.0 > COLUMNED_SHARE * 8.0) };
    assert!(blocks(&lines_at(&lines, 1.2)).is_empty());
    // One gap a line on every line, a comment aligned in one column after its value, is no
    // row of columns, also where two comments end in one column.
    let comments: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(k, (i, _))| {
            let value = format!("v{}", "x".repeat(k % 3));
            let pad = 12 - *i as usize - value.len();
            format!("{value}{} # {}", " ".repeat(pad), "c".repeat(1 + k % 2))
        })
        .collect();
    let aligned: Vec<(f32, &str)> = lines
        .iter()
        .zip(&comments)
        .map(|((i, _), c)| (*i, c.as_str()))
        .collect();
    assert!(one_block(&lines_at(&aligned, 1.2)));
}

#[test]
fn rows_that_end_in_a_column_of_amounts_are_no_block() {
    // Rows of a list with an amount set flush right after a gap, each over an indented line:
    // the amounts are a column.
    let rows = lines_at(
        &[
            (0.0, "1  Muster Kasse        324,88"),
            (3.0, "Beitrag 08"),
            (0.0, "2  Muster Gilde         69,02"),
            (3.0, "Umlage 08"),
            (0.0, "3  Muster Bund       1.737,33"),
            (3.0, "Beitrag 08"),
        ],
        1.2,
    );
    assert!(blocks(&rows).is_empty());
    // Comments after a gap that end where they end: code.
    let code = lines_at(
        &[
            (0.0, "db: alpha        # main"),
            (2.0, "x: 1"),
            (0.0, "schema: beta     # where tables live"),
            (2.0, "y: 2"),
            (0.0, "stage: gamma     # files"),
            (2.0, "z: 3"),
        ],
        1.2,
    );
    assert!(one_block(&code));
}

#[test]
fn a_block_is_set_no_larger_than_the_text_around_it() {
    use layoutregions::segment::mono::CODE_SIZE_TIE;
    let page = |factor: f32| {
        let mut texts = lines_at(&CODE, 1.2);
        for r in &mut texts {
            r.size *= factor;
        }
        texts.push(run(
            "Some words of text",
            50.0,
            500.0,
            CODE.len() as u32,
            FontKind::Unknown,
        ));
        texts
    };
    let near = page(1.0 + CODE_SIZE_TIE * 0.8);
    assert!(has_blocks(&near));
    let larger = page(1.0 + CODE_SIZE_TIE * 1.6);
    assert!(!has_blocks(&larger));
}

#[test]
fn a_listing_goes_on_over_a_page_break_when_a_part_of_it_is_code() {
    use layoutregions::segment::mono::{EdgePage, listing_edges};
    // Page 1 ends in CODE, page 2 starts with one flat line: both are the listing's.
    let first = lines_at(&CODE, 1.2);
    let tail = vec![run("# end", 50.0, 780.0, 0, FontKind::Monospace)];
    let pages = [
        EdgePage {
            texts: &first,
            furniture: &[],
        },
        EdgePage {
            texts: &tail,
            furniture: &[],
        },
    ];
    let edges = listing_edges(&pages);
    assert_eq!(edges[0].ends, Some(0));
    assert_eq!(edges[1].starts, Some(0));
    // Two flat parts: no code, no edges.
    let flat = lines_at(&[(0.0, "a: 1"), (0.0, "b: 2")], 1.2);
    let pages = [
        EdgePage {
            texts: &flat,
            furniture: &[],
        },
        EdgePage {
            texts: &tail,
            furniture: &[],
        },
    ];
    let edges = listing_edges(&pages);
    assert!(edges.iter().all(|e| e.starts.is_none() && e.ends.is_none()));
    // A line of text after the listing ends the page's text: it goes on no further.
    let mut ended = lines_at(&CODE, 1.2);
    ended.push(run(
        "Some words of text",
        50.0,
        500.0,
        CODE.len() as u32,
        FontKind::Unknown,
    ));
    let pages = [
        EdgePage {
            texts: &ended,
            furniture: &[],
        },
        EdgePage {
            texts: &tail,
            furniture: &[],
        },
    ];
    assert!(listing_edges(&pages)[1].starts.is_none());
}

#[test]
fn a_page_without_code_lines_has_code_in_its_text_only_a_word_space_from_it() {
    use layoutregions::segment::mono::{Face, SPAN_GAP};
    // Text, then code a gap of `gap` sizes after it on one line.
    let page = |gap: f32| {
        let text = run("set the key", 50.0, 700.0, 0, FontKind::Unknown);
        let x = text.x + text.w + gap * SIZE;
        vec![text, run("auto_ingest", x, 700.0, 0, FontKind::Monospace)]
    };
    let near = page(SPAN_GAP * 0.8);
    assert!(face_of(&near) == Some(Face::Code));
    let far = page(SPAN_GAP * 1.5);
    assert!(face_of(&far) != Some(Face::Code));
}

#[test]
fn a_page_of_running_text_and_unproven_code_is_unsure_and_without_it_data() {
    use layoutregions::segment::mono::{Face, RUNNING_LINES, RUNNING_WORDS, page_face};
    // `lines` lines of `words` words of text, then a flat line of code.
    let page = |lines: usize, words: usize| {
        let text: Vec<String> = (0..lines).map(|_| vec!["word"; words].join(" ")).collect();
        let mut texts: Vec<TextRun> = text
            .iter()
            .enumerate()
            .map(|(k, t)| {
                run(
                    t,
                    50.0,
                    700.0 - k as f32 * 14.0,
                    k as u32,
                    FontKind::Unknown,
                )
            })
            .collect();
        texts.push(run("id: 1", 50.0, 500.0, lines as u32, FontKind::Monospace));
        texts
    };
    let face =
        |t: &[TextRun]| page_face(t, &texted_per_line(t), Default::default(), &[]).map(|f| f.face);
    assert_eq!(
        face(&page(RUNNING_LINES, RUNNING_WORDS)),
        Some(Face::Unsure)
    );
    assert_eq!(
        face(&page(RUNNING_LINES - 1, RUNNING_WORDS)),
        Some(Face::Data)
    );
    assert_eq!(
        face(&page(RUNNING_LINES, RUNNING_WORDS - 1)),
        Some(Face::Data)
    );
}

#[test]
fn code_set_larger_than_text_right_around_it_is_data() {
    use layoutregions::segment::mono::{AROUND, Face, RUNNING_LINES, RUNNING_WORDS, page_face};
    // Running text far over, a small label `dist` sizes over a line of the face.
    let page = |dist: f32| {
        let text = ["word"; RUNNING_WORDS].join(" ");
        let mut texts: Vec<TextRun> = (0..RUNNING_LINES)
            .map(|k| {
                run(
                    &text,
                    50.0,
                    750.0 - k as f32 * 14.0,
                    k as u32,
                    FontKind::Unknown,
                )
            })
            .collect();
        let n = RUNNING_LINES as u32;
        let mut label = run("Amount", 50.0, 500.0 + dist * SIZE, n, FontKind::Unknown);
        label.size = 6.0;
        texts.push(label);
        texts.push(run("12,50", 50.0, 500.0, n + 1, FontKind::Monospace));
        texts
    };
    let face =
        |t: &[TextRun]| page_face(t, &texted_per_line(t), Default::default(), &[]).map(|f| f.face);
    assert_eq!(face(&page(AROUND * 0.8)), Some(Face::Data));
    assert_eq!(face(&page(AROUND * 1.2)), Some(Face::Unsure));
}

#[test]
fn code_in_a_line_of_text_is_code_and_a_value_a_cell_gap_away_or_in_a_grid_is_not() {
    use layoutregions::Bounds;
    use layoutregions::segment::mono::{SPAN_GAP, code_text};
    // Line 0: text with a key in the face a word space after it. Line 1: a label and its value
    // in the face a cell gap after it.
    let text = run("set the key", 50.0, 700.0, 0, FontKind::Unknown);
    let key = run(
        "auto_ingest",
        text.x + text.w + 0.3 * SIZE,
        700.0,
        0,
        FontKind::Monospace,
    );
    let label = run("Total", 50.0, 680.0, 1, FontKind::Unknown);
    let value = run(
        "12,50",
        label.x + label.w + SPAN_GAP * 1.5 * SIZE,
        680.0,
        1,
        FontKind::Monospace,
    );
    let texts = vec![text, key, label, value];
    let per_line = texted_per_line(&texts);
    assert_eq!(
        code_text(
            layoutregions::segment::mono::page_face(&texts, &per_line, Default::default(), &[])
                .as_ref(),
            &texts,
            &[]
        ),
        vec![true, true, false, false]
    );
    // The same line in a cell of a grid of drawn lines is the cell's text.
    let grid = Bounds {
        x0: 40.0,
        y0: 690.0,
        x1: 400.0,
        y1: 720.0,
    };
    assert_eq!(
        code_text(
            layoutregions::segment::mono::page_face(&texts, &per_line, Default::default(), &[])
                .as_ref(),
            &texts,
            &[grid]
        ),
        vec![false; 4]
    );
    // A grid elsewhere on the page changes nothing.
    let away = Bounds {
        y0: 100.0,
        y1: 200.0,
        ..grid
    };
    assert_eq!(
        code_text(
            layoutregions::segment::mono::page_face(&texts, &per_line, Default::default(), &[])
                .as_ref(),
            &texts,
            &[away]
        ),
        vec![true, true, false, false]
    );
}

/// A page of running text with one line of `n` pairs of a word and a key in the face a word
/// space after it, and one flat line all in the face: the page is judged with work that grows
/// as its runs do, not with their square.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn a_line_of_many_runs_is_judged_in_work_about_its_runs() {
    use layoutregions::segment::mono::page_face;
    use layoutregions::work_steps;
    let page = |n: usize| {
        let text = ["word"; 8].join(" ");
        let mut texts: Vec<TextRun> = (0..2)
            .map(|k| run(&text, 50.0, 750.0 - k as f32 * 14.0, k, FontKind::Unknown))
            .collect();
        let mut x = 50.0;
        for _ in 0..n {
            let word = run("see", x, 600.0, 2, FontKind::Unknown);
            x += word.w + 0.3 * SIZE;
            let key = run("key", x, 600.0, 2, FontKind::Monospace);
            x += key.w + 0.3 * SIZE;
            texts.push(word);
            texts.push(key);
        }
        texts.push(run("id: 1", 50.0, 500.0, 3, FontKind::Monospace));
        texts
    };
    let steps = |n: usize| {
        let texts = page(n);
        let per_line = texted_per_line(&texts);
        let before = work_steps();
        let face = page_face(&texts, &per_line, Default::default(), &[]);
        assert!(face.is_some());
        before.zip(work_steps()).map(|(b, a)| a - b)
    };
    if let (Some(half), Some(full)) = (steps(2_000), steps(4_000)) {
        // A linear judgement doubles the steps; a walk of the line for each run of it makes
        // them four times as many. Three is between, with room for the sorts.
        assert!(
            full <= 3 * half,
            "{full} steps against {half} for half the runs"
        );
    }
}

#[test]
fn a_far_indent_is_written_as_at_most_max_pad_blanks_and_its_size_is_known_first() {
    use layoutregions::segment::mono::{MAX_PAD, block_size};
    // A listing whose last line stands `indent` characters right of the block's left edge.
    let text_of = |indent: usize| {
        let mut lines: Vec<(f32, &str)> = CODE.to_vec();
        lines.push((indent as f32, "end"));
        let texts = lines_at(&lines, 1.2);
        let ids: Vec<u32> = (0..texts.len() as u32).collect();
        let text = block_text(&texts, &ids);
        assert_eq!(block_size(&texts, &ids), text.join("\n").len());
        text
    };
    let last = |indent: usize| text_of(indent).last().cloned().unwrap_or_default();
    assert_eq!(last(MAX_PAD - 1), format!("{}end", " ".repeat(MAX_PAD - 1)));
    assert_eq!(last(MAX_PAD + 50), format!("{}end", " ".repeat(MAX_PAD)));
}

/// A page of two lines of running text over a listing shaped as code, in the order of its
/// places.
fn code_page() -> layoutregions::PageIn {
    let mut texts: Vec<TextRun> = (0..2)
        .map(|k| {
            run(
                "the pipe reads each new file once and keeps a note",
                50.0,
                740.0 - k as f32 * 14.0,
                k,
                FontKind::Unknown,
            )
        })
        .collect();
    for (k, (indent, line)) in [
        (0.0, "pipe:"),
        (2.0, "name: load_events"),
        (2.0, "source:"),
        (4.0, "stage: gamma_stage"),
    ]
    .iter()
    .enumerate()
    {
        texts.push(run(
            line,
            50.0 + indent * ADV,
            700.0 - k as f32 * PITCH,
            2 + k as u32,
            FontKind::Monospace,
        ));
    }
    layoutregions::PageIn {
        page: 0,
        size: [600.0, 800.0],
        turn: 0,
        texts,
        rules: Vec::new(),
        boxes: Vec::new(),
        pictures: Vec::new(),
        codes: Vec::new(),
        given: Vec::new(),
        face: layoutregions::FaceIn::Unjudged,
    }
}

/// The segments of `page` and the kinds the typers and the arbitration decide, with how many
/// times the use of the face was judged meanwhile.
fn engine(
    page: &layoutregions::PageIn,
) -> (
    layoutregions::segment::Segments,
    Vec<layoutregions::Kind>,
    u64,
) {
    use layoutregions::file::{FilePage, learn};
    use layoutregions::segment::mono::page_face_calls;
    let none = |_: &str| false;
    let before = page_face_calls().unwrap_or(0);
    let file = [FilePage::of(page)];
    let facts = learn(&file, false, &none);
    let index = layoutregions::typers::FileIndex::new(&facts);
    let structure = layoutregions::segment::drawn::drawn(page, &|_| true);
    let limits = layoutregions::Limits::default();
    let segs = layoutregions::segment::segment_page(page, &limits, &|| false);
    let (segs, typed) =
        layoutregions::typers::type_page(page, &structure, segs, &facts, &index, &none, &limits);
    let kinds = layoutregions::arbitrate(&segs, &typed, &layoutregions::Margins::default())
        .iter()
        .map(|d| d.kind)
        .collect();
    let calls = page_face_calls().unwrap_or(0) - before;
    (segs, kinds, calls)
}

/// The engine reads the use of the face the host judged (`PageIn::face`) and judges no more;
/// a host that gives none has it judged once, by the segmentation, and the typers read that.
#[test]
fn the_engine_judges_the_face_once_and_reads_the_judgement_it_is_given() {
    use layoutregions::Kind;
    use layoutregions::segment::mono::{Face, PageFace};
    let page = code_page();
    let (segs, kinds, calls) = engine(&page);
    assert_eq!(segs.face.as_ref().map(|f| f.face), Some(Face::Code));
    assert!(kinds.contains(&Kind::Preformatted), "{kinds:?}");
    if cfg!(debug_assertions) {
        assert_eq!(calls, 1, "judgements without a face given");
    }
    // The host says the face is the face of the page's data: no block, and no judgement.
    let mut given = page.clone();
    let data = PageFace {
        face: Face::Data,
        blocks: Vec::new(),
        plain: Vec::new(),
    };
    given.face = layoutregions::FaceIn::Judged(data.clone());
    let (segs, kinds, calls) = engine(&given);
    assert_eq!(segs.face, Some(data));
    assert!(!kinds.contains(&Kind::Preformatted), "{kinds:?}");
    if cfg!(debug_assertions) {
        assert_eq!(calls, 0, "judgements with a face given");
    }
    // The judgement the host gives is the engine's own: the same kinds.
    let mut same = page.clone();
    same.face = layoutregions::FaceIn::Judged(
        layoutregions::segment::mono::judged(
            &page,
            &texted_per_line(&page.texts),
            Default::default(),
            &[],
        )
        .expect("a page with a run in the face"),
    );
    assert_eq!(engine(&same).1, engine(&page).1);
    // A page the host judged to have no run in the face: no judgement either.
    let mut plain = page.clone();
    for r in &mut plain.texts {
        r.font_kind = FontKind::Unknown;
    }
    plain.face = layoutregions::FaceIn::NoFace;
    let (segs, kinds, calls) = engine(&plain);
    assert_eq!(segs.face, None);
    assert!(!kinds.contains(&Kind::Preformatted), "{kinds:?}");
    if cfg!(debug_assertions) {
        assert_eq!(calls, 0, "judgements of a page without the face");
    }
}

/// The runs of a page handed in another order are put in the order of their places, and the
/// face the host gave names the same runs there.
#[test]
fn the_order_of_the_runs_renames_the_face_with_them() {
    use layoutregions::segment::mono::{Face, PageFace};
    let mut page = code_page();
    page.texts.reverse();
    let n = page.texts.len() as u32;
    // The listing is the first four runs of the reversed page, its last line first.
    page.face = layoutregions::FaceIn::Judged(PageFace {
        face: Face::Code,
        blocks: vec![(0..4).collect()],
        plain: Vec::new(),
    });
    let texts = |p: &layoutregions::PageIn, ids: &[u32]| -> Vec<String> {
        let mut t: Vec<String> = ids
            .iter()
            .map(|&i| p.texts[i as usize].text.clone())
            .collect();
        t.sort();
        t
    };
    let want = texts(&page, &(0..4).collect::<Vec<_>>());
    let order = layoutregions::RunOrder::of(&page).expect("out of place order");
    let layoutregions::FaceIn::Judged(face) = &order.page.face else {
        panic!("the face goes with the page");
    };
    assert_eq!(texts(&order.page, &face.blocks[0]), want);
    assert!(face.blocks[0].iter().all(|&i| i < n));
    // And back: the segments of the ordered page name the runs of the page handed in.
    let limits = layoutregions::Limits::default();
    let mut segs = layoutregions::segment::segment_page(&order.page, &limits, &|| false);
    order.segments_back(&mut segs);
    let layoutregions::FaceIn::Judged(given) = &page.face else {
        unreachable!()
    };
    assert_eq!(segs.face.as_ref(), Some(given));
}

/// A page the engine judges itself is judged on its runs in the order of their places,
/// whatever order they are handed in: the same judgement, named by the ids handed in.
#[test]
fn the_engine_judges_a_page_in_the_order_of_its_places() {
    let page = code_page();
    let want = layoutregions::segment::mono::judged(
        &page,
        &texted_per_line(&page.texts),
        Default::default(),
        &[],
    )
    .expect("a page with a run in the face");
    let mut reversed = page.clone();
    reversed.texts.reverse();
    let n = reversed.texts.len() as u32;
    let got = layoutregions::segment::mono::judged(
        &reversed,
        &texted_per_line(&reversed.texts),
        Default::default(),
        &[],
    )
    .expect("a page with a run in the face");
    assert_eq!(got.face, want.face);
    let back = |ids: &[u32]| -> Vec<u32> {
        let mut v: Vec<u32> = ids.iter().map(|&i| n - 1 - i).collect();
        v.sort_unstable();
        v
    };
    let sorted = |ids: &[u32]| -> Vec<u32> {
        let mut v = ids.to_vec();
        v.sort_unstable();
        v
    };
    assert_eq!(got.blocks.len(), want.blocks.len());
    for (g, w) in got.blocks.iter().zip(&want.blocks) {
        assert_eq!(back(g), sorted(w));
    }
}

/// A face that names a run the page does not have was judged on other runs: a bug of the
/// host, which a debug build stops on instead of reading around it.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "names a run it does not have")]
fn a_face_that_names_a_run_the_page_does_not_have_stops_a_debug_build() {
    use layoutregions::segment::mono::{Face, PageFace};
    let mut page = code_page();
    page.face = layoutregions::FaceIn::Judged(PageFace {
        face: Face::Code,
        blocks: vec![vec![0, 1, 99]],
        plain: Vec::new(),
    });
    let _ = engine(&page);
}

/// A run of more digits than letters is a figure (a number, an amount, a date), never code.
#[test]
fn a_run_of_more_digits_than_letters_is_no_code() {
    use layoutregions::segment::mono::mostly_figures;
    assert!(mostly_figures("5.003 90"));
    assert!(mostly_figures("2026"));
    assert!(mostly_figures("v1.2.3"));
    assert!(!mostly_figures("port_8080"));
    assert!(!mostly_figures("utf8"));
    assert!(!mostly_figures("x2"));
}

/// The code spans of a page are the engine's answer (`code_spans`): a run of the face inside
/// the text of its line (on its baseline, no larger, a word space from it) on a page whose
/// face is code, and no figure. These are the span cases the PDF reader tested on its own.
#[test]
fn a_span_is_judged_by_the_engine() {
    use layoutregions::segment::mono::{CODE_SIZE_TIE, Face, SPAN_GAP, code_spans};
    // Text, then a run of the face `gap` sizes after it, `size` times as large and `rise`
    // sizes off the baseline, then text again a word space after it.
    let line = |key: &str, gap: f32, size: f32, rise: f32| {
        let text = run("set the key", 50.0, 700.0, 0, FontKind::Unknown);
        let mut code = run(
            key,
            text.x + text.w + gap * SIZE,
            700.0 + rise * SIZE,
            0,
            FontKind::Monospace,
        );
        code.size = SIZE * size;
        code.w *= size;
        let after = run(
            "to true",
            code.x + code.w + 0.3 * SIZE,
            700.0,
            0,
            FontKind::Unknown,
        );
        vec![text, code, after]
    };
    let spans = |t: &[TextRun], face: Face| code_spans(Some(face), t);
    let code = |gap: f32, size: f32, rise: f32| {
        spans(&line("auto_ingest", gap, size, rise), Face::Code) == vec![false, true, false]
    };
    // Size and baseline: within CODE_SIZE_TIE is a span, past it is none.
    for (size, rise) in [(1.04, 0.0), (0.8, 0.0), (1.0, 0.04), (1.0, -0.04)] {
        assert!(code(0.3, size, rise), "{size} {rise}");
    }
    let past = 2.0 * CODE_SIZE_TIE;
    for (size, rise) in [(1.0 + past, 0.0), (1.0, 0.11), (1.0, -0.11)] {
        assert!(!code(0.3, size, rise), "{size} {rise}");
    }
    // Gap: a word space is a span, a cell gap on both sides is none.
    assert!(code(SPAN_GAP * 0.8, 1.0, 0.0));
    let mut far = line("auto_ingest", SPAN_GAP * 1.5, 1.0, 0.0);
    far[2].x += SPAN_GAP * 1.5 * SIZE;
    assert_eq!(spans(&far, Face::Code), vec![false; 3]);
    // A figure a word space from the text is a value, not code.
    assert_eq!(
        spans(&line("2026", 0.3, 1.0, 0.0), Face::Code),
        vec![false; 3]
    );
    // On a page whose face is data or unsure no run is a span.
    let t = line("auto_ingest", 0.3, 1.0, 0.0);
    assert_eq!(spans(&t, Face::Data), vec![false; 3]);
    assert_eq!(spans(&t, Face::Unsure), vec![false; 3]);
}

/// The shape the PDF reader judged as data with a rule of its own (more lines alone in the
/// face than lines that hold it): two lines of text with a word of the face in each, and a
/// column of flat lines alone in the face (an address). The engine judges it alone: without
/// running text the face is the face of the page's data and no span is read; with running
/// text and the column flat it is unsure, and no span is read either. Only listings shaped as
/// code make the face code, with its spans.
#[test]
fn a_data_column_in_the_face_is_data_by_the_engine() {
    use layoutregions::segment::mono::{Face, RUNNING_WORDS, code_spans, page_face};
    // `words` words of text before the word of the face on each of the two lines; a column of
    // three lines alone in the face under them, each `indent` characters in.
    let page = |words: usize, indent: [f32; 3]| {
        let mut texts = Vec::new();
        for k in 0..2u32 {
            let lead = vec!["word"; words].join(" ");
            let text = run(&lead, 50.0, 700.0 - k as f32 * 14.0, k, FontKind::Unknown);
            let x = text.x + text.w + 0.3 * SIZE;
            texts.push(text);
            texts.push(run(
                "fetch_all",
                x,
                700.0 - k as f32 * 14.0,
                k,
                FontKind::Monospace,
            ));
        }
        for (k, i) in indent.iter().enumerate() {
            texts.push(run(
                "Quillon Row 4",
                50.0 + i * ADV,
                640.0 - k as f32 * PITCH,
                2 + k as u32,
                FontKind::Monospace,
            ));
        }
        texts
    };
    let judge = |t: &[TextRun]| {
        let face = page_face(t, &texted_per_line(t), Default::default(), &[]).map(|f| f.face);
        let spans = code_spans(face, t).iter().filter(|s| **s).count();
        (face, spans)
    };
    let flat = [0.0; 3];
    assert_eq!(judge(&page(RUNNING_WORDS - 1, flat)), (Some(Face::Data), 0));
    assert_eq!(judge(&page(RUNNING_WORDS, flat)), (Some(Face::Unsure), 0));
    // Indented on the grid of the face, the column is a listing: code, and the words are
    // spans.
    assert_eq!(
        judge(&page(RUNNING_WORDS, [0.0, 2.0, 4.0])),
        (Some(Face::Code), 2)
    );
}

/// A code span is judged as a whole: the runs of the face next to each other on a line, with no
/// text of another face between them (a blank of the face included), are one stretch, judged
/// by its first and last ink and by its text. A span drawn in one run or cut in three (a bold
/// word in its middle, a kerning cut) gets the same answer for every run.
#[test]
fn a_span_drawn_in_several_runs_is_judged_as_one() {
    use layoutregions::segment::mono::{Face, code_spans};
    // "call", then the span in `parts` a word space after it, then " now" a word space after.
    let line = |parts: &[&str]| {
        let text = run("call", 50.0, 700.0, 0, FontKind::Unknown);
        let mut x = text.x + text.w + 0.3 * SIZE;
        let mut out = vec![text];
        for p in parts {
            let r = run(p, x, 700.0, 0, FontKind::Monospace);
            x += r.w;
            out.push(r);
        }
        out.push(run("now", x + 0.3 * SIZE, 700.0, 0, FontKind::Unknown));
        out
    };
    let spans = |t: &[TextRun]| code_spans(Some(Face::Code), t);
    assert_eq!(
        spans(&line(&["fetch_rows(limit, offset)"])),
        vec![false, true, false]
    );
    let mut three = line(&["fetch_rows(", "limit", ", offset)"]);
    three[2].bold = true;
    assert_eq!(spans(&three), vec![false, true, true, true, false]);
    // A blank of the face between two words of the span is part of it.
    assert_eq!(
        spans(&line(&["fetch_rows(limit,", " ", "offset)"])),
        vec![false, true, true, true, false]
    );
    // A figure is judged on the text of the whole stretch: no span, however it is cut.
    assert_eq!(spans(&line(&["2026-11"])), vec![false; 3]);
    assert_eq!(spans(&line(&["2026", "-11"])), vec![false; 4]);
    // The order the runs come in changes nothing.
    let mut shuffled = three.clone();
    shuffled.reverse();
    assert_eq!(spans(&shuffled), vec![false, true, true, true, false]);
}

/// A running header or footer in the monospaced face is left out of the judgement of the
/// page's use of the face: a page of running text whose only run in the face is its footer has
/// no face, and the footer is named among the runs that leave the face. Without its line named
/// as running, the footer alone makes the page's use of the face a question.
#[test]
fn a_running_line_in_the_face_is_left_out_of_the_judgement() {
    use layoutregions::segment::mono::{out_of_face, page_face};
    let texts = vec![
        run(
            "The pipe reads each new file once and keeps a note of it,",
            50.0,
            700.0,
            0,
            FontKind::Proportional,
        ),
        run(
            "so a file that is written again is not read a second time.",
            50.0,
            686.0,
            1,
            FontKind::Proportional,
        ),
        run("QWERTY-0042 R7", 50.0, 40.0, 2, FontKind::Monospace),
    ];
    let per_line = texted_per_line(&texts);
    let judged = |running: &[u32]| page_face(&texts, &per_line, Default::default(), running);
    assert!(judged(&[]).is_some(), "the footer is judged when not named");
    assert_eq!(judged(&[2]), None);
    assert_eq!(out_of_face(None, &texts, &[2]), vec![2]);
    assert!(out_of_face(None, &texts, &[]).is_empty());
}

/// On a page whose face is the face of its data every run in the face leaves it but the runs
/// of a listing that goes on over a page break (the blocks of the judgement); on a code page
/// none does. Runs in another face are never named.
#[test]
fn on_a_data_page_only_a_continued_listing_keeps_the_face() {
    use layoutregions::segment::mono::{Face, PageFace, out_of_face};
    let texts = vec![
        run("table: final_events", 50.0, 700.0, 0, FontKind::Monospace),
        run("Total", 50.0, 680.0, 1, FontKind::Proportional),
        run("277.50", 200.0, 680.0, 1, FontKind::Monospace),
        run("Freight", 50.0, 668.0, 2, FontKind::Monospace),
    ];
    let face = |face: Face| PageFace {
        face,
        blocks: vec![vec![0]],
        plain: Vec::new(),
    };
    assert_eq!(
        out_of_face(Some(&face(Face::Data)), &texts, &[]),
        vec![2, 3]
    );
    assert!(out_of_face(Some(&face(Face::Code)), &texts, &[]).is_empty());
    assert!(out_of_face(Some(&face(Face::Unsure)), &texts, &[]).is_empty());
    // A running line leaves the face on a page of any use, a kept block's run too.
    assert_eq!(out_of_face(Some(&face(Face::Code)), &texts, &[0]), vec![0]);
    assert_eq!(
        out_of_face(Some(&face(Face::Data)), &texts, &[0]),
        vec![0, 2, 3]
    );
}
