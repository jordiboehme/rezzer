// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The preformatted blocks of `segment::mono`: each constant moved both ways.

use std::collections::HashMap;

use layoutregions::extract::table::texted_per_line;
use layoutregions::segment::mono::{
    FLUSH_RIGHT_SHARE, FOLLOW, GRID_TIE, MIN_BLOCK_LINES, MIN_INDENTED, MONO_LINE_SHARE,
    block_text, mono_blocks,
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

fn blocks(texts: &[TextRun]) -> Vec<Vec<u32>> {
    let ids: Vec<u32> = (0..texts.len() as u32).collect();
    mono_blocks(texts, &ids, &texted_per_line(texts))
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
fn lines_follow_each_other_within_the_reach() {
    assert!(one_block(&lines_at(&CODE, FOLLOW * 0.95)));
    assert!(blocks(&lines_at(&CODE, FOLLOW * 1.05)).is_empty());
}

#[test]
fn a_line_with_another_face_in_it_is_a_line_of_the_block_up_to_a_share() {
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
    let few = ((1.0 - MONO_LINE_SHARE) * 20.0).floor() as usize;
    assert!(one_block(&with_other(few)));
    // More than the share: the line is a line of text, and the block stops over it.
    let b = blocks(&with_other(few + 2));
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
    assert!(mono_blocks(&texts, &ids, &per).is_empty());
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
/// alone (an address, far under the block).
fn page_with_lines_alone(alone: usize) -> Vec<TextRun> {
    let mut texts = lines_at(&CODE, 1.2);
    for k in 0..alone {
        let line = CODE.len() as u32 + k as u32;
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
    use layoutregions::segment::mono::{BLOCKED_SHARE, page_has_blocks};
    let lines = CODE.len();
    // As many lines alone as in the block: half of them in the block.
    let even = page_with_lines_alone(lines);
    assert!(lines as f32 >= BLOCKED_SHARE * (2 * lines) as f32);
    assert!(page_has_blocks(&even, &texted_per_line(&even)));
    // One more alone: the face is the face of the page's data.
    let more = page_with_lines_alone(lines + 1);
    assert!((lines as f32) < BLOCKED_SHARE * (2 * lines + 1) as f32);
    assert!(!page_has_blocks(&more, &texted_per_line(&more)));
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
