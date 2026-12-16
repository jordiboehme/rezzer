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

/// The page's body text from the heading on, without the form's tables after it.
fn rows_text(md: &str) -> &str {
    let at = md.find("Terms of the yard").unwrap_or(0);
    let end = md.find("## Logic").unwrap_or(md.len());
    &md[at..end]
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
/// value of its widget, as on the same page without tags, in every layout of [`layouts`] but
/// a label right of its box: no page pairs that one, tagged or not (the label search looks
/// left of a box, over it and under it), so it is read by
/// `a_tagged_and_an_untagged_copy_read_the_same_rows` only. An empty field pairs with
/// nothing: its label stays text.
#[test]
fn tagged_form_rows_pair_labels_with_widget_values() {
    let mut fails = Vec::new();
    for (name, l) in layouts().into_iter().filter(|(_, l)| !l.right) {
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
/// (without colons a label beside its box is too far from it to pair, tagged or not), in
/// every layout, the label right of its box and the rows in reverse structure order too.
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
