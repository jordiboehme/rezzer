// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Form rows on a tagged page: under a heading, each row a printed label (a paragraph element
//! of its own) and a read-only text widget whose appearance draws the value in `/Tx` marked
//! content. The tags say nothing about the widgets. The values stand at their boxes and pair
//! with their labels as on the same page without tags, and no value is lost: a single digit
//! and a `0` are values too.

use super::*;

/// The size of the labels and of the values of the rows as the form sets them.
const ROW: f32 = 11.0;

/// A row: its label, the name of its widget's field and the widget's value (empty for none).
type Row = (&'static str, &'static str, &'static str);

/// The rows of the form: two values of words, two single digits, the last one `0`. The labels
/// carry no colon; a layout adds it (see [`Layout::colon`]).
const ROWS: [Row; 4] = [
    ("Lane of the mill", "Text1", "Quill Lane 4"),
    ("Town of the mill", "Text2", "Vorn Ash"),
    ("Bins in the yard", "Text3", "3"),
    ("Carts at the gate", "Text4", "0"),
];

/// Two rows: a name and a naught.
const TWO: [Row; 2] = [
    ("Name of the yard", "Text1", "Wexa Mill"),
    ("Bins in the yard", "Text2", "0"),
];

/// Seven rows: the form's four, an empty field, a value of three words and one of two digits.
const SEVEN: [Row; 7] = [
    ROWS[0],
    ROWS[1],
    ROWS[2],
    ROWS[3],
    ("Gate of the yard", "Text5", ""),
    ("Owner of the carts", "Text6", "Bran Tally Quill"),
    ("Carts in the shed", "Text7", "12"),
];

/// How the rows are laid out: the rows; the size of their labels, values and body text; the
/// step from one row to the next; how far right of the label's start the value box starts;
/// whether the box stands under the label, or left of it with the label right of the box;
/// whether a check box row stands among the rows (after the second); whether the labels end
/// in a colon; the baseline of the first row; and whether the file draws and tags the rows in
/// the reverse of their order on the page (the structure order then differs from the visual
/// order).
#[derive(Clone, Copy, Debug)]
struct Layout {
    rows: &'static [Row],
    size: f32,
    pitch: f32,
    offset: f32,
    under: bool,
    right: bool,
    check: bool,
    colon: bool,
    top: f32,
    reversed: bool,
    /// The size of the body text over the rows; `None` for the size of the rows.
    body: Option<f32>,
}

/// As the form sets it: four rows of 11 points, a row every 22 points, the box 170 points
/// right of the label's start.
const FORM: Layout = Layout {
    rows: &ROWS,
    size: ROW,
    pitch: 22.0,
    offset: 170.0,
    under: false,
    right: false,
    check: false,
    colon: true,
    top: 600.0,
    reversed: false,
    body: None,
};

/// The layouts the tests read: the form's; a wider and a narrower row pitch; the box nearer to
/// and farther from the label; the box under its label; the label right of its box; a check
/// box among the rows; the rows low on the page over a page number; smaller and larger text
/// with its own pitch and offset; the rows drawn and tagged in reverse order; two rows; seven
/// rows with an empty field, also reversed with a check box, and under their labels in small
/// text.
fn layouts() -> Vec<(&'static str, Layout)> {
    let l = |f: fn(&mut Layout)| {
        let mut l = FORM;
        f(&mut l);
        l
    };
    vec![
        ("form", FORM),
        ("pitch 30", l(|l| l.pitch = 30.0)),
        ("pitch 16", l(|l| l.pitch = 16.0)),
        ("offset 120", l(|l| l.offset = 120.0)),
        ("offset 260", l(|l| l.offset = 260.0)),
        ("under", l(|l| l.under = true)),
        ("right", l(|l| l.right = true)),
        ("check", l(|l| l.check = true)),
        ("low", l(|l| l.top = 140.0)),
        (
            "size 8",
            l(|l| {
                l.size = 8.0;
                l.pitch = 13.0;
                l.offset = 110.0;
            }),
        ),
        (
            "size 14",
            l(|l| {
                l.size = 14.0;
                l.pitch = 34.0;
                l.offset = 230.0;
            }),
        ),
        ("reversed", l(|l| l.reversed = true)),
        ("two rows", l(|l| l.rows = &TWO)),
        ("seven rows", l(|l| l.rows = &SEVEN)),
        (
            "seven reversed check",
            l(|l| {
                l.rows = &SEVEN;
                l.reversed = true;
                l.check = true;
                l.pitch = 26.0;
            }),
        ),
        (
            "seven under size 9",
            l(|l| {
                l.rows = &SEVEN;
                l.under = true;
                l.size = 9.0;
                l.pitch = 18.0;
            }),
        ),
    ]
}

/// The appearance of a read-only text field of `w` by `h` as the form draws it: the value in
/// `/Tx` marked content at `size`, clipped to the box, its baseline 0.189 of the size over the
/// box's bottom (2.079 points at 11 points); an empty field draws no text.
fn appearance(value: &str, size: f32, w: f32, h: f32) -> String {
    if value.is_empty() {
        return "/Tx BMC EMC".into();
    }
    let up = 0.189 * size;
    format!("/Tx BMC q 0 0 {w} {h} re W n BT /Helv {size} Tf 0 g 0 {up} Td ({value}) Tj ET Q EMC")
}

/// The label of a row as the layout prints it.
fn label_of(l: Layout, label: &str) -> String {
    if l.colon {
        format!("{label}:")
    } else {
        label.to_string()
    }
}

/// The page of `rows` laid out by `l` (see [`rows_page_at`]).
fn rows_page(l: Layout, rows: &[Row]) -> Sheet {
    rows_page_at(l, rows).0
}

/// The page of `rows` laid out by `l`: a bold heading (`H2`) and a paragraph (`P`) of body
/// text in the size of the rows, then each row's label (`P`) and its value in a read-only
/// widget; beside the label, the value's baseline stands 0.189 of the size under the label's
/// (about 2 points at 11). A page low on the paper prints a page number (an artifact, no
/// element) at the foot. With the page, where each row's label ends and its baseline.
fn rows_page_at(l: Layout, rows: &[Row]) -> (Sheet, Vec<(f32, f32)>) {
    let size = l.size;
    let mut s = Sheet::default();
    s.tags.push((
        "H2",
        common::show("F2", 1.1 * size.max(ROW), 72.0, 730.0, "Terms of the yard"),
    ));
    let body = [
        "The yard takes in bins and carts from the farms of the vale.",
        "Each bin is counted at the gate and each cart in the yard.",
        "The counts below hold for the whole term of the plan.",
        "A count of none is written as a naught in its box.",
    ];
    let mut para = String::new();
    for (k, line) in body.iter().enumerate() {
        let b = l.body.unwrap_or(size);
        para += &text(b, 72.0, 710.0 - 1.3 * b * k as f32, line);
    }
    s.tags.push(("P", para));
    let first = s.tags.len();
    let (w, h) = (277.0, size);
    let mut ends = Vec::new();
    let mut y = l.top;
    for (k, &(label, name, value)) in rows.iter().enumerate() {
        let label = label_of(l, label);
        let (x0, bottom, label_x) = if l.under {
            (72.0, y - l.pitch / 2.0 - 0.371 * size, 72.0)
        } else if l.right {
            (72.0, y - 0.371 * size, 72.0 + w + 0.5 * size)
        } else {
            (72.0 + l.offset, y - 0.371 * size, 72.0)
        };
        s.tags.push(("P", text(size, label_x, y, &label)));
        ends.push((label_x + common::font_width("FL", &label, size), y));
        s.widgets.push(Widget {
            name,
            kind: "Tx",
            value: Some(format!("({value})")),
            rect: [x0, bottom, x0 + w, bottom + h],
            shows: Some(appearance(value, size, w, h)),
            extra: "/Ff 1".into(),
            da: Some(Box::leak(format!("/Helv {size} Tf 0 g").into_boxed_str())),
        });
        y -= if l.under { 1.5 * l.pitch } else { l.pitch };
        if l.check && k == 1 {
            s.tags
                .push(("P", text(size, 72.0, y, &label_of(l, "Send by post"))));
            let x0 = 72.0 + l.offset;
            s.widgets.push(Widget {
                name: "Check1",
                kind: "Btn",
                value: Some("/Yes".into()),
                rect: [x0, y - 0.1 * size, x0 + 0.8 * size, y + 0.7 * size],
                shows: Some("q 0 g BT /ZaDb 8 Tf 1 1 Td (4) Tj ET Q".into()),
                extra: "/AS /Yes".into(),
                da: None,
            });
            y -= l.pitch;
        }
    }
    if l.reversed {
        s.tags[first..].reverse();
    }
    if l.top < 300.0 {
        s.content += &text(9.0, 290.0, 30.0, "2");
    }
    (s, ends)
}

/// The page's body text from the heading on (the rows page's or the grid page's), without
/// the form's tables after it.
fn rows_text(md: &str) -> &str {
    let at = md
        .find("Terms of the yard")
        .or_else(|| md.find("Yard of the mill"))
        .unwrap_or(0);
    let end = md.find("## Logic").unwrap_or(md.len());
    &md[at..end.max(at)]
}

/// How often `value` is written in the page from the heading on: a value of one word as a
/// word of its own (bold, or before a hard line break, too), a value of more words as it
/// stands.
fn written(md: &str, value: &str) -> usize {
    if value.contains(' ') {
        return rows_text(md).matches(value).count();
    }
    rows_text(md)
        .split(|c: char| c.is_whitespace() || c == '|')
        .filter(|w| w.trim_matches(['*', '\\']) == value)
        .count()
}

/// The values of `rows` that are not written exactly once (an empty field writes nothing).
fn not_once(md: &str, rows: &[Row]) -> Vec<(&'static str, usize)> {
    rows.iter()
        .filter(|(_, _, v)| !v.is_empty())
        .map(|(_, _, v)| (*v, written(md, v)))
        .filter(|(_, n)| *n != 1)
        .collect()
}

/// The pairs the rows must read as: each label with the value of its widget (a widget with no
/// value pairs with nothing).
fn want_pairs(l: Layout, rows: &[Row]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|(_, _, value)| !value.is_empty())
        .map(|(label, _, value)| (label_of(l, label), value.to_string()))
        .collect()
}

/// On a tagged page, form rows whose labels are paragraph elements pair each label with the
/// value of its widget, as on the same page without tags, in every layout of [`layouts`], the
/// label right of its box too (its column makes it the label). An empty field pairs with
/// nothing: its label stays text.
#[test]
fn tagged_form_rows_pair_labels_with_widget_values() {
    let mut fails = Vec::new();
    for (name, l) in layouts() {
        let out = read(&sheets_tagged(&[rows_page(l, l.rows)], true));
        let md = common::markdown(&out);
        let found = pairs(&out);
        let missing: Vec<_> = want_pairs(l, l.rows)
            .into_iter()
            .filter(|p| !found.contains(p))
            .collect();
        let empty: Vec<String> = l
            .rows
            .iter()
            .filter(|(_, _, v)| v.is_empty())
            .map(|(label, _, _)| label_of(l, label))
            .collect();
        let empty_paired = found.iter().any(|(k, _)| empty.contains(k));
        let empty_lost = empty.iter().any(|e| !rows_text(&md).contains(e.as_str()));
        // The rows read top to bottom, whatever order the file draws and tags them in.
        let want = want_pairs(l, l.rows);
        let order: Vec<&(String, String)> = found.iter().filter(|p| want.contains(p)).collect();
        let in_order = order.iter().copied().eq(want.iter());
        // A check box among the rows is written once with its state. Its label stands as far
        // from it as the text fields' labels: the check box reader takes no label that far,
        // on a page with tags or without (see `a_tagged_and_an_untagged_copy_read_the_same_rows`).
        let boxed = !l.check || rows_text(&md).matches("[x]").count() == 1;
        if !missing.is_empty() || empty_paired || empty_lost || !in_order || !boxed {
            fails.push(format!(
                "{name}: {missing:?} not in {found:?}\n{}",
                rows_text(&md)
            ));
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// Rows set larger than the body text over them (11 points over 8): the labels are near the
/// size of a heading against the body. The tags change nothing: the page reads as the same
/// page without tags, and every value is written once.
#[test]
fn rows_over_smaller_body_text_read_the_same_tagged_and_untagged() {
    let mut fails = Vec::new();
    for (name, l) in layouts().into_iter().filter(|(_, l)| l.size >= ROW) {
        let l = Layout {
            body: Some(8.0),
            ..l
        };
        let read_as = |tagged: bool| {
            let out = read(&sheets_tagged(&[rows_page(l, l.rows)], tagged));
            let md = common::markdown(&out);
            let mut found = pairs(&out);
            found.sort();
            (found, not_once(&md, l.rows), rows_text(&md).to_string())
        };
        let (tagged, plain) = (read_as(true), read_as(false));
        if tagged.0 != plain.0 || !tagged.1.is_empty() || !plain.1.is_empty() {
            fails.push(format!(
                "{name}:\n-- tagged {:?} {:?}\n{}-- untagged {:?} {:?}\n{}",
                tagged.0, tagged.1, tagged.2, plain.0, plain.1, plain.2
            ));
        }
        if name == "form" {
            println!("form over an 8 point body, tagged pairs: {:?}", tagged.0);
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// A widget's value is written in the page text once, a single digit and `0` too: tagged
/// and untagged, with and without colons, in every layout.
#[test]
fn a_single_digit_zero_widget_value_is_written() {
    let mut fails = Vec::new();
    for (name, l) in layouts() {
        for colon in [true, false] {
            for tagged in [true, false] {
                let l = Layout { colon, ..l };
                let md = common::markdown(&read(&sheets_tagged(&[rows_page(l, l.rows)], tagged)));
                let wrong = not_once(&md, l.rows);
                if !wrong.is_empty() {
                    fails.push(format!(
                        "{name} colon {colon} tagged {tagged}: {wrong:?}\n{}",
                        rows_text(&md)
                    ));
                }
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// The tags change nothing in what the rows read: the pairs of a tagged page are those of
/// the same page without tags, and each value is written as often, with and without colons
/// (without colons a label far beside its box pairs by its column, tagged or not), in every
/// layout, the label right of its box and the rows in reverse structure order too.
#[test]
fn a_tagged_and_an_untagged_copy_read_the_same_rows() {
    let mut fails = Vec::new();
    for (name, l) in layouts() {
        for colon in [true, false] {
            let l = Layout { colon, ..l };
            let read_as = |tagged: bool| {
                let out = read(&sheets_tagged(&[rows_page(l, l.rows)], tagged));
                let md = common::markdown(&out);
                let mut found = pairs(&out);
                found.sort();
                let mut counts: Vec<usize> =
                    l.rows.iter().map(|(_, _, v)| written(&md, v)).collect();
                // The check box, with its state and what stands on its line.
                let boxes: Vec<&str> = rows_text(&md)
                    .lines()
                    .filter(|line| line.contains("[x]"))
                    .collect();
                counts.push(boxes.len());
                (found, counts, rows_text(&md).to_string(), boxes.join("\n"))
            };
            let (tagged, plain) = (read_as(true), read_as(false));
            if tagged.0 != plain.0 || tagged.1 != plain.1 || tagged.3 != plain.3 {
                fails.push(format!(
                    "{name} colon {colon}:\n-- tagged {:?} {:?}\n{}-- untagged {:?} {:?}\n{}",
                    tagged.0, tagged.1, tagged.2, plain.0, plain.1, plain.2
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// A widget value that equals a footnote number on the page is still written and paired: the
/// label of its row carries the raised number (its own `Lbl` element), the legend under the
/// rows starts with it, and the value of the row is that number. Every layout whose labels
/// pair (not the label right of its box), tagged and untagged.
#[test]
fn a_widget_value_equal_to_a_footnote_number_is_still_written() {
    let mut fails = Vec::new();
    for (name, l) in layouts().into_iter().filter(|(_, l)| !l.right) {
        let mut rows = l.rows.to_vec();
        rows[1].2 = "1";
        for tagged in [true, false] {
            let (mut s, ends) = rows_page_at(l, &rows);
            // The raised number after the label of the second row, 0.7 of its size, raised
            // by 0.48 of it, as the form of c3 sets it.
            let (end, y) = ends[1];
            s.tags
                .push(("Lbl", text(0.7 * l.size, end, y + 0.48 * l.size, "1")));
            s.tags.push((
                "Note",
                text(7.0, 72.0, 50.0, "1 Bins are counted at the gate."),
            ));
            let out = read(&sheets_tagged(&[s], tagged));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let value_paired = found
                .iter()
                .any(|(k, v)| k.starts_with(rows[1].0) && v == "1");
            let wrong = not_once(&md, &rows[2..]);
            if !value_paired || !wrong.is_empty() {
                fails.push(format!(
                    "{name} tagged {tagged}: {found:?} {wrong:?}\n{}",
                    rows_text(&md)
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// The tags still hold where a row would split an element: a label that shares its paragraph
/// element with a sentence, or a label tagged as a heading, is not taken into a pair. The
/// element stays whole, and every value is still written once.
#[test]
fn a_label_that_shares_its_element_stays_in_it() {
    let mut fails = Vec::new();
    for (name, l) in layouts().into_iter().filter(|(_, l)| !l.reversed) {
        for shared in ["P", "H3"] {
            let mut s = rows_page(l, l.rows);
            // The first row's label element (after the heading and the body) also holds a
            // sentence over the rows.
            let (_, label) = s.tags[2].clone();
            let sentence = text(
                l.size,
                72.0,
                l.top + 2.5 * l.size,
                "Fill in each row by hand.",
            );
            s.tags[2] = (shared, format!("{sentence}{label}"));
            let out = read(&sheets_tagged(&[s], true));
            let md = common::markdown(&out);
            let first = label_of(l, l.rows[0].0);
            let split = pairs(&out).iter().any(|(k, _)| *k == first);
            let lost = !not_once(&md, l.rows).is_empty();
            if split || lost || !rows_text(&md).contains("Fill in each row by hand.") {
                fails.push(format!("{name} {shared}:\n{}", rows_text(&md)));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// The trace of the form's page, tagged and not: the runs as the region engine takes them
/// (text, place, line, the block each is written in) and the regions with their signals.
#[test]
#[ignore = "a trace, run by hand"]
fn trace_tagged_form_rows() {
    if let Ok(name) = std::env::var("ROWS_TRACE") {
        let (_, l) = layouts()
            .into_iter()
            .find(|(n, _)| *n == name)
            .expect("a layout");
        let bytes = sheets_tagged(&[rows_page(l, l.rows)], true);
        let (out, pages) = common::read_engine_pages(&bytes);
        println!("{}", rows_text(&common::markdown(&out)));
        for p in &pages {
            for (i, t) in p.input.texts.iter().enumerate() {
                println!(
                    "run {i}: {:?} x {} y {} w {} line {}",
                    t.text, t.x, t.y, t.w, t.line
                );
            }
        }
        return;
    }
    for (name, l) in layouts() {
        for tagged in [true, false] {
            let md = common::markdown(&read(&sheets_tagged(&[rows_page(l, l.rows)], tagged)));
            println!("== {name} tagged {tagged}\n{}", rows_text(&md));
        }
    }
    for tagged in [true, false] {
        let bytes = sheets_tagged(&[rows_page(FORM, &ROWS)], tagged);
        let (out, pages) = common::read_engine_pages(&bytes);
        println!("== tagged {tagged}\n{}", rows_text(&common::markdown(&out)));
        for p in &pages {
            for (i, t) in p.input.texts.iter().enumerate() {
                println!(
                    "run {i}: {:?} x {} y {} w {} h {} line {:?} block {:?}",
                    t.text,
                    t.x,
                    t.y,
                    t.w,
                    t.h,
                    t.line,
                    p.run_blocks.get(i)
                );
            }
            for r in &p.regions.regions {
                println!(
                    "region {:?} {:?} {:?} signals {:?} unsure {:?}",
                    r.kind,
                    r.certainty,
                    common::region_texts(p, r),
                    r.signals.iter().map(|s| &s.id).collect::<Vec<_>>(),
                    r.unsure
                );
            }
        }
    }
}

/// The layouts whose labels carry no colon and stand beside their boxes, each with another
/// pitch, offset, size or count of rows: the label column and the box column support each
/// other row by row.
fn columns() -> Vec<(&'static str, Layout)> {
    layouts()
        .into_iter()
        .filter(|(_, l)| !l.under && !l.check && l.top > 300.0)
        .map(|(name, l)| (name, Layout { colon: false, ..l }))
        .collect()
}

/// Labels without a colon beside their boxes pair with the values when the page supports it:
/// two or more rows share the label column and the box column, each label on its box's line.
/// The labels left of their boxes and right of them, tagged and untagged, at every pitch,
/// offset, size and count of rows of [`columns`]; the rows read top to bottom.
#[test]
fn rows_without_colons_pair_by_their_columns() {
    let mut fails = Vec::new();
    for (name, l) in columns() {
        for tagged in [true, false] {
            let out = read(&sheets_tagged(&[rows_page(l, l.rows)], tagged));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let want = want_pairs(l, l.rows);
            let order: Vec<&(String, String)> = found.iter().filter(|p| want.contains(p)).collect();
            if !order.iter().copied().eq(want.iter()) || !not_once(&md, l.rows).is_empty() {
                fails.push(format!(
                    "{name} tagged {tagged}: {want:?} against {found:?}\n{}",
                    rows_text(&md)
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// One row with no colon and nothing to support it stays unpaired, its label and its value
/// written as text: one row is no column. Beside the box, left and right, tagged and not.
#[test]
fn a_lone_row_without_a_colon_stays_unpaired() {
    let mut fails = Vec::new();
    let one: &'static [Row] = &[("Gate of the yard", "Text1", "Quill Lane 4")];
    for right in [false, true] {
        for tagged in [true, false] {
            let l = Layout {
                rows: one,
                colon: false,
                right,
                ..FORM
            };
            let out = read(&sheets_tagged(&[rows_page(l, l.rows)], tagged));
            let md = common::markdown(&out);
            let paired = !pairs(&out).is_empty();
            if paired || !not_once(&md, one).is_empty() || !md.contains("Gate of the yard") {
                fails.push(format!(
                    "right {right} tagged {tagged}:\n{}",
                    rows_text(&md)
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// A column of check boxes far right of their labels (no colons): each box is written with
/// its state on its label's line, tagged and untagged, at two offsets (the check box reader
/// reads such a column already, and the column rule of the labels keeps it so).
#[test]
fn a_check_box_column_far_right_takes_its_labels() {
    let mut fails = Vec::new();
    let rows = [
        ("Send by post", "Check1", true),
        ("Send by mail", "Check2", false),
        ("Keep a copy", "Check3", true),
    ];
    for offset in [170.0, 260.0] {
        for tagged in [true, false] {
            let mut s = rows_page(Layout { rows: &[], ..FORM }, &[]);
            for (k, (label, name, on)) in rows.iter().enumerate() {
                let y = 600.0 - 22.0 * k as f32;
                s.tags.push(("P", text(ROW, 72.0, y, label)));
                let x0 = 72.0 + offset;
                let state = if *on { "/Yes" } else { "/Off" };
                s.widgets.push(Widget {
                    name,
                    kind: "Btn",
                    value: Some(state.into()),
                    rect: [x0, y - 1.0, x0 + 9.0, y + 8.0],
                    shows: Some("q 0 g BT /ZaDb 8 Tf 1 1 Td (4) Tj ET Q".into()),
                    extra: format!("/AS {state}"),
                    da: None,
                });
            }
            let md = common::markdown(&read(&sheets_tagged(&[s], tagged)));
            for (label, _, on) in rows {
                let mark = if on { "[x]" } else { "[ ]" };
                let together = rows_text(&md)
                    .lines()
                    .filter(|line| line.contains(label) && line.contains(mark))
                    .count();
                if together != 1 {
                    fails.push(format!(
                        "offset {offset} tagged {tagged}: {label} {mark}\n{}",
                        rows_text(&md)
                    ));
                }
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// What never becomes a label by its column: a column of short bold headings, each on the
/// line of a box of a column of boxes, and a paragraph of short lines beside a column of
/// fields (its lines at the text's leading, the fields at their own pitch). Neither pairs,
/// tagged or untagged, and every value is still written once.
#[test]
fn headings_and_prose_beside_boxes_do_not_pair() {
    let mut fails = Vec::new();
    let heads: &'static [Row] = &[
        ("Yard", "Text1", "Quill Lane 4"),
        ("Gate", "Text2", "Vorn Ash"),
        ("Shed", "Text3", "3"),
    ];
    let prose = [
        "The yard keeps its bins",
        "until the end of the term,",
        "and the carts stand in",
        "the shed by the gate when",
        "the farms bring in plums.",
        "Each bin is counted once.",
        "No cart leaves the yard",
        "before the count is done.",
    ];
    for tagged in [true, false] {
        // The headings: bold, in the size of the rows, in their own column.
        let l = FORM;
        let mut s = rows_page(Layout { rows: &[], ..l }, &[]);
        for (k, (head, name, value)) in heads.iter().enumerate() {
            let y = 600.0 - 22.0 * k as f32;
            s.tags.push(("H3", common::show("F2", ROW, 72.0, y, head)));
            let x0 = 72.0 + l.offset;
            s.widgets.push(Widget {
                name,
                kind: "Tx",
                value: Some(format!("({value})")),
                rect: [x0, y - 0.371 * ROW, x0 + 277.0, y + 0.629 * ROW],
                shows: Some(appearance(value, ROW, 277.0, ROW)),
                extra: "/Ff 1".into(),
                da: None,
            });
        }
        let out = read(&sheets_tagged(&[s], tagged));
        let md = common::markdown(&out);
        let wrong: Vec<_> = pairs(&out)
            .into_iter()
            .filter(|(k, _)| heads.iter().any(|(h, _, _)| k.contains(h)))
            .collect();
        if !wrong.is_empty() || !not_once(&md, heads).is_empty() {
            fails.push(format!(
                "headings tagged {tagged}: {wrong:?}\n{}",
                rows_text(&md)
            ));
        }
        // The prose: one paragraph of short lines at 1.2 of the size, the fields at 22.
        let mut s = rows_page(Layout { rows: &[], ..l }, &[]);
        let mut para = String::new();
        for (k, line) in prose.iter().enumerate() {
            para += &text(ROW, 72.0, 600.0 - 1.2 * ROW * k as f32, line);
        }
        s.tags.push(("P", para));
        for (k, (_, name, value)) in ROWS.iter().enumerate() {
            let y = 600.0 - 22.0 * k as f32;
            let x0 = 72.0 + 200.0;
            s.widgets.push(Widget {
                name,
                kind: "Tx",
                value: Some(format!("({value})")),
                rect: [x0, y - 0.371 * ROW, x0 + 277.0, y + 0.629 * ROW],
                shows: Some(appearance(value, ROW, 277.0, ROW)),
                extra: "/Ff 1".into(),
                da: None,
            });
        }
        let out = read(&sheets_tagged(&[s], tagged));
        let md = common::markdown(&out);
        let wrong: Vec<_> = pairs(&out)
            .into_iter()
            .filter(|(k, _)| {
                prose
                    .iter()
                    .any(|p| k.contains(p.trim_end_matches([',', '.'])))
            })
            .collect();
        if !wrong.is_empty() || !not_once(&md, &ROWS).is_empty() {
            fails.push(format!(
                "prose tagged {tagged}: {wrong:?}\n{}",
                rows_text(&md)
            ));
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// Rows set as a grid of two columns: how wide the label cells and the value cells are, the
/// step from row to row, whether the cells are ruled (thin strokes on all sides), how far
/// over the first row's baseline the heading's baseline stands and how far under the last
/// row's the paragraph after the rows starts, as shares of the pitch.
#[derive(Clone, Copy, Debug)]
struct Grid {
    rows: &'static [Row],
    size: f32,
    pitch: f32,
    label_w: f32,
    value_w: f32,
    ruled: bool,
    heading: f32,
    after: f32,
}

/// As the order form sets its rows: four rows of 11 points every 22 points, label cells 170
/// points wide and value cells 283, ruled, the heading and the paragraph after closer than
/// the pitch.
const GRID: Grid = Grid {
    rows: &ROWS,
    size: ROW,
    pitch: 22.0,
    label_w: 170.0,
    value_w: 283.0,
    ruled: true,
    heading: 0.9,
    after: 0.9,
};

/// The grids the tests read: the form's; unruled; other pitches, widths, sizes and rows; the
/// heading and the paragraph nearer still, and farther than the pitch.
fn grids() -> Vec<(&'static str, Grid)> {
    let g = |f: fn(&mut Grid)| {
        let mut g = GRID;
        f(&mut g);
        g
    };
    vec![
        ("grid", GRID),
        ("unruled", g(|g| g.ruled = false)),
        ("pitch 30", g(|g| g.pitch = 30.0)),
        ("pitch 17", g(|g| g.pitch = 17.0)),
        (
            "narrow",
            g(|g| {
                g.label_w = 110.0;
                g.value_w = 200.0;
            }),
        ),
        ("wide", g(|g| g.label_w = 240.0)),
        (
            "size 9",
            g(|g| {
                g.size = 9.0;
                g.pitch = 16.0;
                g.label_w = 130.0;
            }),
        ),
        ("two rows", g(|g| g.rows = &TWO)),
        ("seven rows", g(|g| g.rows = &SEVEN)),
        (
            "tight",
            g(|g| {
                g.heading = 0.75;
                g.after = 0.75;
            }),
        ),
        (
            "loose",
            g(|g| {
                g.heading = 1.6;
                g.after = 1.6;
                g.ruled = false;
            }),
        ),
    ]
}

/// The page of a grid of rows: a heading bar (a filled grey band with a bold heading, `H2`)
/// over the first row, each row a label cell (the label, `P`, 3 points inside it) and a value
/// cell (a read-only widget, the value's baseline 0.189 of the size under the label's), and a
/// paragraph (`P`) across the page under the last row, starting 3 points left of the labels.
/// The paragraph is set in the size of the rows and is the most text on the page, so the
/// rows are not larger than the page's body (see
/// `rows_over_smaller_body_text_read_the_same_tagged_and_untagged` for that).
fn grid_page(g: Grid) -> Sheet {
    let size = g.size;
    let mut s = Sheet::default();
    let x = 60.0;
    let top = 600.0;
    let hy = top + g.heading * g.pitch;
    s.content += &format!(
        "q 0.85 g {x} {} {} {} re f Q\n",
        hy - 0.4 * size,
        g.label_w + g.value_w,
        1.5 * size
    );
    s.tags.push((
        "H2",
        common::show("F2", 12.0, x + 3.0, hy, "Yard of the mill"),
    ));
    let mut y = top;
    for &(label, name, value) in g.rows {
        let bottom = y - 0.5 * (g.pitch - size) - 0.2 * size;
        if g.ruled {
            s.content += &format!(
                "q 0.7 w {x} {bottom} {} {} re S {} {bottom} {} {} re S Q\n",
                g.label_w,
                g.pitch,
                x + g.label_w,
                g.value_w,
                g.pitch
            );
        }
        s.tags.push(("P", text(size, x + 3.0, y, label)));
        let x0 = x + g.label_w + 3.0;
        let wb = y - 0.371 * size;
        let w = g.value_w - 6.0;
        s.widgets.push(Widget {
            name,
            kind: "Tx",
            value: Some(format!("({value})")),
            rect: [x0, wb, x0 + w, wb + size],
            shows: Some(appearance(value, size, w, size)),
            extra: "/Ff 1".into(),
            da: Some(Box::leak(format!("/Helv {size} Tf 0 g").into_boxed_str())),
        });
        y -= g.pitch;
    }
    let after = y + g.pitch - g.after * g.pitch;
    let lines = [
        "The yard takes the bins and carts named above for the whole term of the plan, and each",
        "count is checked at the gate before the carts may leave the yard again. A cart that",
        "comes late is counted on the next day, and a bin that is not full counts as one bin",
        "all the same, as the terms of the yard say in their first part.",
    ];
    let mut para = String::new();
    for (k, line) in lines.iter().enumerate() {
        para += &text(size, x, after - 1.25 * size * k as f32, line);
    }
    s.tags.push(("P", para));
    s
}

/// Rows set as a ruled or unruled grid of two columns, under a heading bar and over a
/// paragraph that stand nearer than the pitch: each label (no colon) pairs with its widget's
/// value, top to bottom, tagged and untagged; every value is written once; the heading and
/// the paragraph are no labels.
#[test]
fn grid_rows_under_a_heading_bar_pair_their_cells() {
    let mut fails = Vec::new();
    for (name, g) in grids() {
        for tagged in [true, false] {
            let out = read(&sheets_tagged(&[grid_page(g)], tagged));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let want: Vec<(String, String)> = g
                .rows
                .iter()
                .filter(|(_, _, v)| !v.is_empty())
                .map(|(l, _, v)| (l.to_string(), v.to_string()))
                .collect();
            let order: Vec<&(String, String)> = found.iter().filter(|p| want.contains(p)).collect();
            let text = rows_text(&md);
            let once = not_once(&md, g.rows).is_empty();
            let stray = found
                .iter()
                .any(|(k, _)| k.contains("Yard of") || k.contains("The yard takes"));
            if !order.iter().copied().eq(want.iter()) || !once || stray {
                fails.push(format!("{name} tagged {tagged}: {found:?}\n{text}"));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// A unit printed right of every value box (the same short text on each row) names no box:
/// the labels left of the boxes keep their values, with colons (near the boxes or far) and
/// without, tagged and untagged; the unit is never a label and each value is written once.
#[test]
fn a_unit_right_of_every_box_takes_no_label() {
    let mut fails = Vec::new();
    let mut cases: Vec<(&str, Layout)> = vec![
        ("form", FORM),
        (
            "offset 120",
            Layout {
                offset: 120.0,
                ..FORM
            },
        ),
    ];
    cases.extend(columns().into_iter().filter(|(_, l)| !l.right));
    for (name, l) in cases {
        let (mut sheet, _) = rows_page_at(l, l.rows);
        let mut y = l.top;
        for _ in l.rows {
            let x = 72.0 + l.offset + 277.0 + 0.3 * l.size;
            sheet.tags.push(("P", text(l.size, x, y, "kg")));
            y -= l.pitch;
        }
        for tagged in [true, false] {
            let out = read(&sheets_tagged(&[sheet.clone()], tagged));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let want = want_pairs(l, l.rows);
            let missing: Vec<_> = want.iter().filter(|p| !found.contains(p)).collect();
            let unit = found.iter().any(|(k, _)| k.contains("kg"));
            let lost = not_once(&md, l.rows);
            if !missing.is_empty() || unit || !lost.is_empty() {
                fails.push(format!(
                    "{name} colon {} tagged {tagged}: {missing:?} not in {found:?}, {lost:?}\n{}",
                    l.colon,
                    rows_text(&md)
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// Two address blocks in one column with the same labels (a billing and a delivery address).
const ADDRESSES: [Row; 6] = [
    ("Name", "Text1", "Wexa Mill"),
    ("Street", "Text2", "Quill Lane 4"),
    ("Town", "Text3", "Vorn Ash"),
    ("Name", "Text4", "Bran Tally"),
    ("Street", "Text5", "Gate Row 9"),
    ("Town", "Text6", "Ashby"),
];

/// Two address blocks in one column, the same labels in each, without colons and far left of
/// their boxes: each label pairs with its own value, tagged and untagged, at two pitches, and
/// every value is written once.
#[test]
fn two_address_blocks_with_the_same_labels_pair_each_row() {
    let mut fails = Vec::new();
    for pitch in [22.0, 30.0] {
        let l = Layout {
            rows: &ADDRESSES,
            colon: false,
            pitch,
            ..FORM
        };
        for tagged in [true, false] {
            let out = read(&sheets_tagged(&[rows_page(l, l.rows)], tagged));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let want = want_pairs(l, l.rows);
            let lost = not_once(&md, l.rows);
            if found != want || !lost.is_empty() {
                fails.push(format!(
                    "pitch {pitch} tagged {tagged}: {found:?} against {want:?}, {lost:?}\n{}",
                    rows_text(&md)
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}
