// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Check boxes drawn on an order form: a small square in the page content, ticked by two
//! crossed strokes (drawn by a form XObject or in the page content) or by a tick glyph, its
//! label beside it or, in a grid of options, the row head on its left and the column head
//! above.

use super::*;
use common::{hrule, show};

/// The size of the labels and of the body text of every page here.
const SIZE: f32 = 9.0;
/// The side of a check box: 8 points at 9 point text, as the forms this models draw it.
const SIDE: f32 = 8.0;

/// How a box is ticked.
#[derive(Clone, Copy, PartialEq)]
enum Tick {
    /// Not at all.
    Empty,
    /// Two crossed strokes drawn by the form XObject `/Xm` at the box's corner.
    Form,
    /// Two crossed strokes drawn in the page content.
    Strokes,
    /// A glyph of Helvetica (`/F1`) in the box: the text given.
    Glyph(&'static str),
    /// A glyph of ZapfDingbats (`/FZ`) in the box: the character code given.
    Dingbat(char),
    /// Two crossed strokes of the box's size moved this share of a side to the right: part of
    /// their ink lies outside the box.
    Shifted(f32),
    /// One stroke of a check mark (down and up again), drawn in the page content.
    Check,
    /// The box filled black instead of white: a choice marked by filling its box.
    Filled,
    /// A black square filled inside the box, a quarter of a side in from each edge.
    Inner,
}

/// A page of the order forms this models, `scale` times as large: a heading line, a
/// paragraph of body text, then `content` (drawn in the frame of the unscaled page).
struct Sheet {
    content: String,
    scale: f32,
    /// Annotation dictionaries of the page; every widget among them is a field of the form.
    annots: Vec<String>,
}

impl Sheet {
    fn new(content: String) -> Sheet {
        Sheet {
            content,
            scale: 1.0,
            annots: Vec::new(),
        }
    }
}

/// A text object of Helvetica at the body size.
fn text(x: f32, y: f32, words: &str) -> String {
    show("F1", SIZE, x, y, words)
}

/// A check box with its lower left corner at `(x, y)`, as the forms draw it: a square filled
/// white and stroked, and a square a quarter point inside it filled in a light gray; then
/// its tick.
fn check_box(x: f32, y: f32, tick: Tick) -> String {
    check_box_of(x, y, SIDE, tick)
}

/// [`check_box`] with a side of `side` points.
fn check_box_of(x: f32, y: f32, side: f32, tick: Tick) -> String {
    let (i, s) = (x + 0.25, side - 0.5);
    let fill = if tick == Tick::Filled { "0 g" } else { "1 g" };
    let inside = if tick == Tick::Filled {
        "0 g"
    } else {
        "0.95 g"
    };
    let mut out = format!(
        "q 0 G {fill} 0.25 w {x} {y} {side} {side} re B {inside} {i} {} {s} {s} re f Q\n",
        y + 0.25
    );
    let cross = |x: f32, y: f32| {
        let (a, b) = (0.2 * side, 0.8 * side);
        format!(
            "q 0 G 0.8 w {} {} m {} {} l {} {} m {} {} l S Q\n",
            x + a,
            y + a,
            x + b,
            y + b,
            x + a,
            y + b,
            x + b,
            y + a
        )
    };
    match tick {
        Tick::Empty | Tick::Filled => {}
        Tick::Form => out += &format!("q 1 0 0 1 {} {} cm /Xm Do Q\n", x + 0.2, y - 0.1),
        Tick::Strokes => out += &cross(x, y),
        Tick::Glyph(g) => out += &show("F1", SIZE, x + 1.0, y + 1.2, g),
        Tick::Dingbat(c) => out += &show("FZ", SIZE * 0.8, x + 0.6, y + 1.2, &c.to_string()),
        Tick::Shifted(share) => out += &cross(x + share * side, y),
        Tick::Check => {
            out += &format!(
                "q 0 G 1 w {} {} m {} {} l {} {} l S Q\n",
                x + 0.2 * side,
                y + 0.5 * side,
                x + 0.4 * side,
                y + 0.2 * side,
                x + 0.85 * side,
                y + 0.9 * side
            )
        }
        Tick::Inner => {
            let q = 0.25 * side;
            out += &format!(
                "q 0 g {} {} {} {} re f Q\n",
                x + q,
                y + q,
                side - 2.0 * q,
                side - 2.0 * q
            )
        }
    }
    out
}

/// A box at `(x, y)` with `label` right of it on its baseline, 4 points apart.
fn option(x: f32, y: f32, tick: Tick, label: &str) -> String {
    check_box(x, y - 0.5, tick) + &text(x + SIDE + 4.0, y, label)
}

/// The file of `sheets`, each on its own page, with Helvetica as `/F1`, ZapfDingbats as `/FZ`
/// and the cross form XObject `/Xm` (a clip and two crossed strokes, no text).
fn sheets(sheets: &[Sheet]) -> Vec<u8> {
    let mut b = common::Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let f1 =
        b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    let fz = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>");
    let xm = b.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 8 8.4] /Resources << >>",
        b"q 1 1 6 6.4 re W n 0.8 w 1.8 1.8 m 6.2 6.6 l 1.8 6.6 m 6.2 1.8 l s Q",
    );
    let mut kids = Vec::new();
    let mut fields = Vec::new();
    for sheet in sheets {
        let s = sheet.scale;
        let mut content = format!("q {s} 0 0 {s} 0 0 cm\n");
        content += &show("F1", 14.0, 60.0, 780.0, "Order of Wexmarn");
        for (k, line) in [
            "Cross the plan you want and send the sheet to the vorn office at the top.",
            "The prices hold for twelve months from the day the sheet comes back.",
            "Each choice binds both sides until the end of the term of the plan.",
        ]
        .iter()
        .enumerate()
        {
            content += &text(60.0, 750.0 - 12.0 * k as f32, line);
        }
        content += &sheet.content;
        content += "Q\n";
        let stream = b.stream("", content.as_bytes());
        let annots: Vec<String> = sheet
            .annots
            .iter()
            .map(|a| format!("{} 0 R", b.add(a.as_bytes())))
            .collect();
        fields.extend(annots.iter().cloned());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {} {}] \
             /Resources << /Font << /F1 {f1} 0 R /FZ {fz} 0 R >> /XObject << /Xm {xm} 0 R >> >> \
             /Contents {stream} 0 R /Annots [{}] >>",
            595.0 * s,
            842.0 * s,
            annots.join(" ")
        ));
        kids.push(format!("{kid} 0 R"));
    }
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        ),
    );
    let form = if fields.is_empty() {
        String::new()
    } else {
        format!("/AcroForm << /Fields [{}] >>", fields.join(" "))
    };
    b.set(
        catalog,
        format!("<< /Type /Catalog /Pages {tree} 0 R {form} >>"),
    );
    b.finish(catalog)
}

/// A row of four options at the baseline 650, from x 60 a hundred points apart, ticked as
/// `ticks` says.
fn row(ticks: [Tick; 4]) -> String {
    let labels = ["Quill 150", "Quill 300", "Quill 600", "Quill 1000"];
    let mut out = text(60.0, 670.0, "Plan");
    for (k, (tick, label)) in ticks.into_iter().zip(labels).enumerate() {
        out += &option(60.0 + 100.0 * k as f32, 650.0, tick, label);
    }
    out
}

/// A grid of options: column heads over three columns of boxes, a row head left of each of
/// two rows, the box of `crossed` (row, column) crossed by the form XObject.
fn grid(crossed: (usize, usize)) -> String {
    let cols = ["Brisk", "Steady", "Ample"];
    let rows = ["Tarn A", "Tarn B"];
    let mut out = String::new();
    for (c, head) in cols.iter().enumerate() {
        out += &text(200.0 + 80.0 * c as f32, 680.0, head);
    }
    for (r, head) in rows.iter().enumerate() {
        let y = 660.0 - 20.0 * r as f32;
        out += &text(60.0, y, head);
        for c in 0..cols.len() {
            let tick = if (r, c) == crossed {
                Tick::Form
            } else {
                Tick::Empty
            };
            out += &check_box(210.0 + 80.0 * c as f32, y - 0.5, tick);
        }
    }
    out
}

/// How many runs of the JSON of `out` carry each state: checked, unchecked, unsure.
fn states(out: &ReadOutcome) -> [usize; 3] {
    let json = serde_json::to_string(&out.document).expect("json");
    ["checked", "unchecked", "unsure"].map(|m| json.matches(&format!("\"mark\":\"{m}\"")).count())
}

/// The `uncertain` notes of a read.
fn uncertain(out: &ReadOutcome) -> Vec<&str> {
    out.document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Uncertain && l.severity == Severity::Info)
        .map(|l| l.what.as_str())
        .collect()
}

/// The note of a page whose boxes all stand empty.
const NO_MARK: &str = "page 1 draws 4 check boxes and no mark in any: a choice marked in \
     another way (a filled box, a stamp, a form field) is not read";

/// Asserts that the row of four options reads with `want` (the box of each option as the
/// Markdown writes it), in order, and that the JSON carries the states.
fn assert_row(out: &ReadOutcome, want: [&str; 4]) {
    let md = common::markdown(out);
    let labels = ["Quill 150", "Quill 300", "Quill 600", "Quill 1000"];
    let said: Vec<String> = want
        .iter()
        .zip(labels)
        .map(|(b, l)| format!("{b} {l}"))
        .collect();
    let said: Vec<&str> = said.iter().map(String::as_str).collect();
    in_order(&md, &said).unwrap_or_else(|e| panic!("{e}: {md}"));
    let count = |b: &str| want.iter().filter(|w| **w == b).count();
    assert_eq!(
        states(out),
        [count("[x]"), count("[ ]"), count("[?]")],
        "{md}"
    );
}

/// The shape of the order forms: four boxes in a row, each a white square stroked and a gray
/// square a quarter point inside it, the label right of it on its baseline; only the last is
/// crossed, by a form XObject of two strokes at its corner.
#[test]
fn a_crossed_box_drawn_as_an_xobject_reads_checked() {
    let e = Tick::Empty;
    let out = read(&sheets(&[Sheet::new(row([e, e, e, Tick::Form]))]));
    assert_row(&out, ["[ ]", "[ ]", "[ ]", "[x]"]);
    assert!(
        uncertain(&out).iter().all(|n| !n.contains("check box")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn strokes_in_the_page_content_read_checked() {
    let e = Tick::Empty;
    let out = read(&sheets(&[Sheet::new(row([e, Tick::Strokes, e, e]))]));
    assert_row(&out, ["[ ]", "[x]", "[ ]", "[ ]"]);
}

/// A cross or a check mark set as a glyph in the box ticks it, and is no text of its own:
/// `X` and `x` of Helvetica, and the check and ballot marks of ZapfDingbats (codes `3`, `4`,
/// `7` and `8`, U+2713, U+2714, U+2717 and U+2718).
#[test]
fn a_tick_glyph_reads_checked() {
    let e = Tick::Empty;
    for tick in [
        Tick::Glyph("X"),
        Tick::Glyph("x"),
        Tick::Dingbat('3'),
        Tick::Dingbat('4'),
        Tick::Dingbat('7'),
        Tick::Dingbat('8'),
    ] {
        let out = read(&sheets(&[Sheet::new(row([e, e, tick, e]))]));
        assert_row(&out, ["[ ]", "[ ]", "[x]", "[ ]"]);
        let md = common::markdown(&out);
        for glyph in [
            "X Quill", "x Quill", "\u{2713}", "\u{2714}", "\u{2717}", "\u{2718}",
        ] {
            assert!(!md.contains(glyph), "{glyph:?} in {md}");
        }
        assert!(
            out.document
                .losses
                .iter()
                .all(|l| !l.what.contains("Unicode")),
            "{:?}",
            out.document.losses
        );
    }
}

/// Empty boxes read unchecked, and a page whose boxes all stand empty says so: a choice
/// marked in a way not read would otherwise leave a silent list of options.
#[test]
fn an_empty_box_reads_unchecked() {
    let e = Tick::Empty;
    let out = read(&sheets(&[Sheet::new(row([e; 4]))]));
    assert_row(&out, ["[ ]"; 4]);
    assert!(
        uncertain(&out).contains(&NO_MARK),
        "{:?}",
        out.document.losses
    );
}

/// In a grid of options the boxes stand in the cells of a table under their column heads,
/// right of their row heads.
#[test]
fn a_grid_of_options_names_row_and_column() {
    let out = read(&sheets(&[Sheet::new(grid((1, 2)))]));
    let md = common::markdown(&out);
    for line in [
        "|  | Brisk | Steady | Ample |",
        "| Tarn A | [ ] | [ ] | [ ] |",
        "| Tarn B | [ ] | [ ] | [x] |",
    ] {
        assert!(md.contains(line), "{line}: {md}");
    }
    assert_eq!(states(&out), [1, 5, 0], "{md}");
    assert!(
        uncertain(&out).iter().all(|n| !n.contains("check box")),
        "{:?}",
        out.document.losses
    );
}

/// A cross half outside its box may tick it or be drawn beside it: unsure.
#[test]
fn ink_half_outside_the_box_reads_unsure() {
    let e = Tick::Empty;
    let out = read(&sheets(&[Sheet::new(row([e, Tick::Shifted(0.5), e, e]))]));
    assert_row(&out, ["[ ]", "[?]", "[ ]", "[ ]"]);
}

/// A rule under the boxes and their labels (a line to write on) is no mark of a box.
#[test]
fn an_underline_under_a_box_is_no_mark() {
    let e = Tick::Empty;
    let mut content = row([e; 4]);
    content += &hrule(58.0, 460.0, 648.0);
    content += &hrule(58.0, 460.0, 649.5);
    let out = read(&sheets(&[Sheet::new(content)]));
    assert_row(&out, ["[ ]"; 4]);
    assert!(
        uncertain(&out).contains(&NO_MARK),
        "{:?}",
        out.document.losses
    );
}

/// The box is measured by the page's text: the page at half and at twice its size reads the
/// same.
#[test]
fn a_box_of_body_text_size_is_a_box_at_half_and_double_scale() {
    let e = Tick::Empty;
    for scale in [0.5, 1.0, 2.0] {
        let sheet = Sheet {
            content: row([e, Tick::Strokes, e, Tick::Form]),
            scale,
            annots: Vec::new(),
        };
        let out = read(&sheets(&[sheet]));
        assert_row(&out, ["[ ]", "[x]", "[ ]", "[x]"]);
    }
}

/// A box with no text beside it is written with its state where it stands, and a note says
/// it has no label.
#[test]
fn a_box_without_a_label_says_so() {
    let out = read(&sheets(&[Sheet::new(check_box(300.0, 600.0, Tick::Form))]));
    assert_eq!(states(&out), [1, 0, 0]);
    assert!(common::markdown(&out).contains("[x]"));
    assert_eq!(
        uncertain(&out),
        ["a check box on page 1 has no label beside it: its state is written where it stands"]
    );
}

/// A comb field (a box a character, the boxes touching) holding one `X` is a value, not a
/// ticked box; a filled dark square before a line is a bullet, not an empty box.
#[test]
fn comb_cells_and_filled_squares_are_no_check_boxes() {
    let mut content = text(60.0, 650.0, "Code");
    for (k, c) in ["", "X", ""].iter().enumerate() {
        let x = 100.0 + SIDE * k as f32;
        content += &format!("q 0 G 0.5 w {x} 649.5 {SIDE} {SIDE} re S Q\n");
        if !c.is_empty() {
            content += &show("F1", SIZE, x + 1.5, 650.7, c);
        }
    }
    content += &format!("q 0 g 60 619.5 {} {} re f Q\n", SIDE, SIDE);
    content += &text(60.0 + SIDE + 4.0, 620.0, "Wexa vorn");
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 0, 0], "{md}");
    assert!(!md.contains("[x]") && !md.contains("[ ]"), "{md}");
    assert!(md.contains("Wexa vorn"), "{md}");
}

/// A drawn box under a check box field of the form is the field's: the form lists its value,
/// and the drawing under the widget, which shows no tick while the field may be on, says
/// nothing of it. The other boxes of the row read as ever.
#[test]
fn a_box_under_a_form_field_is_the_fields() {
    let e = Tick::Empty;
    let mut sheet = Sheet::new(row([e, e, e, Tick::Form]));
    sheet.annots.push(
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (wexa) /V /Yes /AS /Yes \
         /Rect [160 649.5 168 657.5] >>"
            .into(),
    );
    let out = read(&sheets(&[sheet]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    assert!(
        !md.contains("[ ] Quill 300") && md.contains("Quill 300"),
        "{md}"
    );
}

/// Other tick shapes than the crossed strokes of the measured forms: one stroke of a check
/// mark, a box filled in black among empty ones, and a black square filled inside a box.
#[test]
fn a_check_stroke_or_a_filled_box_reads_checked() {
    let e = Tick::Empty;
    for (tick, at) in [(Tick::Check, 1), (Tick::Filled, 2), (Tick::Inner, 0)] {
        let mut ticks = [e; 4];
        ticks[at] = tick;
        let out = read(&sheets(&[Sheet::new(row(ticks))]));
        let mut want = ["[ ]"; 4];
        want[at] = "[x]";
        assert_row(&out, want);
    }
}

/// A filled square with no empty box of its size on the page is a bullet, not a ticked box.
#[test]
fn a_lone_filled_square_is_no_ticked_box() {
    let content =
        check_box(60.0, 649.5, Tick::Filled) + &text(60.0 + SIDE + 4.0, 650.0, "Wexa vorn");
    let out = read(&sheets(&[Sheet::new(content)]));
    assert_eq!(states(&out), [0, 0, 0], "{}", common::markdown(&out));
}

/// Boxes of other sizes than the measured forms' (two thirds of the text size, and one and a
/// third), set otherwise on their line (their middle on the middle of the text, the label 8
/// points away): the box and the page's text tell their size, no number of one form.
#[test]
fn boxes_of_other_sizes_and_places_read_the_same() {
    for side in [6.0f32, 12.0] {
        let labels = ["Quill 150", "Quill 300", "Quill 600", "Quill 1000"];
        let ticks = [Tick::Empty, Tick::Check, Tick::Empty, Tick::Strokes];
        let mut content = text(60.0, 670.0, "Plan");
        for (k, (tick, label)) in ticks.into_iter().zip(labels).enumerate() {
            let x = 60.0 + 100.0 * k as f32;
            // The middle of the box at the middle of the small letters (a third of the size).
            let y = 650.0 + SIZE / 3.0 - side / 2.0;
            content += &check_box_of(x, y, side, tick);
            content += &text(x + side + 8.0, 650.0, label);
        }
        let out = read(&sheets(&[Sheet::new(content)]));
        assert_row(&out, ["[ ]", "[x]", "[ ]", "[x]"]);
    }
}

/// A box with its label left of it reads after the label, a space between them.
#[test]
fn a_label_left_of_its_box_reads_before_it() {
    let content = text(60.0, 650.0, "Wexa vorn") + &check_box(110.0, 649.5, Tick::Strokes);
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert!(md.contains("Wexa vorn [x]"), "{md}");
}

/// An empty square without a label on a page with no other choice is left as drawn: it may be
/// an ornament or a corner mark. Beside a labelled option it is a box of the form, written with
/// its state and the note that it has no label.
#[test]
fn a_lone_empty_square_without_a_label_is_left_as_drawn() {
    let lone = check_box(300.0, 600.0, Tick::Empty);
    let out = read(&sheets(&[Sheet::new(lone.clone())]));
    assert_eq!(states(&out), [0, 0, 0]);
    assert!(uncertain(&out).is_empty(), "{:?}", uncertain(&out));
    let content = lone + &option(60.0, 650.0, Tick::Empty, "Quill 150");
    let out = read(&sheets(&[Sheet::new(content)]));
    assert_eq!(states(&out), [0, 2, 0]);
    assert!(
        uncertain(&out)
            .iter()
            .any(|n| n.starts_with("a check box on page 1 has no label")),
        "{:?}",
        uncertain(&out)
    );
}
