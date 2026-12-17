// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shapes of the review of the form values: each a page on which a label, a value or a
//! check box was read wrong, and how it must read.

use super::*;

/// A text of Helvetica Bold (`/F2`) at `size`.
fn bold(size: f32, x: f32, y: f32, words: &str) -> String {
    show("F2", size, x, y, words)
}

fn has_pair(out: &ReadOutcome, label: &str, value: &str) -> bool {
    pairs(out).contains(&(label.into(), value.into()))
}

/// The values of the pairs whose label is `label`.
fn values_of(out: &ReadOutcome, label: &str) -> Vec<String> {
    pairs(out)
        .into_iter()
        .filter(|(l, _)| l == label)
        .map(|(_, v)| v)
        .collect()
}

/// The label of the pair whose value is `value`.
fn label_of(out: &ReadOutcome, value: &str) -> Option<String> {
    pairs(out)
        .into_iter()
        .find(|(_, v)| v == value)
        .map(|(l, _)| l)
}

const LEFT: [(&str, &str, &str); 3] = [
    ("Quill Lane 4", "Street:", "Text1"),
    ("Vorn", "Town:", "Text2"),
    ("Wexa Mill", "Provider:", "Text3"),
];

/// Three fields 24 points apart, each label left of its box on its baseline, live widgets or
/// flattened values, under `over` (a line over the first box).
fn left_labels(over: &str, live: bool) -> Sheet {
    let mut s = Sheet {
        content: over.to_string(),
        ..Sheet::default()
    };
    for (k, (v, l, n)) in LEFT.iter().enumerate() {
        let y = 690.0 - 24.0 * k as f32;
        s.content += &text(SMALL, 40.0, y + 3.15, l);
        s.content += &line(100.0, 300.0, y);
        let at = [100.0, y, 300.0, y + 14.0];
        if live {
            s.widgets.push(Widget::text(n, at, v));
        } else {
            s.flats.push(Flat::text(at, v));
        }
    }
    s
}

fn left_labels_hold(s: Sheet) {
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    for (v, l, _) in LEFT {
        assert!(has_pair(&out, l, v), "{l} {v} in {:?}\n{md}", pairs(&out));
    }
    assert!(values_of(&out, "Delivery place").is_empty(), "{md}");
    assert!(values_of(&out, "Write in block letters").is_empty(), "{md}");
}

/// A bold section heading over the first box is no label: each box keeps its label left of
/// it (review finding 1, probe p01).
#[test]
fn a_heading_over_the_first_box_is_no_label() {
    left_labels_hold(left_labels(&bold(9.0, 40.0, 712.0, "Delivery place"), true));
    let out = read(&sheets(&[left_labels(
        &bold(9.0, 40.0, 712.0, "Delivery place"),
        true,
    )]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Text1", "Label").as_deref(),
        Some("Street:"),
        "{md}"
    );
}

/// An instruction line over the first box is no label (probe p01b).
#[test]
fn an_instruction_line_over_the_first_box_is_no_label() {
    left_labels_hold(left_labels(
        &text(SMALL, 40.0, 708.0, "Write in block letters"),
        true,
    ));
}

/// The same with flattened values (probe p01c).
#[test]
fn a_heading_over_flattened_values_is_no_label() {
    left_labels_hold(left_labels(
        &bold(9.0, 40.0, 712.0, "Delivery place"),
        false,
    ));
}

/// Labels over their boxes: a long first label, an unlabelled box or a line under the last
/// box does not move every label one box down (finding 2, probes p23 and p04b).
#[test]
fn a_line_under_the_last_box_does_not_shift_the_labels_over() {
    for first in [Some("Full name of the person who signs here"), None] {
        let mut s = Sheet::default();
        for (k, (v, l)) in [
            ("Quill Arnsen", first),
            ("Vorn", Some("Town")),
            ("Wexa Mill", Some("Provider")),
        ]
        .iter()
        .enumerate()
        {
            let y = 680.0 - 30.0 * k as f32;
            if let Some(l) = l {
                s.content += &text(SMALL, 60.0, y + 16.0, l);
            }
            s.content += &line(60.0, 300.0, y);
            s.widgets.push(Widget::text(
                ["Text1", "Text2", "Text3"][k],
                [60.0, y, 300.0, y + 14.0],
                v,
            ));
        }
        s.content += &text(SMALL, 60.0, 680.0 - 60.0 - 9.0, "Signed");
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        assert!(has_pair(&out, "Town", "Vorn"), "{:?}\n{md}", pairs(&out));
        assert!(
            has_pair(&out, "Provider", "Wexa Mill"),
            "{:?}\n{md}",
            pairs(&out)
        );
        assert!(values_of(&out, "Signed").is_empty(), "{md}");
        assert_eq!(label_of(&out, "Quill Arnsen"), None, "{md}");
    }
}

/// A row of amounts under a box is no label (finding 3, probe p16).
#[test]
fn a_row_of_values_under_a_box_is_no_label() {
    let mut s = Sheet::default();
    for (k, (v, l)) in [
        ("Quill Lane 4", "Street"),
        ("Vorn", "Town"),
        ("Wexa Mill", "4,50  9,00  13,50"),
    ]
    .iter()
    .enumerate()
    {
        let y = 680.0 - 30.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.content += &under(60.0, y, l);
        s.widgets.push(Widget::text(
            ["Text1", "Text2", "Text3"][k],
            [60.0, y, 300.0, y + 14.0],
            v,
        ));
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(has_pair(&out, "Street", "Quill Lane 4"), "{md}");
    assert!(has_pair(&out, "Town", "Vorn"), "{md}");
    assert_eq!(label_of(&out, "Wexa Mill"), None, "{md}");
    assert_eq!(form_cell(&md, "Text3", "Label").unwrap_or_default(), "");
}

/// A value the page prints a few points under the widget's box, the same as the widget
/// holds, is written once (finding 4, probe p05b).
#[test]
fn a_page_value_just_under_the_box_is_written_once() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 250.0, 650.0);
    s.content += &text(SMALL, 60.0, 632.0, "Provider");
    s.content += &text(VALUE, 62.0, 645.0, "Wexa Mill");
    let mut w = Widget::text("Text9", [60.0, 650.0, 250.0, 664.0], "Wexa Mill");
    w.shows = None;
    s.widgets.push(w);
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(times(&out, "Wexa Mill"), 1, "{md}");
}

/// A label printed inside the widget's box, over the value, is its label: no note, and the
/// value pairs with it (finding 5, probe p13).
#[test]
fn a_label_inside_the_widget_box_is_its_label() {
    let mut s = Sheet::default();
    s.content += "q 0.5 w 60 640 240 32 re S Q\n";
    s.content += &text(6.0, 62.0, 664.0, "Name of the vornholder");
    let mut w = Widget::text("Text1", [60.0, 640.0, 300.0, 672.0], "Quill Arnsen");
    w.shows = None;
    s.widgets.push(w);
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(
        has_pair(&out, "Name of the vornholder", "Quill Arnsen"),
        "{:?}\n{md}",
        pairs(&out)
    );
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Text1") || l.what.contains("vornholder")),
        "{:#?}",
        out.document.losses
    );
}

/// A combo box with export values writes the text it shows at its box; the Form table keeps
/// the export value and shows the text too (finding 6, probe p12).
#[test]
fn a_combo_writes_the_text_of_its_choice() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 250.0, 650.0);
    s.content += &text(SMALL, 60.0, 642.0, "Provider");
    let mut w = Widget::text("Drop1", [60.0, 650.0, 250.0, 664.0], "wx");
    w.kind = "Ch";
    w.extra = "/Ff 131072 /Opt [[(wx) (Wexa Mill)] [(vn) (Vorn Hall)]]".into();
    w.shows = Some(field_text("Wexa Mill", 14.0));
    s.widgets.push(w);
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(has_pair(&out, "Provider", "Wexa Mill"), "{md}");
    let value = form_cell(&md, "Drop1", "Value").unwrap_or_default();
    assert!(
        value.contains("wx") && value.contains("Wexa Mill"),
        "{value}\n{md}"
    );
}

/// A check box widget.
fn check(name: &'static str, rect: [f32; 4], v: Option<&str>, state: Option<&str>) -> Widget {
    Widget {
        name,
        kind: "Btn",
        value: v.map(|v| format!("/{v}")),
        rect,
        shows: Some("q 0 g BT /ZaDb 8 Tf 1 1 Td (4) Tj ET Q".into()),
        extra: state.map(|s| format!("/AS /{s}")).unwrap_or_default(),
        da: None,
    }
}

/// A check box with `/V /Yes` and no `/AS` is ticked; one whose `/V` and `/AS` disagree is
/// unsure, with a note (finding 7, probe c5).
#[test]
fn a_check_box_state_comes_from_its_value_when_it_has_no_look() {
    let page = |w: Widget| {
        let mut s = Sheet::default();
        s.content += &text(BODY, 72.0, 651.0, "Send by post");
        s.widgets.push(w);
        read(&sheets(&[s]))
    };
    let out = page(check(
        "Check1",
        [60.0, 650.0, 68.0, 658.0],
        Some("Yes"),
        None,
    ));
    let md = common::markdown(&out);
    assert!(md.contains("[x] Send by post"), "{md}");
    let out = page(check(
        "Check1",
        [60.0, 650.0, 68.0, 658.0],
        Some("Yes"),
        Some("Off"),
    ));
    let md = common::markdown(&out);
    assert!(md.contains("[?] Send by post"), "{md}");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Uncertain && l.what.contains("Check1")),
        "{:#?}",
        out.document.losses
    );
}

/// Fields of automatic size in a low box pair with their labels as in a high box: the size a
/// value is set in at its box does not decide the pair (finding 8, probe p25).
#[test]
fn an_automatic_size_does_not_decide_the_pair() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 250.0, 650.0);
    s.content += &text(8.0, 60.0, 641.0, "Provider");
    s.content += &line(300.0, 500.0, 650.0);
    s.content += &text(8.0, 300.0, 641.0, "Mail");
    for (n, r, v) in [
        ("Text9", [60.0, 650.0, 250.0, 660.0], "Wexa Mill"),
        ("email", [300.0, 650.0, 500.0, 664.0], "a@vorn.example"),
    ] {
        let mut w = Widget::text(n, r, v);
        w.shows = None;
        w.da = Some("/Helv 0 Tf 0 g");
        s.widgets.push(w);
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(has_pair(&out, "Provider", "Wexa Mill"), "{md}");
    assert!(has_pair(&out, "Mail", "a@vorn.example"), "{md}");
}

/// A flattened value without `/Tx` marking, drawn on the rule of its box with a smaller
/// label under it, is a value: no heading, paired with its label (finding 9, probe p08).
#[test]
fn a_flattened_value_without_marking_on_its_rule_is_a_value() {
    let mut s = Sheet::default();
    for (k, (v, l)) in STACKED.iter().enumerate() {
        let y = 680.0 - 30.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.content += &under(60.0, y, l);
        let mut f = Flat::text([60.0, y, 300.0, y + 14.0], v);
        f.stream = f
            .stream
            .trim_start_matches("/Tx BMC ")
            .trim_end_matches(" EMC")
            .to_string();
        s.flats.push(f);
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    for (v, l) in STACKED {
        assert!(has_pair(&out, l, v), "{l} {v}\n{md}");
        assert!(!headings(&out).iter().any(|h| h.contains(v)), "{md}");
    }
}

/// Three drawn boxes, the third under a check box field that is on: the note on boxes with
/// no mark does not say that a form field is not read (finding 10, probe c6).
#[test]
fn the_no_mark_note_does_not_name_a_form_field_that_is_read() {
    let mut s = Sheet::default();
    for (k, l) in ["Arnplan", "Belplan", "Corplan"].iter().enumerate() {
        let y = 650.0 - 14.0 * k as f32;
        s.content += &format!("q 0.5 w 60 {y} 8 8 re S Q\n");
        s.content += &text(BODY, 72.0, y + 1.0, l);
    }
    s.widgets.push(check(
        "Check1",
        [60.0, 622.0, 68.0, 630.0],
        Some("Yes"),
        Some("Yes"),
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(md.contains("[x] Corplan"), "{md}");
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("a form field")),
        "{:#?}",
        out.document.losses
    );
}

/// Many boxes in rows, each row a stair (each box a little higher than the one before): the
/// pairs read row by row, left to right (finding 11, probe p26).
#[test]
fn staggered_rows_read_in_order() {
    let mut s = Sheet::default();
    let names: Vec<&'static str> = (1..=48)
        .map(|n| &*Box::leak(format!("Text{n}").into_boxed_str()))
        .collect();
    let mut n = 0;
    for r in 0..12 {
        for col in 0..4 {
            let x0 = 40.0 + 130.0 * col as f32;
            let y = 520.0 - 36.0 * r as f32 + 5.0 * col as f32;
            s.content += &line(x0, x0 + 120.0, y);
            s.content += &under(x0, y, &format!("Lab{}", n + 1));
            s.widgets.push(Widget::text(
                names[n],
                [x0, y, x0 + 120.0, y + 14.0],
                &format!("Val{}", n + 1),
            ));
            n += 1;
        }
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let got: Vec<String> = pairs(&out).into_iter().map(|(_, v)| v).collect();
    let want: Vec<String> = (1..=48).map(|n| format!("Val{n}")).collect();
    assert_eq!(got, want, "{md}");
}

/// A check box field gets the label the page prints beside it in the Form table (finding 13).
#[test]
fn a_check_box_field_gets_its_label() {
    let mut s = Sheet::default();
    s.content += &text(BODY, 72.0, 651.0, "Send by post");
    s.widgets.push(check(
        "Check1",
        [60.0, 650.0, 68.0, 658.0],
        Some("Yes"),
        Some("Yes"),
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Check1", "Label").as_deref(),
        Some("Send by post"),
        "{md}"
    );
}

/// An empty field gets its printed label in the Form table, but no pair in the text
/// (finding 14, probe p19).
#[test]
fn an_empty_field_gets_its_label_in_the_form_table() {
    let mut s = live_row(650.0, &[(60.0, 250.0, "Text9", "Wexa Mill", "Provider")]);
    s.content += &line(300.0, 500.0, 650.0);
    s.content += &under(300.0, 650.0, "Mail");
    s.widgets.push(Widget {
        name: "email",
        kind: "Tx",
        value: None,
        rect: [300.0, 650.0, 500.0, 664.0],
        shows: None,
        extra: String::new(),
        da: None,
    });
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(has_pair(&out, "Provider", "Wexa Mill"), "{md}");
    assert!(values_of(&out, "Mail").is_empty(), "{md}");
    assert_eq!(
        form_cell(&md, "email", "Label").as_deref(),
        Some("Mail"),
        "{md}"
    );
}

/// A password field never writes its value (finding 15, probe p11).
#[test]
fn a_password_field_hides_its_value() {
    let mut s = live_row(650.0, &[(60.0, 250.0, "Text9", "vornsecret", "Code word")]);
    s.widgets[0].extra = "/Ff 8192".into();
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let json = serde_json::to_string(&out.document).unwrap();
    assert!(!md.contains("vornsecret"), "{md}");
    assert!(!json.contains("vornsecret"));
    assert!(md.contains("(hidden)"), "{md}");
}

/// A label under the gap between two boxes of a row, touching one of them by a hairline or
/// standing partly in the gap, names neither (finding 16, probes p17, p17b, p17c).
#[test]
fn a_label_in_the_gap_between_two_boxes_names_neither() {
    for x in [190.0, 196.0, 199.0] {
        let mut s = Sheet::default();
        s.content += &line(60.0, 200.0, 650.0);
        s.content += &line(220.0, 360.0, 650.0);
        s.content += &text(SMALL, x, 642.0, "Zorn");
        s.widgets
            .push(Widget::text("Text1", [60.0, 650.0, 200.0, 664.0], "Arn"));
        s.widgets
            .push(Widget::text("Text2", [220.0, 650.0, 360.0, 664.0], "Bel"));
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        assert!(values_of(&out, "Zorn").is_empty(), "at {x}: {md}");
    }
}

/// A check box before a bold label is a task item: a space follows the box (finding 17).
#[test]
fn a_check_box_before_a_bold_label_keeps_its_space() {
    let mut s = Sheet::default();
    s.content += &bold(BODY, 72.0, 651.0, "Spouse");
    s.widgets.push(check(
        "Check1",
        [60.0, 650.0, 68.0, 658.0],
        Some("Off"),
        Some("Off"),
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(!md.contains("[ ]**"), "{md}");
    assert!(md.contains("[ ] **Spouse**"), "{md}");
}

// The shapes of the second review.

const GRID_VALUES: [[&str; 3]; 3] = [
    ["Arn", "Bel", "Cor"],
    ["Dax", "Eln", "Fop"],
    ["Gur", "Hal", "Ivo"],
];
const GRID_LABELS: [[&str; 3]; 3] = [
    ["Vorname", "Zuname", "Rufe"],
    ["Gasse", "Haus", "Ort"],
    ["Mund", "Fern", "Post"],
];
const GRID_NAMES: [&str; 9] = [
    "Text1", "Text2", "Text3", "Text4", "Text5", "Text6", "Text7", "Text8", "Text9",
];

/// `rows` by `cols` fields `pitch` points apart, each 14 points high on its rule, with its
/// label's baseline `at` points over the rule (under it when negative): live widgets or
/// flattened values.
fn grid(rows: usize, cols: usize, pitch: f32, at: f32, live: bool) -> Sheet {
    let mut s = Sheet::default();
    for r in 0..rows {
        for c in 0..cols {
            let (x0, y) = (60.0 + 110.0 * c as f32, 680.0 - pitch * r as f32);
            s.content += &line(x0, x0 + 100.0, y);
            s.content += &text(SMALL, x0, y + at, GRID_LABELS[r][c]);
            let b = [x0, y, x0 + 100.0, y + 14.0];
            if live {
                s.widgets
                    .push(Widget::text(GRID_NAMES[3 * r + c], b, GRID_VALUES[r][c]));
            } else {
                s.flats.push(Flat::text(b, GRID_VALUES[r][c]));
            }
        }
    }
    s
}

fn grid_reads_right(rows: usize, cols: usize, pitch: f32, at: f32, live: bool) {
    let out = read(&sheets(&[grid(rows, cols, pitch, at, live)]));
    let md = common::markdown(&out);
    for r in 0..rows {
        for c in 0..cols {
            assert!(
                has_pair(&out, GRID_LABELS[r][c], GRID_VALUES[r][c]),
                "pitch {pitch}, at {at}, live {live}: {} {} in {:?}\n{md}",
                GRID_LABELS[r][c],
                GRID_VALUES[r][c],
                pairs(&out)
            );
        }
    }
}

/// A tight form with the labels under the rules: the label under a field stands nearer to
/// the box of the field below than to its own rule, but every label is read with the field
/// over it (re-review R1, probes p03, q1 and q2).
#[test]
fn a_tight_grid_with_labels_under_reads_right() {
    for live in [true, false] {
        grid_reads_right(3, 3, 24.0, -8.0, live);
        grid_reads_right(3, 1, 24.0, -8.0, live);
        grid_reads_right(3, 1, 22.0, -8.0, live);
    }
}

/// The same with the labels over the boxes (re-review R1).
#[test]
fn a_tight_grid_with_labels_over_reads_right() {
    for live in [true, false] {
        grid_reads_right(3, 3, 24.0, 16.0, live);
    }
}

/// A tight stack with a text over the first box and one under the last: no side is
/// supported, so the texts between the boxes label nothing (re-review R1).
#[test]
fn a_page_without_support_leaves_the_labels_empty() {
    let mut s = Sheet::default();
    for (k, v) in ["Arn", "Bel", "Cor"].iter().enumerate() {
        let y = 680.0 - 24.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.widgets
            .push(Widget::text(GRID_NAMES[k], [60.0, y, 300.0, y + 14.0], v));
    }
    s.content += &text(SMALL, 60.0, 696.0, "Vorname");
    s.content += &text(SMALL, 60.0, 672.0, "Zuname");
    s.content += &text(SMALL, 60.0, 648.0, "Rufe");
    s.content += &text(SMALL, 60.0, 624.0, "Gasse");
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(label_of(&out, "Bel"), None, "{:?}\n{md}", pairs(&out));
    assert!(values_of(&out, "Zuname").is_empty(), "{md}");
    assert!(values_of(&out, "Rufe").is_empty(), "{md}");
}

/// Three fields with their labels under them, `title` over the first box.
fn titled(title: String) -> Sheet {
    let mut s = Sheet {
        content: title,
        ..Sheet::default()
    };
    for (k, (v, l)) in [
        ("Quill Lane 4", "Street"),
        ("Vorn", "Town"),
        ("Wexa Mill", "Provider"),
    ]
    .iter()
    .enumerate()
    {
        let y = 680.0 - 40.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.content += &text(SMALL, 60.0, y - 12.0, l);
        s.widgets
            .push(Widget::text(GRID_NAMES[k], [60.0, y, 300.0, y + 14.0], v));
    }
    s
}

/// A title just over the first box, not aligned with it, is no label when the box has its
/// own aligned label on the side the page prints its labels (re-review R2).
#[test]
fn an_unaligned_title_over_the_first_box_is_no_label() {
    let out = read(&sheets(&[titled(text(SMALL, 200.0, 695.6, "Payment"))]));
    let md = common::markdown(&out);
    assert!(
        has_pair(&out, "Street", "Quill Lane 4"),
        "{:?}\n{md}",
        pairs(&out)
    );
    assert!(values_of(&out, "Payment").is_empty(), "{md}");
}

/// A title over two boxes of a row is no label of either (re-review R2).
#[test]
fn a_title_over_two_boxes_is_no_label() {
    let mut s = Sheet {
        content: text(SMALL, 134.0, 695.6, "Payment terms"),
        ..Sheet::default()
    };
    for (k, (x0, x1, v, l)) in [
        (60.0, 170.0, "Quill Lane 4", "Street"),
        (174.0, 290.0, "Vorn", "Town"),
    ]
    .iter()
    .enumerate()
    {
        s.content += &line(*x0, *x1, 680.0);
        s.content += &text(SMALL, *x0, 668.0, l);
        s.widgets
            .push(Widget::text(GRID_NAMES[k], [*x0, 680.0, *x1, 694.0], v));
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert!(
        has_pair(&out, "Street", "Quill Lane 4"),
        "{:?}\n{md}",
        pairs(&out)
    );
    assert!(values_of(&out, "Payment terms").is_empty(), "{md}");
}

/// The title at the start of a row of option boxes names that row, not the text field over
/// it (re-review R3, the shape of the pdf.js buttons file at the body size).
#[test]
fn the_title_of_a_row_of_boxes_is_no_label_of_a_text_field() {
    let mut s = Sheet {
        content: text(BODY, 74.5, 702.0, "Radios"),
        ..Sheet::default()
    };
    s.widgets.push(Widget {
        name: "Field1",
        kind: "Tx",
        value: None,
        rect: [73.3, 713.0, 370.0, 726.0],
        shows: None,
        extra: String::new(),
        da: None,
    });
    for (k, n) in ["Check1", "Check2", "Check3", "Check4"].iter().enumerate() {
        let x = 130.0 + 14.0 * k as f32;
        s.widgets.push(check(
            n,
            [x, 700.0, x + 10.5, 710.5],
            Some("Off"),
            Some("Off"),
        ));
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Field1", "Label").unwrap_or_default(),
        "",
        "{md}"
    );
}

/// A page text just under a box that equals the value of the field, but stands as near to
/// the next field as a label, is not taken as the page's copy of the value: both are kept,
/// with a note (re-review R4, probe q8).
#[test]
fn a_value_equal_to_the_next_label_is_not_swallowed() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 250.0, 650.0);
    s.content += &text(SMALL, 60.0, 666.0, "Town");
    s.content += &text(SMALL, 60.0, 641.0, "Vorn");
    s.content += &line(60.0, 250.0, 620.0);
    s.widgets
        .push(Widget::text("Text1", [60.0, 650.0, 250.0, 664.0], "Vorn"));
    s.widgets.push(Widget::text(
        "Text2",
        [60.0, 620.0, 250.0, 634.0],
        "Wexa Mill",
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(times(&out, "Vorn"), 2, "{md}");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.what.contains("Text1") && l.what.contains("Vorn")),
        "{:#?}",
        out.document.losses
    );
}

// The shapes of the third review.

/// A text field over a row of two check boxes, each with its option name after it: the
/// option names are the check boxes' labels, and none of them also labels the text field
/// (re-review S1, the shape of a question with Yes and No under a field, the names bold as
/// there).
#[test]
fn an_option_name_of_a_check_box_labels_no_text_field() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 300.0, 680.0);
    s.widgets
        .push(Widget::text("Text1", [60.0, 680.0, 300.0, 694.0], "Quill"));
    s.content += &bold(BODY, 71.0, 669.0, "Arnplan");
    s.content += &bold(BODY, 211.0, 669.0, "Belplan");
    s.widgets.push(check(
        "Check1",
        [60.0, 668.0, 68.0, 676.0],
        Some("Off"),
        Some("Off"),
    ));
    s.widgets.push(check(
        "Check2",
        [200.0, 668.0, 208.0, 676.0],
        Some("Off"),
        Some("Off"),
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Check1", "Label").as_deref(),
        Some("Arnplan"),
        "{md}"
    );
    assert_eq!(
        form_cell(&md, "Check2", "Label").as_deref(),
        Some("Belplan"),
        "{md}"
    );
    assert_eq!(
        form_cell(&md, "Text1", "Label").unwrap_or_default(),
        "",
        "{md}"
    );
    assert_eq!(label_of(&out, "Quill"), None, "{md}");
}

/// A check box whose only text beside it holds no letters gets no label in the Form table
/// (re-review S2).
#[test]
fn a_check_box_label_without_letters_is_no_label() {
    let mut s = Sheet::default();
    s.content += &bold(BODY, 50.0, 651.0, "3");
    s.widgets.push(check(
        "Check1",
        [60.0, 650.0, 68.0, 658.0],
        Some("Off"),
        Some("Off"),
    ));
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Check1", "Label").unwrap_or_default(),
        "",
        "{md}"
    );
}

/// Unmarked values on their rules, read as fields, are not also named as a row of fields
/// left as text (re-review S3, probes p08 and q7).
#[test]
fn a_field_read_from_the_drawing_is_not_named_as_not_read() {
    for (pitch, n) in [(30.0, 3), (24.0, 2)] {
        let mut s = Sheet::default();
        for (k, (v, l)) in STACKED.iter().take(n).enumerate() {
            let y = 680.0 - pitch * k as f32;
            s.content += &line(60.0, 300.0, y);
            s.content += &under(60.0, y, l);
            let mut f = Flat::text([60.0, y, 300.0, y + 14.0], v);
            f.stream = f
                .stream
                .trim_start_matches("/Tx BMC ")
                .trim_end_matches(" EMC")
                .to_string();
            s.flats.push(f);
        }
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        for (v, l) in STACKED.iter().take(n) {
            assert!(has_pair(&out, l, v), "pitch {pitch}: {l} {v}\n{md}");
        }
        assert!(
            !out.document
                .losses
                .iter()
                .any(|l| l.what.contains("row of fields")),
            "pitch {pitch}: {:#?}",
            out.document.losses
        );
    }
}

const NAMES: [(&str, &str, &str, &str); 3] = [
    ("Arnplan", "Quill", "Text1", "Check1"),
    ("Belplan", "Vorn", "Text2", "Check2"),
    ("Corplan", "Wexa", "Text3", "Check3"),
];

/// A row of three text fields, each on its rule, and a row of three check boxes, each with
/// its name printed right over it (`under` false: the boxes under the text fields) or right
/// under it (`under`: the boxes over the text fields), the name `near` points from its check
/// box and `far` points from what the page shows of its text field. All at `scale` around a
/// point of the page; the values keep their size.
fn names_by_boxes(scale: f32, under: bool, near: f32, far: f32) -> Sheet {
    let at = |v: f32| 692.0 + (v - 692.0) * scale;
    let ax = |v: f32| 40.0 + (v - 40.0) * scale;
    let size = SMALL * scale;
    let (descent, cap) = (0.2 * size, 0.72 * size);
    let mut s = Sheet::default();
    for (k, (name, value, text_field, check_box)) in NAMES.iter().enumerate() {
        let x = ax(60.0 + 120.0 * k as f32);
        let w = 100.0 * scale;
        let side = 8.0 * scale;
        let bx = x + 30.0 * scale;
        let on = k == 1;
        let state = Some(if on { "Yes" } else { "Off" });
        if under {
            // The box over its name, the text field under the name.
            let top = at(698.0);
            let b = [bx, top - side, bx + side, top];
            let base = b[1] - near - cap;
            s.widgets.push(check(check_box, b, state, state));
            s.content += &text(size, x + 20.0 * scale, base, name);
            // The page shows the text field down to its rule and up to the ink of its value
            // (the value 3.15 over the rule, its cap 0.72 of the value size).
            let ink_top = base - descent - far;
            let rule = ink_top - 3.15 - 0.72 * VALUE;
            s.content += &line(x, x + w, rule);
            s.widgets.push(Widget::text(
                text_field,
                [x, rule, x + w, rule + 14.0],
                value,
            ));
        } else {
            // The text field on its rule, the name under it, the box under the name.
            let rule = at(692.0);
            s.content += &line(x, x + w, rule);
            s.widgets.push(Widget::text(
                text_field,
                [x, rule, x + w, rule + 14.0],
                value,
            ));
            let base = rule - far - cap;
            s.content += &text(size, x + 20.0 * scale, base, name);
            let top = base - descent - near;
            let b = [bx, top - side, bx + side, top];
            s.widgets.push(check(check_box, b, state, state));
        }
    }
    s
}

/// A check box name printed over or under its box, clearly nearer to the box than to a text
/// field, is the check box's label alone: the text field gets no label, and the name is
/// written once (re-review 3 T1, probe t1c: 0.6 points from the box, 7 from the text field).
/// The same with the name under its box and at another scale.
#[test]
fn a_check_box_name_over_or_under_it_labels_no_text_field() {
    for (scale, under) in [(1.0, false), (1.0, true), (1.4, false), (0.8, true)] {
        let s = names_by_boxes(scale, under, 0.6 * scale, 7.0 * scale);
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}, under {under}\n{md}");
        for (name, value, text_field, check_box) in NAMES {
            assert_eq!(
                form_cell(&md, check_box, "Label").as_deref(),
                Some(name),
                "{at}"
            );
            assert_eq!(
                form_cell(&md, text_field, "Label").unwrap_or_default(),
                "",
                "{at}"
            );
            assert_eq!(label_of(&out, value), None, "{at}");
            assert_eq!(times(&out, name), 1, "{at}");
        }
        for (k, state) in [(0, "[ ]"), (1, "[x]"), (2, "[ ]")] {
            assert!(md.contains(&format!("{state} {}", NAMES[k].0)), "{at}");
        }
    }
}

/// The same name clearly nearer to the text field than to the check box is the text field's
/// label: the pair stands, the check box is written alone, and the name once.
#[test]
fn a_check_box_name_nearer_to_a_text_field_is_the_text_fields() {
    for (scale, under) in [(1.0, false), (1.0, true), (1.4, false)] {
        let s = names_by_boxes(scale, under, 7.0 * scale, 0.6 * scale);
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}, under {under}\n{md}");
        for (name, value, text_field, check_box) in NAMES {
            assert_eq!(
                form_cell(&md, check_box, "Label").unwrap_or_default(),
                "",
                "{at}"
            );
            assert_eq!(
                form_cell(&md, text_field, "Label").as_deref(),
                Some(name),
                "{at}"
            );
            assert!(has_pair(&out, name, value), "{at}");
            assert_eq!(times(&out, name), 1, "{at}");
            assert!(!md.contains(&format!("] {name}")), "{at}");
        }
    }
}

/// A check box name as near to its box as to a text field labels neither, and is written
/// once (re-review 3 T1, the tie of probes t1 and t1b).
#[test]
fn a_check_box_name_as_near_to_a_text_field_labels_neither() {
    for (scale, under) in [(1.0, false), (1.0, true), (1.4, false)] {
        let s = names_by_boxes(scale, under, 4.8 * scale, 4.8 * scale);
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}, under {under}\n{md}");
        for (name, value, text_field, check_box) in NAMES {
            assert_eq!(
                form_cell(&md, check_box, "Label").unwrap_or_default(),
                "",
                "{at}"
            );
            assert_eq!(
                form_cell(&md, text_field, "Label").unwrap_or_default(),
                "",
                "{at}"
            );
            assert_eq!(label_of(&out, value), None, "{at}");
            assert_eq!(times(&out, name), 1, "{at}");
            assert!(!md.contains(&format!("] {name}")), "{at}");
        }
    }
}

/// A page with a check box labelled beside it, a check box named over it and a text field
/// labelled under it: each field gets its own label in the Form table, on the tagged page
/// (where no field pass weighs the labels) as on its untagged copy (re-review 3 T2).
#[test]
fn each_field_kind_keeps_its_label_on_a_tagged_page_and_its_untagged_copy() {
    let mut s = Sheet::default();
    s.content += &text(BODY, 72.0, 681.0, "Send by post");
    s.widgets.push(check(
        "Check1",
        [60.0, 680.0, 68.0, 688.0],
        Some("Yes"),
        Some("Yes"),
    ));
    // A name over a box names it in a set of boxes (a lone box with a word over it is not
    // read as named): two boxes, each with its name over it, on a row of their own.
    for (name, x, words) in [("Check2", 200.0, "Pick up"), ("Check3", 260.0, "Drop off")] {
        s.content += &text(BODY, x - 4.0, 661.0, words);
        s.widgets.push(check(
            name,
            [x, 650.0, x + 8.0, 658.0],
            Some("Off"),
            Some("Off"),
        ));
    }
    s.content += &line(60.0, 300.0, 600.0);
    s.content += &under(60.0, 600.0, "Delivery town");
    s.widgets
        .push(Widget::text("Text1", [60.0, 600.0, 300.0, 614.0], "Quill"));
    for tagged in [false, true] {
        let out = read(&sheets_tagged(std::slice::from_ref(&s), tagged));
        let md = common::markdown(&out);
        let at = format!("tagged {tagged}\n{md}");
        assert!(md.contains(&format!("tagged: {tagged}")), "{at}");
        for (field, label) in [
            ("Check1", "Send by post"),
            ("Check2", "Pick up"),
            ("Check3", "Drop off"),
            ("Text1", "Delivery town"),
        ] {
            assert_eq!(
                form_cell(&md, field, "Label").as_deref(),
                Some(label),
                "{field}: {at}"
            );
        }
        assert_eq!(times(&out, "Pick up"), 1, "{at}");
    }
}

/// Names of two lines over a row of three check boxes, as a wage statement sets them, and an
/// empty text field right over the upper lines: the upper line stands about as near to the
/// text field as the name stands to its box, but no field takes it. Each box keeps its whole
/// name, written once, and the text field gets none of it.
#[test]
fn a_far_line_of_a_box_name_that_no_field_takes_stays_with_the_name() {
    let names = [
        ("Check1", ["Wexa", "keeper"]),
        ("Check2", ["Vorn", "tarnel"]),
        ("Check3", ["Tarn-side", "quill pay"]),
    ];
    // Also mirrored: the names under their boxes, the text field under them.
    for (scale, under) in [(1.0f32, false), (1.3, false), (0.9, true)] {
        let size = 5.5 * scale;
        let at = |v: f32| 590.0 + (v - 590.0) * scale;
        // A baseline mirrored about the middle of the boxes keeps the ink's gaps.
        let base = |v: f32| {
            if under {
                at(1168.0 - v) - 0.52 * size
            } else {
                at(v)
            }
        };
        let mut s = Sheet::default();
        for (k, (field, [a, b])) in names.iter().enumerate() {
            let x = 80.0 + 60.0 * scale * k as f32;
            let side = 8.0 * scale;
            s.widgets.push(check(
                field,
                [x, at(580.0), x + side, at(588.0)],
                Some("Off"),
                Some("Off"),
            ));
            let mid = |w: &str| x + side / 2.0 - 1.4 * scale * w.len() as f32;
            s.content += &text(size, mid(a), base(596.5), a);
            s.content += &text(size, mid(b), base(590.5), b);
        }
        let rect = if under {
            [60.0, at(553.5), 300.0, at(565.5)]
        } else {
            [60.0, at(602.5), 300.0, at(614.5)]
        };
        s.widgets.push(Widget {
            name: "Text1",
            kind: "Tx",
            value: None,
            rect,
            shows: None,
            extra: String::new(),
            da: None,
        });
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}, under {under}\n{md}");
        for (field, [a, b]) in names {
            // Under the box, the line next to it is read first.
            let name = if under {
                format!("{b} {a}")
            } else {
                format!("{a} {b}")
            };
            assert!(md.contains(&format!("[ ] {name}")), "{at}");
            assert_eq!(
                form_cell(&md, field, "Label").as_deref(),
                Some(name.as_str()),
                "{at}"
            );
            assert_eq!(times(&out, a), 1, "{at}");
            assert_eq!(times(&out, b), 1, "{at}");
        }
        assert_eq!(
            form_cell(&md, "Text1", "Label").unwrap_or_default(),
            "",
            "{at}"
        );
    }
}

/// A grid of check boxes with row heads and the column heads `Yes` and `No` right over its
/// top row, and a text field 7 points over the column heads: a column head names its column
/// of boxes and labels no text field (the box right under it claims it).
#[test]
fn a_column_head_of_check_boxes_labels_no_text_field() {
    let mut s = Sheet::default();
    s.content += &line(60.0, 300.0, 692.0);
    s.widgets
        .push(Widget::text("Text1", [60.0, 692.0, 300.0, 706.0], "Quill"));
    // The heads' ink tops 7 points under the rule, their ink bottoms 0.6 over the top boxes.
    let base = 692.0 - 7.0 - 0.72 * SMALL;
    s.content += &text(SMALL, 200.0, base, "Yes");
    s.content += &text(SMALL, 240.0, base, "Nope");
    let top = base - 0.2 * SMALL - 0.6;
    for (r, row) in ["Arn tarn", "Bel tarn"].iter().enumerate() {
        let y = top - 8.0 - 14.0 * r as f32;
        s.content += &text(SMALL, 60.0, y + 1.0, row);
        for (c, x) in [201.0, 242.0].iter().enumerate() {
            let name = ["Check1", "Check2", "Check3", "Check4"][2 * r + c];
            s.widgets.push(check(
                name,
                [*x, y, x + 8.0, y + 8.0],
                Some("Off"),
                Some("Off"),
            ));
        }
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Text1", "Label").unwrap_or_default(),
        "",
        "{md}"
    );
    assert_eq!(label_of(&out, "Quill"), None, "{md}");
    for (field, head) in [("Check1", "Yes"), ("Check2", "Nope")] {
        assert_eq!(
            form_cell(&md, field, "Label").as_deref(),
            Some(head),
            "{md}"
        );
    }
}

/// The grid of check boxes of [`a_column_head_of_check_boxes_labels_no_text_field`] with the
/// text field's rule 1 point over the column heads (probe u5d): the text field takes the
/// heads, and the boxes of their columns are written alone, in the text and in the Form table
/// (one text labels one field). Also at another scale.
#[test]
fn a_column_head_a_text_field_takes_names_no_box() {
    for scale in [1.0f32, 1.3] {
        let at = |v: f32| 692.0 + (v - 692.0) * scale;
        let ax = |v: f32| 40.0 + (v - 40.0) * scale;
        let size = SMALL * scale;
        let mut s = Sheet::default();
        for (x, head) in [(200.0, "Yarn"), (240.0, "Norn")] {
            s.content += &text(size, ax(x), at(700.0), head);
        }
        s.content += &line(ax(190.0), ax(280.0), at(706.0));
        s.widgets.push(Widget::text(
            "Text9",
            [ax(190.0), at(706.0), ax(280.0), at(706.0) + 14.0],
            "Zorn",
        ));
        let mut boxes = Vec::new();
        for (r, row) in ["Arnplan", "Belplan", "Corplan"].iter().enumerate() {
            let y = 684.0 - 14.0 * r as f32;
            s.content += &text(size, ax(60.0), at(y + 1.0), row);
            for (c, x) in [200.0, 240.0].iter().enumerate() {
                let name = ["C00", "C01", "C10", "C11", "C20", "C21"][2 * r + c];
                boxes.push(name);
                s.widgets.push(check(
                    name,
                    [ax(*x), at(y), ax(*x) + 8.0 * scale, at(y) + 8.0 * scale],
                    Some("Off"),
                    Some("Off"),
                ));
            }
        }
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}\n{md}");
        for name in boxes {
            assert_eq!(
                form_cell(&md, name, "Label").unwrap_or_default(),
                "",
                "{name}: {at}"
            );
        }
        for head in ["Yarn", "Norn"] {
            assert!(!md.contains(&format!("] {head}")), "{at}");
            assert_eq!(times(&out, head), 1, "{at}");
        }
        assert!(
            ["Yarn", "Norn"].contains(
                &form_cell(&md, "Text9", "Label")
                    .unwrap_or_default()
                    .as_str()
            ),
            "{at}"
        );
    }
}

/// Two squares the page only draws (no form field), each with its name 0.6 points over it,
/// and a text field whose rule stands as near over the first name (probe u4g): the name
/// labels neither, and the square is written alone. With the text field 7 points away, the
/// square keeps its name and the text field gets none. Also at another scale.
#[test]
fn a_drawn_check_box_name_as_near_to_a_text_field_labels_neither() {
    for (scale, far) in [(1.0f32, false), (1.0, true), (1.3, false)] {
        let at = |v: f32| 700.0 + (v - 700.0) * scale;
        let ax = |v: f32| 40.0 + (v - 40.0) * scale;
        let size = SMALL * scale;
        let mut s = Sheet::default();
        for (j, name) in ["Arnplan", "Belplan"].iter().enumerate() {
            let x = ax(60.0 + 100.0 * j as f32);
            let side = 8.0 * scale;
            s.content += &format!("q 0.5 w {x} {} {side} {side} re S Q\n", at(700.0));
            s.content += &text(size, x, at(710.0), name);
        }
        // The name's ink tops 0.56 points under the rule (tie) or 7 points (far).
        let rule = at(710.0) + 0.72 * size + if far { 7.0 * scale } else { 0.56 * scale };
        s.content += &line(ax(55.0), ax(130.0), rule);
        s.widgets.push(Widget::text(
            "T1",
            [ax(55.0), rule, ax(130.0), rule + 14.0],
            "Quill",
        ));
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let at = format!("scale {scale}, far {far}\n{md}");
        assert_eq!(
            form_cell(&md, "T1", "Label").unwrap_or_default(),
            "",
            "{at}"
        );
        assert_eq!(label_of(&out, "Quill"), None, "{at}");
        assert_eq!(times(&out, "Arnplan"), 1, "{at}");
        assert_eq!(times(&out, "Belplan"), 1, "{at}");
        assert!(md.contains("[ ] Belplan"), "{at}");
        assert_eq!(md.contains("[ ] Arnplan"), far, "{at}");
    }
}
