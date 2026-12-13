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
    // A font whose code `3` its CMap maps to the check sign U+2713, as a font of check marks
    // with a ToUnicode table does.
    let cmap = b.stream(
        "",
        b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
          /CMapName /Adobe-Identity-UCS def /CMapType 2 def \
          1 begincodespacerange <00> <FF> endcodespacerange \
          1 beginbfchar <33> <2713> endbfchar \
          endcmap CMapName currentdict /CMap defineresource pop end end",
    );
    let fu = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {cmap} 0 R >>"
    ));
    // The same font with a descriptor whose cap height is the em square (`/FC`), and one
    // whose cap height is past it (`/FD`), which is no cap height to measure by.
    let described = |b: &mut common::Builder, cap: u32| {
        let desc = b.add(format!(
            "<< /Type /FontDescriptor /FontName /Helvetica /Flags 32 \
             /FontBBox [-166 -225 1000 931] /ItalicAngle 0 /Ascent 718 /Descent -207 \
             /CapHeight {cap} /StemV 88 >>"
        ));
        b.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {cmap} 0 R \
             /FontDescriptor {desc} 0 R >>"
        ))
    };
    let fc = described(&mut b, 1000);
    let fd = described(&mut b, 1200);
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
             /Resources << /Font << /F1 {f1} 0 R /FZ {fz} 0 R /FU {fu} 0 R /FC {fc} 0 R /FD {fd} 0 R >> /XObject << /Xm {xm} 0 R >> >> \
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
    // The run of the box says it has no label.
    let json = serde_json::to_string(&out.document).expect("json");
    assert_eq!(json.matches("\"no_label\":true").count(), 1, "{json}");
    assert_eq!(
        uncertain(&out),
        ["a check box on page 1 has no label beside it: its state is written where it stands"]
    );
}

/// A comb field (a box a character, the boxes touching) holding one `X` is a value, not a
/// ticked box; a lone filled dark square before a line is a bullet, not a box.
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
    assert!(
        !md.contains("[x]") && !md.contains("[ ]") && !md.contains("[?]"),
        "{md}"
    );
    assert!(md.contains("Wexa vorn"), "{md}");
}

/// A drawn box under a check box field of the form is the field's: the drawing under the
/// widget, which shows no tick while the field is on, says nothing of it, and the field's
/// state is written with the box's label. The other boxes of the row read as ever.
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
    // The drawn box under the widget is not read by its drawing (empty here); the widget's
    // state (on) is its state, written with its label.
    assert_eq!(states(&out), [2, 2, 0], "{md}");
    assert!(
        !md.contains("[ ] Quill 300") && md.contains("[x] Quill 300"),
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

/// A filled square with no box of its size beside it is a bullet, with text beside it or not:
/// no box.
#[test]
fn a_lone_filled_square_is_a_bullet() {
    let content =
        check_box(60.0, 649.5, Tick::Filled) + &text(60.0 + SIDE + 4.0, 650.0, "Wexa vorn");
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 0, 0], "{md}");
    assert!(md.contains("Wexa vorn") && !md.contains("[?]"), "{md}");
    let out = read(&sheets(&[Sheet::new(check_box(
        300.0,
        600.0,
        Tick::Filled,
    ))]));
    assert_eq!(states(&out), [0, 0, 0], "{}", common::markdown(&out));
}

/// One column of boxes at x 60 from the baseline 690 down, `step` points apart, each with its
/// item right of it; the boxes whose flag in `filled` is set are filled black.
fn column_of(filled: &[bool], items: &[&str], step: f32) -> ReadOutcome {
    let mut content = String::new();
    for (k, (fill, item)) in filled.iter().zip(items).enumerate() {
        let y = 690.0 - step * k as f32;
        let tick = if *fill { Tick::Filled } else { Tick::Empty };
        content += &check_box(60.0, y - 0.5, tick);
        content += &text(72.0, y, item);
    }
    read(&sheets(&[Sheet::new(content)]))
}

/// A column of filled square bullets right over one empty box of their size, at the same
/// pitch, is a list of bullets and one box: more filled than empty is no set of options.
/// In a column of options, each with its label, a filled box under an empty one is ticked.
#[test]
fn filled_squares_tick_only_in_a_labelled_set_of_options() {
    let out = column_of(
        &[true, true, true, false],
        &["Wexa one", "Wexa two", "Wexa three", "Send me the plan"],
        14.0,
    );
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 1, 0], "{md}");
    assert!(md.contains("[ ] Send me the plan"), "{md}");
    assert!(!md.contains("[x]"), "{md}");
    let out = column_of(
        &[false, true, false],
        &["Quill 150", "Quill 300", "Quill 600"],
        14.0,
    );
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    in_order(&md, &["[ ] Quill 150", "[x] Quill 300", "[ ] Quill 600"])
        .unwrap_or_else(|e| panic!("{e}: {md}"));
}

/// Down a column, a filled square with no empty box of its set above it reads unsure: square
/// bullets over a column of option boxes at the same pitch look the same as the first options
/// filled in. Two filled squares over two empty boxes, all labelled, at an even step of 13 or
/// 14 points; and one filled box over two empty ones.
#[test]
fn a_filled_square_over_every_empty_box_of_its_column_reads_unsure() {
    let items = [
        "Read the vorn notes",
        "Sign at the tarn",
        "Plan A",
        "Plan B",
    ];
    for step in [13.0, 14.0] {
        let out = column_of(&[true, true, false, false], &items, step);
        let md = common::markdown(&out);
        assert_eq!(states(&out), [0, 2, 2], "{md}");
        in_order(
            &md,
            &[
                "[?] Read the vorn notes",
                "[?] Sign at the tarn",
                "[ ] Plan A",
                "[ ] Plan B",
            ],
        )
        .unwrap_or_else(|e| panic!("{e}: {md}"));
    }
    let out = column_of(
        &[true, false, false],
        &["Quill 150", "Quill 300", "Quill 600"],
        14.0,
    );
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 2, 1], "{md}");
    in_order(&md, &["[?] Quill 150", "[ ] Quill 300", "[ ] Quill 600"])
        .unwrap_or_else(|e| panic!("{e}: {md}"));
}

/// A tick glyph is as high as its font's capitals: the cap height of the font's descriptor
/// when it gives one within the em square, else 0.72 of the size. A check sign set high in its
/// box lies inside it at the cap height of Helvetica (0.72) and sticks out at the cap height of
/// the em square (`/FC`); a cap height past the em square (`/FD`) is not taken.
#[test]
fn a_tick_glyph_is_measured_by_its_fonts_cap_height() {
    for (font, rise, want) in [
        ("FU", 3.5, "[x]"),
        ("FC", 3.5, "[?]"),
        ("FC", 1.0, "[x]"),
        ("FD", 3.5, "[x]"),
    ] {
        let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
            check_box(x, y, Tick::Empty)
                + &if k == 3 {
                    show(font, SIZE * 0.8, x + 1.0, y + rise, "3")
                } else {
                    String::new()
                }
        }))]));
        assert_row(&out, ["[ ]", "[ ]", "[ ]", want]);
    }
}

/// A pair of boxes, the first filled in black: the filled one is the choice, as one filled box
/// among more empty ones is. Two of four filled in a row of options are two choices.
#[test]
fn a_filled_box_beside_an_empty_one_reads_checked() {
    let content = text(60.0, 670.0, "Paid by the hour?")
        + &option(60.0, 650.0, Tick::Filled, "Yes")
        + &option(110.0, 650.0, Tick::Empty, "No");
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert!(md.contains("[x] Yes [ ] No"), "{md}");
    assert_eq!(states(&out), [1, 1, 0], "{md}");
    let f = Tick::Filled;
    let out = read(&sheets(&[Sheet::new(row([
        f,
        Tick::Empty,
        f,
        Tick::Empty,
    ]))]));
    assert_row(&out, ["[x]", "[ ]", "[x]", "[ ]"]);
}

/// A page that draws more straight strokes than are looked at (32,768) has its check boxes
/// left unread, with a note: a stroke that ticks a box may be among those not kept. Short of
/// the bound they are read.
#[test]
fn a_page_of_too_many_strokes_leaves_its_boxes_unread() {
    let with = |strokes: usize| {
        let mut content = row([Tick::Empty, Tick::Strokes, Tick::Empty, Tick::Empty]);
        content += "q 0 G 0.1 w ";
        for k in 0..strokes {
            let (x, y) = (60.0 + (k % 400) as f32, 100.0 + (k / 400) as f32 * 0.5);
            content += &format!("{x} {y} m {} {} l ", x + 0.4, y + 0.3);
        }
        content += "S Q\n";
        read(&sheets(&[Sheet::new(content)]))
    };
    let out = with(32_768 - 100);
    assert_row(&out, ["[ ]", "[x]", "[ ]", "[ ]"]);
    let out = with(32_768);
    assert_eq!(states(&out), [0, 0, 0]);
    let json = serde_json::to_string(&out.document.losses).expect("json");
    assert!(
        json.contains("check boxes on page 1 are not read: the page draws more than 32768"),
        "{json}"
    );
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
/// an ornament or a corner mark. With no text near it, no note talks of check boxes on a page
/// that shows none; square bullets elsewhere on the page change nothing. With a word right over
/// it, a note says that the square is not read as a check box. Beside a labelled option it is
/// a box of the form, written with its state and the note that it has no label.
#[test]
fn a_lone_empty_square_without_a_label_is_left_as_drawn() {
    let lone = check_box(300.0, 600.0, Tick::Empty);
    let out = read(&sheets(&[Sheet::new(lone.clone())]));
    assert_eq!(states(&out), [0, 0, 0]);
    assert!(uncertain(&out).is_empty(), "{:?}", uncertain(&out));
    let mut bullets = lone.clone();
    for (k, item) in ["Wexa one", "Wexa two", "Wexa three"].iter().enumerate() {
        let y = 690.0 - 14.0 * k as f32;
        bullets += &check_box(60.0, y - 0.5, Tick::Filled);
        bullets += &text(72.0, y, item);
    }
    let out = read(&sheets(&[Sheet::new(bullets)]));
    assert_eq!(states(&out), [0, 0, 0], "{}", common::markdown(&out));
    assert!(uncertain(&out).is_empty(), "{:?}", uncertain(&out));
    let out = read(&sheets(&[Sheet::new(
        lone.clone() + &text(298.0, 611.0, "Vorn"),
    )]));
    assert_eq!(states(&out), [0, 0, 0], "{}", common::markdown(&out));
    assert_eq!(
        uncertain(&out),
        [
            "an empty square on page 1 is not read as a check box: no label beside it and no \
          mark in any box of the page"
        ]
    );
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

/// A line chart whose points are hollow squares, one line through them, the squares drawn
/// after the line at a step of 12 points or before it at a step of 9: no check box, and no note
/// about check boxes, since the line meets the squares and no text stands near them.
#[test]
fn square_markers_of_a_chart_get_no_note_about_check_boxes() {
    for (step, line_first) in [(12.0f32, true), (9.0, false)] {
        let points: Vec<(f32, f32)> = (0..10)
            .map(|k| {
                (
                    100.0 + step * k as f32,
                    450.0 + [0.0, 14.0, 6.0, 22.0, 30.0][k % 5],
                )
            })
            .collect();
        let mut line = String::from("q 0 G 0.5 w ");
        for (k, (x, y)) in points.iter().enumerate() {
            line += &format!("{x} {y} {} ", if k == 0 { "m" } else { "l" });
        }
        line += "S Q\n";
        let mut squares = String::from("q 0 G 1 g 0.5 w ");
        for (x, y) in &points {
            squares += &format!("{} {} 6 6 re B ", x - 3.0, y - 3.0);
        }
        squares += "Q\n";
        let content = if line_first {
            line + &squares
        } else {
            squares + &line
        };
        let out = read(&sheets(&[Sheet::new(content)]));
        assert_eq!(states(&out), [0, 0, 0], "{}", common::markdown(&out));
        assert!(
            !uncertain(&out).iter().any(|n| n.contains("check box")),
            "{:?}",
            uncertain(&out)
        );
    }
}

/// The points of a line chart drawn as hollow squares at `points`, `side` points wide, the line
/// of the series through them when `line` says so, and the name of each point `names` under it
/// in 6 point type.
fn chart(points: &[(f32, f32)], side: f32, line: bool, names: &[&str]) -> String {
    let mut out = String::new();
    if line {
        out += "q 0 G 0.5 w ";
        for (k, (x, y)) in points.iter().enumerate() {
            out += &format!("{x} {y} {} ", if k == 0 { "m" } else { "l" });
        }
        out += "S Q\n";
    }
    out += "q 0 G 1 g 0.5 w ";
    for (x, y) in points {
        out += &format!("{} {} {side} {side} re B ", x - side / 2.0, y - side / 2.0);
    }
    out += "Q\n";
    for ((x, y), name) in points.iter().zip(names) {
        out += &show("F1", 6.0, x - 5.0, y - side / 2.0 - 6.5, name);
    }
    out
}

/// A line chart with the name of each point under it (months), the line of the series through
/// the points: no check box and no note, also where several points stand on one row with
/// their names under them. The line tells the squares are points of a drawing, not boxes.
#[test]
fn chart_points_with_names_under_them_are_no_boxes_and_get_no_note() {
    let points: Vec<(f32, f32)> = [0.0, 0.0, 20.0, 0.0, 30.0, 0.0]
        .iter()
        .enumerate()
        .map(|(k, dy)| (100.0 + 30.0 * k as f32, 450.0 + dy))
        .collect();
    let names = ["Jan", "Feb", "Mar", "Apr", "May", "Jun"];
    let out = read(&sheets(&[Sheet::new(chart(&points, 6.0, true, &names))]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 0, 0], "{md}");
    assert!(
        !uncertain(&out).iter().any(|n| n.contains("check box")),
        "{:?}",
        uncertain(&out)
    );
}

/// Squares with a text near them that is no label, and no line through them, are said in a
/// note: a word right over a lone square, one heading over a pair of squares (no text of each
/// box's own), and a word right of each square of a pair but a line lower, off its line.
#[test]
fn squares_with_text_near_them_and_no_line_get_the_note() {
    let pair = |x: f32| check_box(x, 600.0, Tick::Empty) + &check_box(x + 14.0, 600.0, Tick::Empty);
    let cases = [
        (
            "a word over a lone square",
            check_box(300.0, 600.0, Tick::Empty) + &text(298.0, 611.0, "Vorn"),
            1,
        ),
        (
            "one heading over a pair",
            pair(300.0) + &text(296.0, 611.0, "Wexa vorn"),
            2,
        ),
        (
            "a word off the line of each square",
            check_box(300.0, 600.0, Tick::Empty)
                + &text(312.0, 592.0, "Tarn")
                + &check_box(300.0, 586.0, Tick::Empty)
                + &text(312.0, 578.0, "Vorn"),
            2,
        ),
    ];
    for (what, content, count) in cases {
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        assert_eq!(states(&out), [0, 0, 0], "{what}: {md}");
        let want = if count == 1 {
            "an empty square on page 1 is not read as a check box: no label beside it and no mark \
             in any box of the page"
                .to_string()
        } else {
            format!(
                "{count} empty squares on page 1 are not read as check boxes: no label beside \
                 them and no mark in any box of the page"
            )
        };
        assert_eq!(uncertain(&out), [want.as_str()], "{what}: {md}");
    }
}

/// The names of small boxes in small type over them, two lines each, as a wage statement sets
/// the boxes of one item: three 8 point squares in a row, each named by its own text, no label
/// beside them and no mark in any. Each box is read with its name after it, the lines of the
/// name joined, and the name is written once. Also with the names under the boxes, and at
/// another size and step.
#[test]
fn boxes_named_by_small_text_over_them_read_with_their_names() {
    let names = [
        ["Wexa", "keeper"],
        ["Vorn", "plan"],
        ["Tarn-side", "quill pay"],
    ];
    for (over, side, step) in [
        (true, 8.0f32, 60.0f32),
        (false, 8.0, 60.0),
        (true, 6.0, 45.0),
    ] {
        let mut content = String::new();
        for (k, [a, b]) in names.iter().enumerate() {
            let x = 80.0 + step * k as f32;
            content += &check_box_of(x, 598.0, side, Tick::Empty);
            let (top, low) = if over {
                (598.0 + side + 8.5, 598.0 + side + 2.5)
            } else {
                (598.0 - 6.5, 598.0 - 12.5)
            };
            // Each line set about centred over the box.
            content += &show("F1", 5.5, x + side / 2.0 - 1.4 * a.len() as f32, top, a);
            content += &show("F1", 5.5, x + side / 2.0 - 1.4 * b.len() as f32, low, b);
        }
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        assert_eq!(states(&out), [0, 3, 0], "over {over}, side {side}: {md}");
        in_order(
            &md,
            &[
                "[ ] Wexa keeper",
                "[ ] Vorn plan",
                "[ ] Tarn-side quill pay",
            ],
        )
        .unwrap_or_else(|e| panic!("over {over}, side {side}: {e}: {md}"));
        // The box writes its name: the page's print of it is not written again.
        let body = common::body_text(&out.document.body);
        for w in ["Wexa", "keeper", "Tarn-side", "quill pay"] {
            assert_eq!(body.matches(w).count(), 1, "over {over}, side {side}: {md}");
        }
    }
}

/// Names set from the left edge of each box and wider than the box and the label reach (18
/// points at 9 point text): each name reaches up to the next box of the row, the name of the
/// last box as far as the gap to the box before it. Each box reads with its whole name.
#[test]
fn names_set_from_the_left_edge_of_their_boxes_read_whole() {
    let names = [
        ["Wexmarnish", "tarn"],
        ["Vornsteading", "plan"],
        ["Quillkeeping", "pay"],
    ];
    let mut content = String::new();
    for (k, [a, b]) in names.iter().enumerate() {
        let x = 80.0 + 50.0 * k as f32;
        content += &check_box_of(x, 598.0, 8.0, Tick::Empty);
        content += &show("F1", 5.5, x, 614.5, a);
        content += &show("F1", 5.5, x, 608.5, b);
    }
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 3, 0], "{md}");
    in_order(
        &md,
        &[
            "[ ] Wexmarnish tarn",
            "[ ] Vornsteading plan",
            "[ ] Quillkeeping pay",
        ],
    )
    .unwrap_or_else(|e| panic!("{e}: {md}"));
}

/// The note of a page whose `count` boxes have no label (see [`uncertain`]).
fn no_label(count: usize) -> String {
    format!(
        "{count} check boxes on page 1 have no label beside them: their states are written \
         where they stand"
    )
}

/// Asserts that no box of the Markdown `md` is followed by one of `words`: a word of a heading,
/// of a row of values or of the names of other boxes is no name of a box.
fn no_box_named(md: &str, words: &[&str], what: &str) {
    for b in ["[ ] ", "[x] ", "[?] "] {
        for w in words {
            assert!(!md.contains(&format!("{b}{w}")), "{what}: {b}{w}: {md}");
        }
    }
}

/// Three 8 point boxes in a row at `y`, from x 60 sixty points apart, the middle one crossed,
/// each with the 6 point lines of `names` over it (the lowest line 3 points over the box, the
/// others `pitch` points apart), set from the box's left edge.
fn named_row(y: f32, names: &[&[&str]], pitch: f32) -> String {
    let mut out = String::new();
    for (k, lines) in names.iter().enumerate() {
        let x = 60.0 + 60.0 * k as f32;
        let tick = if k == 1 { Tick::Strokes } else { Tick::Empty };
        out += &check_box_of(x, y, 8.0, tick);
        for (i, line) in lines.iter().rev().enumerate() {
            out += &show("F1", 6.0, x, y + 11.0 + pitch * i as f32, line);
        }
    }
    out
}

/// Names over close boxes whose upper line is one phrase over all of them, its words a plain
/// space apart (about two points at 5.5 point type, under 0.6 of the size): the line may be a
/// heading as well as the upper lines of the names, so no box takes a word of it; the boxes
/// read without names and with the note. Set apart by more than 0.6 of the size, the line
/// splits into one phrase over each box, and each box reads its whole name.
#[test]
fn a_name_line_set_as_one_phrase_over_close_boxes_names_no_box() {
    let names = [["Wexa", "one"], ["Vorn", "two"], ["Tarn", "six"]];
    for (step, whole) in [(16.0f32, false), (26.0, true)] {
        let mut content = String::new();
        for (k, [a, b]) in names.iter().enumerate() {
            let x = 80.0 + step * k as f32;
            let tick = if k == 1 { Tick::Strokes } else { Tick::Empty };
            content += &check_box_of(x, 598.0, 8.0, tick);
            content += &show("F1", 5.5, x + 4.0 - 1.4 * a.len() as f32, 614.5, a);
            content += &show("F1", 5.5, x + 4.0 - 1.4 * b.len() as f32, 608.5, b);
        }
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        assert_eq!(states(&out), [1, 2, 0], "step {step}: {md}");
        if whole {
            in_order(&md, &["[ ] Wexa one", "[x] Vorn two", "[ ] Tarn six"])
                .unwrap_or_else(|e| panic!("step {step}: {e}: {md}"));
        } else {
            no_box_named(&md, &["Wexa", "Vorn", "Tarn", "one", "two", "six"], "close");
            assert!(uncertain(&out).contains(&no_label(3).as_str()), "{md}");
        }
    }
}

/// A heading over a row of boxes that each have their own name in small type: the heading is
/// no part of a name. In 9 point type 11 points over the names, the boxes read their own names.
/// In the type of the names at their line pitch, the heading may be the upper line of the
/// names, but it runs over all boxes with plain word spaces: no box takes a word of it, the
/// boxes read without names and with the note.
#[test]
fn a_heading_over_named_boxes_is_no_part_of_their_names() {
    let heading = "Choose every plan that you want for the coming year here";
    let names: [&[&str]; 3] = [&["Basic"], &["Plus"], &["Max"]];
    let words: Vec<&str> = heading.split(' ').collect();
    let large = named_row(650.0, &names, 0.0) + &text(60.0, 672.0, heading);
    let out = read(&sheets(&[Sheet::new(large)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    in_order(&md, &["[ ] Basic", "[x] Plus", "[ ] Max"]).unwrap_or_else(|e| panic!("{e}: {md}"));
    no_box_named(&md, &words, "large heading");
    let small = named_row(650.0, &names, 0.0) + &show("F1", 6.0, 60.0, 668.0, heading);
    let out = read(&sheets(&[Sheet::new(small)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    no_box_named(&md, &words, "small heading");
    no_box_named(&md, &["Basic", "Plus", "Max"], "small heading");
    assert!(uncertain(&out).contains(&no_label(3).as_str()), "{md}");
}

/// A row of values of a table over a row of names over a row of boxes: the values are no part
/// of the names. 11 points over 6 point names (1.8 sizes) they are another block, and each box
/// reads its own name. At the pitch of a name but set off its edge and its middle, the values
/// leave the names unsure: the boxes read without names and with the note.
#[test]
fn a_row_of_values_over_the_names_is_no_part_of_them() {
    let values = ["12.00", "Paid", "None"];
    let row = |pitch: f32, shift: f32| {
        let mut out = named_row(655.0, &[&["Basic"], &["Plus"], &["Max"]], 0.0);
        for (k, v) in values.iter().enumerate() {
            out += &show("F1", 6.0, 60.0 + 60.0 * k as f32 + shift, 666.0 + pitch, v);
        }
        out
    };
    let out = read(&sheets(&[Sheet::new(row(11.0, 0.0))]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    in_order(&md, &["[ ] Basic", "[x] Plus", "[ ] Max"]).unwrap_or_else(|e| panic!("{e}: {md}"));
    no_box_named(&md, &values, "far values");
    let out = read(&sheets(&[Sheet::new(row(7.0, 4.0))]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    no_box_named(&md, &values, "near values");
    no_box_named(&md, &["Basic", "Plus", "Max"], "near values");
    assert!(uncertain(&out).contains(&no_label(3).as_str()), "{md}");
}

/// Two rows of boxes, the second 20 points under the first and shifted 10 points right, its
/// last box crossed. The names under the first row stand within the reach over the second row
/// too, and the names over the second row (the mirror, each set from the gap between the two
/// boxes so that it runs under a box of the first row) within the reach under the first: each
/// may name a box of either row, so they name none. No box takes the name of a box of the
/// other row; both rows read without names and with the note.
#[test]
fn a_name_between_two_rows_of_boxes_names_no_box() {
    let names = ["Alpha", "Beta", "Gamma"];
    for under_first in [true, false] {
        let mut content = String::new();
        for (k, name) in names.iter().enumerate() {
            let x = 60.0 + 60.0 * k as f32;
            content += &check_box_of(x, 670.0, 8.0, Tick::Empty);
            let tick = if k == 2 { Tick::Strokes } else { Tick::Empty };
            content += &check_box_of(x + 10.0, 650.0, 8.0, tick);
            content += &if under_first {
                show("F1", 6.0, x, 663.0, name)
            } else {
                show("F1", 6.0, x + 6.0, 661.0, name)
            };
        }
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        let what = if under_first {
            "under row 1"
        } else {
            "over row 2"
        };
        assert_eq!(states(&out), [1, 5, 0], "{what}: {md}");
        no_box_named(&md, &names, what);
        assert!(
            uncertain(&out).contains(&no_label(6).as_str()),
            "{what}: {md}"
        );
    }
}

/// A short title in the type of the names, at their line pitch and set from the left edge of
/// the first box, over that box only: it has the shape of an upper line of the first name, but
/// the other names have one line. The names of the row are unsure: the boxes read without
/// names and with the note. The same title over the first head of a grid of options (a row head
/// left of the boxes on their line) leaves each box its head line alone.
#[test]
fn a_title_over_the_first_name_only_is_no_part_of_it() {
    let names: [&[&str]; 3] = [&["Basic"], &["Plus"], &["Max"]];
    let title = show("F1", 6.0, 60.0, 668.0, "Wexmarn");
    let out = read(&sheets(&[Sheet::new(
        named_row(650.0, &names, 0.0) + &title,
    )]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    no_box_named(&md, &["Wexmarn", "Basic", "Plus", "Max"], "row");
    assert!(uncertain(&out).contains(&no_label(3).as_str()), "{md}");
    let grid = named_row(650.0, &names, 0.0) + &title + &text(20.0, 650.5, "Tarn");
    let out = read(&sheets(&[Sheet::new(grid)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [1, 2, 0], "{md}");
    in_order(&md, &["[ ] Basic", "[x] Plus", "[ ] Max"]).unwrap_or_else(|e| panic!("{e}: {md}"));
    no_box_named(&md, &["Wexmarn"], "grid");
}

/// The lines of a name join as one block, both ways: the second line 1.45 sizes over the first
/// joins, 1.55 not (NAME_PITCH 1.5; the box then reads the lower line alone, the upper one is
/// another block); a second line 0.45 sizes off the edge and the middle of the first joins,
/// 0.55 leaves the name unsure (NAME_ALIGN 0.5: no names, the note); a third line 0.15 sizes
/// off the pitch of the first two joins, 0.25 not (PITCH_SLACK 0.2).
#[test]
fn the_lines_of_a_name_join_by_their_pitch_and_edge() {
    let read_row = |content: String| {
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        assert_eq!(states(&out), [1, 2, 0], "{md}");
        (
            md,
            uncertain(&out)
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
        )
    };
    let names: [&[&str]; 3] = [&["Wexa", "Norv"], &["Tarn", "Norv"], &["Quill", "Norv"]];
    for (pitch, joined) in [(1.45f32, true), (1.55, false)] {
        let (md, notes) = read_row(named_row(650.0, &names, pitch * 6.0));
        let want = if joined {
            ["[ ] Wexa Norv", "[x] Tarn Norv", "[ ] Quill Norv"]
        } else {
            ["[ ] Norv", "[x] Norv", "[ ] Norv"]
        };
        in_order(&md, &want).unwrap_or_else(|e| panic!("pitch {pitch}: {e}: {md}"));
        assert!(
            !notes.iter().any(|n| n.contains("no label")),
            "pitch {pitch}: {notes:?}"
        );
    }
    // The upper line `Vorn` as wide as the lower `Norv`, moved right: its edge and its middle
    // move by the same.
    for (shift, joined) in [(0.45f32, true), (0.55, false)] {
        let mut content = String::new();
        for k in 0..3 {
            let x = 60.0 + 60.0 * k as f32;
            let tick = if k == 1 { Tick::Strokes } else { Tick::Empty };
            content += &check_box_of(x, 650.0, 8.0, tick);
            content += &show("F1", 6.0, x, 661.0, "Norv");
            content += &show("F1", 6.0, x + shift * 6.0, 668.0, "Vorn");
        }
        let (md, notes) = read_row(content);
        if joined {
            in_order(&md, &["[ ] Vorn Norv", "[x] Vorn Norv", "[ ] Vorn Norv"])
                .unwrap_or_else(|e| panic!("shift {shift}: {e}: {md}"));
            assert!(
                !notes.iter().any(|n| n.contains("no label")),
                "shift {shift}: {notes:?}"
            );
        } else {
            no_box_named(&md, &["Vorn", "Norv"], "shifted");
            assert!(notes.contains(&no_label(3)), "shift {shift}: {md}");
        }
    }
    for (off, joined) in [(0.15f32, true), (0.25, false)] {
        let mut content = String::new();
        for k in 0..3 {
            let x = 60.0 + 60.0 * k as f32;
            let tick = if k == 1 { Tick::Strokes } else { Tick::Empty };
            content += &check_box_of(x, 650.0, 8.0, tick);
            content += &show("F1", 6.0, x, 661.0, "Norv");
            content += &show("F1", 6.0, x, 667.6, "Vorn");
            content += &show("F1", 6.0, x, 674.2 + off * 6.0, "Tarn");
        }
        let (md, notes) = read_row(content);
        let want = if joined {
            [
                "[ ] Tarn Vorn Norv",
                "[x] Tarn Vorn Norv",
                "[ ] Tarn Vorn Norv",
            ]
        } else {
            ["[ ] Vorn Norv", "[x] Vorn Norv", "[ ] Vorn Norv"]
        };
        in_order(&md, &want).unwrap_or_else(|e| panic!("off {off}: {e}: {md}"));
        assert!(
            !notes.iter().any(|n| n.contains("no label")),
            "off {off}: {notes:?}"
        );
    }
}

/// Four options at the baseline 650 as `row` sets them, each box drawn by `draw` (given the
/// box's lower left corner and its index), the labels 4 points right of the boxes.
fn row_drawn(draw: impl Fn(f32, f32, usize) -> String) -> String {
    let labels = ["Quill 150", "Quill 300", "Quill 600", "Quill 1000"];
    let mut out = text(60.0, 670.0, "Plan");
    for (k, label) in labels.iter().enumerate() {
        let x = 60.0 + 100.0 * k as f32;
        out += &draw(x, 649.5, k);
        out += &text(x + SIDE + 4.0, 650.0, label);
    }
    out
}

/// Two strokes crossed in the box at `(x, y)`, in the page content.
fn cross(x: f32, y: f32) -> String {
    format!(
        "q 0 G 0.8 w {} {} m {} {} l {} {} m {} {} l S Q\n",
        x + 1.6,
        y + 1.6,
        x + 6.4,
        y + 6.4,
        x + 1.6,
        y + 6.4,
        x + 6.4,
        y + 1.6
    )
}

/// A box drawn as a black square with a white square half a point inside it (a frame drawn by
/// fills) is an empty box: the black under the white is the frame, no mark. A cross on one of
/// them still ticks it.
#[test]
fn a_frame_drawn_by_fills_is_no_mark() {
    let frame = |x: f32, y: f32| {
        format!(
            "q 0 g {x} {y} 8 8 re f 1 g {} {} 7 7 re f Q\n",
            x + 0.5,
            y + 0.5
        )
    };
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, _| frame(x, y)))]));
    assert_row(&out, ["[ ]", "[ ]", "[ ]", "[ ]"]);
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
        frame(x, y) + &if k == 2 { cross(x, y) } else { String::new() }
    }))]));
    assert_row(&out, ["[ ]", "[ ]", "[x]", "[ ]"]);
}

/// A box drawn with a bevel (a gray L along the top and left inner edges) is an empty box: the
/// bevel hugs the frame, it is part of how the box is drawn.
#[test]
fn a_bevel_along_the_frame_is_no_mark() {
    let bevel = |x: f32, y: f32| {
        format!(
            "q 0 G 1 g 0.25 w {x} {y} 8 8 re B 0.5 g {} {} m {} {} l {} {} l {} {} l {} {} l \
             {} {} l h f Q\n",
            x + 0.5,
            y + 0.5,
            x + 0.5,
            y + 7.5,
            x + 7.5,
            y + 7.5,
            x + 7.5,
            y + 6.5,
            x + 1.5,
            y + 6.5,
            x + 1.5,
            y + 0.5
        )
    };
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, _| bevel(x, y)))]));
    assert_row(&out, ["[ ]", "[ ]", "[ ]", "[ ]"]);
}

/// A circle drawn in a square (an icon in a frame) is no proof of a tick. Alone, with its text
/// beside it, the square is no check box at all: it stays as drawn and its text is plain text.
/// Among empty boxes of its size it is a box whose ink says nothing: it reads unsure, never
/// checked.
#[test]
fn an_icon_in_a_square_is_no_box_alone_and_unsure_among_boxes() {
    let ring = |x: f32, y: f32| {
        let (cx, cy, r) = (x + 4.0, y + 4.0, 2.5f32);
        let k = 0.552 * r;
        format!(
            "q 0 G 0.5 w {x} {y} 8 8 re S {} {cy} m {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c \
             {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c S Q\n",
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
            cx + r
        )
    };
    let content = ring(60.0, 649.5) + &text(60.0 + SIDE + 4.0, 650.0, "Call the vorn office");
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 0, 0], "{md}");
    assert!(md.contains("Call the vorn office"), "{md}");
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
        if k == 2 {
            ring(x, y)
        } else {
            check_box(x, y, Tick::Empty)
        }
    }))]));
    assert_row(&out, ["[ ]", "[ ]", "[?]", "[ ]"]);
}

/// An arrow of straight strokes in a square (the sign of a link to a web page: a slanted line
/// and a head of two short lines at its end) is no tick shape. Alone, with its text, the
/// square is no check box. The same for a larger arrow over most of the square and for a plus
/// sign in a square (the button that opens a part of a list); among empty boxes such a square
/// reads unsure.
#[test]
fn an_arrow_or_a_plus_in_a_square_is_no_tick() {
    // The arrow of the side `s` from the corner at `(x, y)` shifted by `d`, its head `h` long.
    let arrow = |x: f32, y: f32, d: f32, s: f32, h: f32| {
        format!(
            "q 0 G 0.5 w {x} {y} 8 8 re S Q\nq 0 G 0.7 w {} {} m {} {} l S {} {} m {} {} l {} {} \
             l S Q\n",
            x + d,
            y + d,
            x + d + s,
            y + d + s,
            x + d + s - h,
            y + d + s,
            x + d + s,
            y + d + s,
            x + d + s,
            y + d + s - h
        )
    };
    let plus = |x: f32, y: f32| {
        format!(
            "q 0 G 0.5 w {x} {y} 8 8 re S Q\nq 0 G 0.7 w {} {} m {} {} l {} {} m {} {} l S Q\n",
            x + 4.0,
            y + 1.5,
            x + 4.0,
            y + 6.5,
            x + 1.5,
            y + 4.0,
            x + 6.5,
            y + 4.0
        )
    };
    type Draw = Box<dyn Fn(f32, f32) -> String>;
    let icons: [(&str, Draw); 3] = [
        (
            "the measured arrow",
            Box::new(move |x, y| arrow(x, y, 2.0, 4.0, 2.5)),
        ),
        (
            "a larger arrow",
            Box::new(move |x, y| arrow(x, y, 1.0, 6.0, 3.0)),
        ),
        ("a plus", Box::new(plus)),
    ];
    for (what, icon) in &icons {
        let content = icon(60.0, 649.5) + &text(72.0, 650.0, "Open the vorn web page");
        let out = read(&sheets(&[Sheet::new(content)]));
        let md = common::markdown(&out);
        assert_eq!(states(&out), [0, 0, 0], "{what}: {md}");
        assert!(md.contains("Open the vorn web page"), "{what}: {md}");
        let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
            if k == 1 {
                icon(x, y)
            } else {
                check_box(x, y, Tick::Empty)
            }
        }))]));
        assert_row(&out, ["[ ]", "[?]", "[ ]", "[ ]"]);
    }
}

/// A box shaded by hatching (three or more parallel strokes, here as the measured forms draw
/// it, steep the other way, and level) is a shaded box, no mark: it reads empty. A cross over
/// the hatching still ticks it.
#[test]
fn hatched_boxes_are_shaded_not_ticked() {
    let frame = |x: f32, y: f32| format!("q 0 G 1 g 0.25 w {x} {y} 8 8 re B Q\n");
    let lines = |x: f32, y: f32, l: &[[f32; 4]]| {
        let mut out = String::from("q 0 G 0.3 w ");
        for [a, b, c, d] in l {
            out += &format!("{} {} m {} {} l ", x + a, y + b, x + c, y + d);
        }
        out + "S Q\n"
    };
    let hatches: [&[[f32; 4]]; 3] = [
        &[
            [0.0, 4.0, 4.0, 8.0],
            [0.0, 0.0, 8.0, 8.0],
            [4.0, 0.0, 8.0, 4.0],
        ],
        &[
            [1.5, 7.25, 3.5, 1.25],
            [3.0, 7.25, 5.0, 1.25],
            [4.5, 7.25, 6.5, 1.25],
        ],
        &[
            [1.0, 2.5, 7.0, 2.5],
            [1.0, 4.0, 7.0, 4.0],
            [1.0, 5.5, 7.0, 5.5],
        ],
    ];
    for hatch in hatches {
        let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, _| {
            frame(x, y) + &lines(x, y, hatch)
        }))]));
        assert_row(&out, ["[ ]", "[ ]", "[ ]", "[ ]"]);
        let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
            frame(x, y) + &lines(x, y, hatch) + &if k == 3 { cross(x, y) } else { String::new() }
        }))]));
        assert_row(&out, ["[ ]", "[ ]", "[ ]", "[x]"]);
    }
}

/// Square bullets down a list are no ticked boxes, also when an empty check box of their size
/// stands further down the page.
#[test]
fn square_bullets_beside_an_empty_box_are_no_ticked_boxes() {
    let mut content = String::new();
    for (k, item) in ["Wexa one", "Wexa two", "Wexa three"].iter().enumerate() {
        let y = 690.0 - 14.0 * k as f32;
        content += &format!("q 0 g 60 {} 8 8 re f Q\n", y - 0.5);
        content += &text(72.0, y, item);
    }
    content += &(check_box(60.0, 599.5, Tick::Empty) + &text(72.0, 600.0, "Send me the plan"));
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert_eq!(states(&out), [0, 1, 0], "{md}");
    assert!(md.contains("[ ] Send me the plan"), "{md}");
}

/// A box's own fill is its ground, whatever its tone: shaded in a middle gray, near white or
/// at 75 percent it reads empty. Filled at 85 percent black and darker it is a box filled in
/// black, ticked among white ones: the limit of ink (0.8 dark) both ways. A smaller middle gray square
/// inside a white box is ink separate from its ground, but no tick shape: unsure.
#[test]
fn a_shaded_box_reads_by_its_darkness() {
    let shaded = |levels: [f32; 4]| {
        row_drawn(move |x, y, k| format!("q 0 G {} g 0.25 w {x} {y} 8 8 re B Q\n", levels[k]))
    };
    let out = read(&sheets(&[Sheet::new(shaded([0.45, 0.45, 0.45, 1.0]))]));
    assert_row(&out, ["[ ]", "[ ]", "[ ]", "[ ]"]);
    for (level, want) in [
        (0.85, "[ ]"),
        (0.7, "[ ]"),
        (0.3, "[ ]"),
        (0.25, "[ ]"),
        (0.15, "[x]"),
        (0.1, "[x]"),
    ] {
        let out = read(&sheets(&[Sheet::new(shaded([level, 1.0, 1.0, 1.0]))]));
        assert_row(&out, [want, "[ ]", "[ ]", "[ ]"]);
    }
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
        check_box(x, y, Tick::Empty)
            + &if k == 0 {
                format!("q 0.5 g {} {} 4 4 re f Q\n", x + 2.0, y + 2.0)
            } else {
                String::new()
            }
    }))]));
    assert_row(&out, ["[?]", "[ ]", "[ ]", "[ ]"]);
}

/// A box drawn as four lines (no rectangle) is read as one drawn as a rectangle.
#[test]
fn a_box_of_four_lines_reads_its_mark() {
    let lines = |x: f32, y: f32| {
        format!(
            "q 0 G 0.5 w {x} {y} m {} {y} l S {} {y} m {} {} l S {} {} m {x} {} l S \
             {x} {} m {x} {y} l S Q\n",
            x + 8.0,
            x + 8.0,
            x + 8.0,
            y + 8.0,
            x + 8.0,
            y + 8.0,
            y + 8.0,
            y + 8.0
        )
    };
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
        lines(x, y) + &if k == 1 { cross(x, y) } else { String::new() }
    }))]));
    assert_row(&out, ["[ ]", "[x]", "[ ]", "[ ]"]);
}

/// A check sign from a font that maps it to U+2713 ticks its box.
#[test]
fn a_mapped_check_sign_reads_checked() {
    let out = read(&sheets(&[Sheet::new(row_drawn(|x, y, k| {
        check_box(x, y, Tick::Empty)
            + &if k == 3 {
                show("FU", SIZE * 0.8, x + 1.0, y + 1.7, "3")
            } else {
                String::new()
            }
    }))]));
    assert_row(&out, ["[ ]", "[ ]", "[ ]", "[x]"]);
}

/// One stroke across two boxes side by side is the mark of neither for sure: both read unsure.
#[test]
fn a_stroke_across_two_boxes_reads_unsure() {
    let mut content = check_box(60.0, 649.5, Tick::Empty) + &check_box(71.0, 649.5, Tick::Empty);
    content += "q 0 G 0.8 w 63 651 m 75 656 l S Q\n";
    content += &text(83.0, 650.0, "Wexa vorn");
    let out = read(&sheets(&[Sheet::new(content)]));
    assert_eq!(states(&out), [0, 0, 2], "{}", common::markdown(&out));
}

/// Statements with a pair of boxes each at the end of their line, at a common pitch.
const STATEMENTS: [&str; 4] = [
    "Is the wexa paid by the hour for the work in the vorn shop?",
    "Does the wexa have a second quill with another tarn firm?",
    "Is the wexa a member of a brisk guild or a steady union?",
    "Has the wexa been away for more than six weeks this year?",
];

/// The pairs: which box of each pair is crossed, the first or the second.
const PAIRS: [usize; 4] = [0, 1, 1, 0];

/// The page of [`STATEMENTS`], with the column heads `heads` over the boxes when given.
fn pairs(heads: Option<[&str; 2]>) -> String {
    let mut out = String::new();
    if let Some([a, b]) = heads {
        out += &text(339.0, 663.0, a);
        out += &text(362.0, 663.0, b);
    }
    for (k, (s, t)) in STATEMENTS.iter().zip(PAIRS).enumerate() {
        let y = 650.0 - 13.0 * k as f32;
        out += &text(60.0, y, s);
        for c in 0..2 {
            let tick = if c == t { Tick::Strokes } else { Tick::Empty };
            out += &check_box(340.0 + 22.0 * c as f32, y - 0.5, tick);
        }
    }
    out
}

/// The line of the Markdown that holds `statement`, which must hold no other statement.
fn line_of<'a>(md: &'a str, statement: &str) -> &'a str {
    let line = md
        .lines()
        .find(|l| l.contains(statement))
        .unwrap_or_else(|| panic!("no line with {statement}: {md}"));
    for other in STATEMENTS.iter().filter(|o| **o != statement) {
        assert!(!line.contains(other), "two statements on one line: {md}");
    }
    line
}

/// A pair of boxes at the end of each statement line, without heads over them: each statement
/// keeps its own line, its boxes after it, never before the next statement.
#[test]
fn box_pairs_stay_on_their_statement_lines() {
    let out = read(&sheets(&[Sheet::new(pairs(None))]));
    let md = common::markdown(&out);
    for (s, t) in STATEMENTS.iter().zip(PAIRS) {
        let line = line_of(&md, s);
        let want = if t == 0 { "[x] [ ]" } else { "[ ] [x]" };
        let after = &line[line.find(s).expect("statement") + s.len()..];
        assert!(after.contains(want), "{line}: {md}");
    }
    assert_eq!(states(&out), [4, 4, 0], "{md}");
}

/// The same pairs under the column heads `Yes` and `No`: each box is named by the head of its
/// column after it, on the statement's line (in a row of a table or in the line).
#[test]
fn box_pairs_under_heads_are_named_by_their_column() {
    let out = read(&sheets(&[Sheet::new(pairs(Some(["Yes", "No"])))]));
    let md = common::markdown(&out);
    for (s, t) in STATEMENTS.iter().zip(PAIRS) {
        let line = line_of(&md, s);
        let want = if t == 0 {
            ["[x] Yes", "[ ] No"]
        } else {
            ["[ ] Yes", "[x] No"]
        };
        let after = &line[line.find(s).expect("statement") + s.len()..];
        in_order(after, &want).unwrap_or_else(|e| panic!("{e}: {md}"));
    }
}

/// A ruled table whose narrow cells hold an `x` each (a matrix of entries, each cell drawn as a
/// rectangle) stays a table: its cells are cells of the table, not boxes for one mark.
#[test]
fn a_ruled_table_of_x_entries_keeps_its_cells() {
    let rows = ["Tarn", "Vorn", "Wexa"];
    let (xs, top, h) = ([60.0f32, 140.0, 152.0, 164.0], 680.0f32, 12.0f32);
    let mut content = String::from("q 0 G 0.5 w\n");
    for k in 0..rows.len() {
        let y = top - h * (k + 1) as f32;
        for c in 0..3 {
            content += &format!("{} {y} {} {h} re S\n", xs[c], xs[c + 1] - xs[c]);
        }
    }
    content += "Q\n";
    for (k, r) in rows.iter().enumerate() {
        let y = top - h * (k + 1) as f32 + 3.0;
        content += &text(62.0, y, r);
        let c = if k == 1 { 152.0 } else { 140.0 };
        content += &text(c + 3.0, y, "x");
    }
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert!(md.contains("| Vorn |  | x |"), "{md}");
    assert_eq!(states(&out), [0, 0, 0], "{md}");
}

/// An `x` right after a letter on its baseline is a letter of a word, no tick: a letter within
/// a size before it (8.1 points at 9) makes it a word, and the box holds text (a field with a
/// value, no check box); 9.9 points before it, the `x` stands alone and ticks its box.
#[test]
fn an_x_of_a_word_is_no_tick() {
    for (gap, want) in [(8.1f32, [0, 0, 0]), (9.9, [1, 0, 0])] {
        let x = 100.0;
        let content = check_box(x, 649.5, Tick::Empty)
            + &text(x + 1.0 - gap, 650.7, "a")
            + &text(x + 1.0, 650.7, "x")
            + &text(x + SIDE + 4.0, 650.0, "Wexa vorn");
        let out = read(&sheets(&[Sheet::new(content)]));
        assert_eq!(states(&out), want, "gap {gap}: {}", common::markdown(&out));
    }
}

/// The head line over the columns of box pairs, printed as one run with the column heads at
/// its end (`...: Yes  No`), joins the first statement under it: one line holds the head words
/// and the first statement with its boxes, in their order. This pins today's read, a named
/// limit: no word and no box moves, only the line break after the head line is lost. Each
/// other statement keeps its own line.
#[test]
fn a_head_line_over_box_columns_joins_the_first_statement() {
    let content = text(
        60.0,
        663.0,
        "Answer the questions about the wexa:                                         Yes  No",
    ) + &pairs(None);
    let out = read(&sheets(&[Sheet::new(content)]));
    let md = common::markdown(&out);
    assert!(
        md.contains(
            "Answer the questions about the wexa: Yes  No Is the wexa paid by the hour for the \
             work in the vorn shop? [x] [ ]"
        ),
        "{md}"
    );
    for (s, t) in STATEMENTS.iter().zip(PAIRS).skip(1) {
        let line = line_of(&md, s);
        let want = if t == 0 { "[x] [ ]" } else { "[ ] [x]" };
        assert!(line.starts_with(s) && line.contains(want), "{line}: {md}");
    }
    assert_eq!(states(&out), [4, 4, 0], "{md}");
}
