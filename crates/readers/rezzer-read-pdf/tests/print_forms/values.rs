// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Values of form fields on an order form: a value flattened into the page (a form XObject
//! whose text stands in `/Tx` marked content) or held by a live widget with its appearance,
//! each over or beside the small label the form prints for it. The value stands at its place,
//! paired with its label, and is never a heading.

use super::*;
use common::show;

/// The size of the body text of the pages here.
const BODY: f32 = 7.0;
/// The size of the labels the form prints under its boxes.
const SMALL: f32 = 7.0;
/// The size of the values the fields show.
const VALUE: f32 = 11.0;

/// A widget of the AcroForm.
#[derive(Clone)]
struct Widget {
    /// `/T`.
    name: &'static str,
    /// `/FT`.
    kind: &'static str,
    /// `/V`, written as given (a string in brackets, or a name).
    value: Option<String>,
    rect: [f32; 4],
    /// The normal appearance's content; `None` for a widget without one.
    shows: Option<String>,
    /// More keys of the widget (`/AS /Yes`, `/Ff 4096`, `/Opt [...]`).
    extra: String,
    /// `/DA`; `None` for Helvetica at the value size.
    da: Option<&'static str>,
}

impl Widget {
    /// A text field named `name` at `rect` whose value `value` its appearance shows.
    fn text(name: &'static str, rect: [f32; 4], value: &str) -> Widget {
        Widget {
            name,
            kind: "Tx",
            value: Some(format!("({value})")),
            rect,
            shows: Some(field_text(value, rect[3] - rect[1])),
            extra: String::new(),
            da: None,
        }
    }
}

/// The appearance of a text field of height `h` showing `value` at the value size, as form
/// tools write it.
fn field_text(value: &str, h: f32) -> String {
    let y = ((h - VALUE * 0.7) / 2.0).max(1.0);
    format!("/Tx BMC q BT /Helv {VALUE} Tf 0 g 2 {y} Td ({value}) Tj ET Q EMC")
}

/// A flattened field: a form XObject of `w` by `h` drawn with its lower left corner at
/// `(x, y)`, its content `stream`.
#[derive(Clone)]
struct Flat {
    at: [f32; 4],
    stream: String,
}

impl Flat {
    /// A flattened text field showing `value` in the box `at`.
    fn text(at: [f32; 4], value: &str) -> Flat {
        Flat {
            at,
            stream: field_text(value, at[3] - at[1]),
        }
    }
}

/// One page of the form: a heading, a paragraph of body text, then `content`, the flattened
/// fields `flats`, the widgets `widgets` and the elements `tags`.
#[derive(Clone, Default)]
struct Sheet {
    content: String,
    flats: Vec<Flat>,
    widgets: Vec<Widget>,
    /// Content that a tagged file marks as an element of its own, each with its tag: the
    /// element is a child of the document, after the paragraph of the rest of the page.
    /// Without tags, the content as it is, after the rest.
    tags: Vec<(&'static str, String)>,
}

/// A text object of Helvetica (`/F1`) at `size`.
fn text(size: f32, x: f32, y: f32, words: &str) -> String {
    show("F1", size, x, y, words)
}

/// A label under a box: `words` at the small size, its baseline 8 points under `y`.
fn under(x: f32, y: f32, words: &str) -> String {
    text(SMALL, x, y - 8.0, words)
}

/// A line of underscores drawn as a rule from `x0` to `x1` at `y`, where a value is written.
fn line(x0: f32, x1: f32, y: f32) -> String {
    format!("q 0.5 w {x0} {y} m {x1} {y} l S Q\n")
}

/// The file of `sheets`.
fn sheets(sheets: &[Sheet]) -> Vec<u8> {
    sheets_tagged(sheets, false)
}

/// The file of `sheets`; with `tagged`, a tagged file: the content of each page is one
/// marked content sequence, the paragraph of the page in the tag tree, and each element of
/// [`Sheet::tags`] one more, an element of its own.
fn sheets_tagged(sheets: &[Sheet], tagged: bool) -> Vec<u8> {
    let mut b = common::Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let (root, doc) = if tagged {
        (b.reserve(), b.reserve())
    } else {
        (0, 0)
    };
    let mut paras = Vec::new();
    let f1 =
        b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    let fz = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>");
    let f2 = b.add(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
    );
    let mut kids = Vec::new();
    let mut fields = Vec::new();
    for sheet in sheets {
        let mut content = String::new();
        content += &text(14.0, 60.0, 780.0, "Order of Wexmarn");
        for (k, l) in [
            "Fill in the sheet and send it to the vorn office at the top.",
            "The prices hold for twelve months from the day the sheet comes back.",
            "Each choice binds both sides until the end of the term of the plan.",
        ]
        .iter()
        .enumerate()
        {
            content += &text(BODY, 60.0, 750.0 - 12.0 * k as f32, l);
        }
        content += &sheet.content;
        let mut xobjects = Vec::new();
        for (k, f) in sheet.flats.iter().enumerate() {
            let (w, h) = (f.at[2] - f.at[0], f.at[3] - f.at[1]);
            let x = b.stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] \
                     /Resources << /Font << /Helv {f1} 0 R >> >>"
                ),
                f.stream.as_bytes(),
            );
            xobjects.push(format!("/Fm{k} {x} 0 R"));
            content += &format!("q 1 0 0 1 {} {} cm /Fm{k} Do Q\n", f.at[0], f.at[1]);
        }
        let (marked, parents) = if tagged {
            let n = paras.len();
            let mut marked = format!("/P <</MCID 0>> BDC\n{content}EMC\n");
            for (k, (tag, part)) in sheet.tags.iter().enumerate() {
                marked += &format!("/{tag} <</MCID {}>> BDC\n{part}EMC\n", k + 1);
            }
            (marked, format!("/StructParents {n}"))
        } else {
            for (_, part) in &sheet.tags {
                content += part;
            }
            (content, String::new())
        };
        let stream = b.stream("", marked.as_bytes());
        let page = b.reserve();
        let mut annots = Vec::new();
        for w in &sheet.widgets {
            let [x0, y0, x1, y1] = w.rect;
            let ap = match &w.shows {
                Some(s) => {
                    let x = b.stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 {} {}] \
                             /Resources << /Font << /Helv {f1} 0 R /ZaDb {fz} 0 R >> >>",
                            x1 - x0,
                            y1 - y0
                        ),
                        s.as_bytes(),
                    );
                    if w.kind == "Btn" {
                        format!("/AP << /N << /Yes {x} 0 R /Off {x} 0 R >> >>")
                    } else {
                        format!("/AP << /N {x} 0 R >>")
                    }
                }
                None => String::new(),
            };
            let value = w
                .value
                .as_deref()
                .map(|v| format!("/V {v}"))
                .unwrap_or_default();
            let da =
                w.da.map(str::to_string)
                    .unwrap_or_else(|| format!("/Helv {VALUE} Tf 0 g"));
            let a = b.add(format!(
                "<< /Type /Annot /Subtype /Widget /FT /{} /T ({}) {value} \
                 /Rect [{x0} {y0} {x1} {y1}] /DA ({da}) {ap} {} >>",
                w.kind, w.name, w.extra
            ));
            annots.push(format!("{a} 0 R"));
        }
        fields.extend(annots.iter().cloned());
        b.set(
            page,
            format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
                 /Resources << /Font << /F1 {f1} 0 R /F2 {f2} 0 R /FZ {fz} 0 R >> /XObject << {} >> >> \
                 /Contents {stream} 0 R /Annots [{}] {parents} >>",
                xobjects.join(" "),
                annots.join(" ")
            ),
        );
        if tagged {
            let mut elems = vec![b.add(format!(
                "<< /Type /StructElem /S /P /P {doc} 0 R /Pg {page} 0 R /K 0 >>"
            ))];
            for (k, (tag, _)) in sheet.tags.iter().enumerate() {
                elems.push(b.add(format!(
                    "<< /Type /StructElem /S /{tag} /P {doc} 0 R /Pg {page} 0 R /K {} >>",
                    k + 1
                )));
            }
            paras.push(elems);
        }
        kids.push(format!("{page} 0 R"));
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
        format!(
            "/AcroForm << /Fields [{}] /DA (/Helv 0 Tf 0 g) >>",
            fields.join(" ")
        )
    };
    let marks = if tagged {
        let refs: Vec<String> = paras.iter().flatten().map(|p| format!("{p} 0 R")).collect();
        let nums: Vec<String> = paras
            .iter()
            .enumerate()
            .map(|(n, elems)| {
                let parents: Vec<String> = elems.iter().map(|p| format!("{p} 0 R")).collect();
                format!("{n} [{}]", parents.join(" "))
            })
            .collect();
        b.set(
            doc,
            format!(
                "<< /Type /StructElem /S /Document /P {root} 0 R /K [{}] >>",
                refs.join(" ")
            ),
        );
        b.set(
            root,
            format!(
                "<< /Type /StructTreeRoot /K [{doc} 0 R] /ParentTree << /Nums [{}] >> >>",
                nums.join(" ")
            ),
        );
        format!("/MarkInfo << /Marked true >> /StructTreeRoot {root} 0 R")
    } else {
        String::new()
    };
    b.set(
        catalog,
        format!("<< /Type /Catalog /Pages {tree} 0 R {form} {marks} >>"),
    );
    b.finish(catalog)
}

/// A row of boxes at `y` (their lower edge), each `(x0, x1, value, label)`: the value
/// flattened into the box, the label under it.
fn flat_row(y: f32, boxes: &[(f32, f32, &str, &str)]) -> Sheet {
    let mut s = Sheet::default();
    for &(x0, x1, value, label) in boxes {
        s.content += &line(x0, x1, y);
        s.content += &under(x0, y, label);
        s.flats.push(Flat::text([x0, y, x1, y + 14.0], value));
    }
    s
}

/// A row of boxes at `y` as [`flat_row`], each a live text widget named `name` instead.
fn live_row(y: f32, boxes: &[(f32, f32, &'static str, &str, &str)]) -> Sheet {
    let mut s = Sheet::default();
    for &(x0, x1, name, value, label) in boxes {
        s.content += &line(x0, x1, y);
        s.content += &under(x0, y, label);
        s.widgets
            .push(Widget::text(name, [x0, y, x1, y + 14.0], value));
    }
    s
}

#[test]
#[ignore = "a trace, run by hand"]
fn trace_field_values() {
    let flat = flat_row(
        650.0,
        &[
            (60.0, 250.0, "Quill Lane 4", "Street"),
            (300.0, 500.0, "Vorn", "Town"),
        ],
    );
    let live = live_row(
        650.0,
        &[
            (60.0, 250.0, "Text9", "Wexa Mill", "Provider"),
            (300.0, 500.0, "email", "a@vorn.example", "Mail"),
        ],
    );
    let mut stacked = Sheet::default();
    for (k, (v, l)) in [
        ("Quill Lane 4", "Street"),
        ("Vorn", "Town"),
        ("Wexa Mill", "Provider"),
    ]
    .iter()
    .enumerate()
    {
        let y = 680.0 - 30.0 * k as f32;
        let one = flat_row(y, &[(60.0, 300.0, v, l)]);
        stacked.content += &one.content;
        stacked.flats.extend(one.flats);
    }
    stacked.content += &text(
        BODY,
        60.0,
        560.0,
        "The sheet goes back to the vorn office within two weeks of the day.",
    );
    for s in [stacked, flat, live] {
        let out = read(&sheets(&[s]));
        println!("{}", common::markdown(&out));
    }
}

/// Every block of `blocks`, the blocks inside sections, quotes, callouts and list items too.
fn flat(blocks: &[Block]) -> Vec<&Block> {
    let mut out = Vec::new();
    for b in blocks {
        out.push(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => out.extend(flat(blocks)),
            Block::List { items, .. } => {
                for item in items {
                    out.extend(flat(item));
                }
            }
            _ => {}
        }
    }
    out
}

/// The label and value pairs of the read: the rows of its tables of two columns without a
/// header row.
fn pairs(out: &ReadOutcome) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for b in flat(&out.document.body) {
        if let Block::Table {
            rows,
            header_rows: 0,
            ..
        } = b
        {
            for r in rows {
                if let [l, v] = r.as_slice() {
                    found.push((plain_text(&l.inlines), plain_text(&v.inlines)));
                }
            }
        }
    }
    found
}

/// The texts of the headings of the read.
fn headings(out: &ReadOutcome) -> Vec<String> {
    flat(&out.document.body)
        .into_iter()
        .filter_map(|b| match b {
            Block::Heading { inlines, .. } => Some(plain_text(inlines)),
            _ => None,
        })
        .collect()
}

/// How often `needle` stands in the body text of the read.
fn times(out: &ReadOutcome, needle: &str) -> usize {
    common::body_text(&out.document.body)
        .matches(needle)
        .count()
}

/// The cells of the row of field `name` in the Form table of the Markdown, and the header
/// row of that table.
fn form_row(md: &str, name: &str) -> (Vec<String>, Vec<String>) {
    let cells = |l: &str| -> Vec<String> {
        l.trim()
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().to_string())
            .collect()
    };
    let at = md.find("### Form").expect("a Form table");
    let lines: Vec<&str> = md[at..].lines().filter(|l| l.starts_with('|')).collect();
    let head = cells(lines[0]);
    let row = lines
        .iter()
        .map(|l| cells(l))
        .find(|c| c.first().is_some_and(|f| f == name))
        .unwrap_or_else(|| panic!("no row {name}: {md}"));
    (head, row)
}

/// The cell of the column `column` of the field `name` in the Form table, `None` when the
/// table has no such column.
fn form_cell(md: &str, name: &str, column: &str) -> Option<String> {
    let (head, row) = form_row(md, name);
    let k = head.iter().position(|h| h == column)?;
    row.get(k).cloned()
}

/// Three flattened fields one under the other, each value on its line with its label under
/// it, then a line of body text.
fn stacked(fields: &[(&str, &str)]) -> Sheet {
    let mut s = Sheet::default();
    for (k, (v, l)) in fields.iter().enumerate() {
        let one = flat_row(680.0 - 30.0 * k as f32, &[(60.0, 300.0, v, l)]);
        s.content += &one.content;
        s.flats.extend(one.flats);
    }
    s.content += &text(
        BODY,
        60.0,
        560.0,
        "The sheet goes back to the vorn office within two weeks of the day.",
    );
    s
}

const STACKED: [(&str, &str); 3] = [
    ("Quill Lane 4", "Street"),
    ("Vorn", "Town"),
    ("Wexa Mill", "Provider"),
];

/// The value of a flattened field, 11 points over its 7 point label on a page of 7 point
/// text, is a value paired with its label, never a heading.
#[test]
fn a_flattened_value_over_its_label_is_a_pair_not_a_heading() {
    let out = read(&sheets(&[stacked(&STACKED)]));
    let md = common::markdown(&out);
    let found = pairs(&out);
    for (v, l) in STACKED {
        assert!(
            found.contains(&(l.into(), v.into())),
            "{l}: {v} in {found:?}\n{md}"
        );
        assert!(!headings(&out).iter().any(|h| h.contains(v)), "{md}");
        assert_eq!(times(&out, v), 1, "{md}");
    }
}

/// The value of a live text widget, which the page content does not print, stands in the
/// page text at its box, paired with the label printed under the box.
#[test]
fn a_live_widget_value_stands_in_the_page_text_at_its_box() {
    let s = live_row(
        650.0,
        &[
            (60.0, 250.0, "Text9", "Wexa Mill", "Provider"),
            (300.0, 500.0, "email", "a@vorn.example", "Mail"),
        ],
    );
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let found = pairs(&out);
    assert!(
        found.contains(&("Provider".into(), "Wexa Mill".into())),
        "{found:?}\n{md}"
    );
    assert!(
        found.contains(&("Mail".into(), "a@vorn.example".into())),
        "{found:?}\n{md}"
    );
    // The value stands where its box is: after the body text, not after the form.
    let body = common::body_text(&out.document.body);
    in_order(&body, &["binds both sides", "Wexa Mill"]).unwrap_or_else(|e| panic!("{e}\n{md}"));
}

/// A value that the page content prints in the widget's box and the widget holds too is
/// written once; a value the page prints otherwise than the widget holds is kept both ways,
/// and a note names the field.
#[test]
fn a_value_shown_by_page_and_widget_is_written_once() {
    let printed = |shown: &str| {
        let mut s = live_row(650.0, &[(60.0, 250.0, "Text9", "Wexa Mill", "Provider")]);
        s.content += &format!(
            "q 1 0 0 1 60 650 cm {} Q\n",
            field_text(shown, 14.0).replace("/Helv", "/F1")
        );
        read(&sheets(&[s]))
    };
    let out = printed("Wexa Mill");
    let md = common::markdown(&out);
    assert_eq!(times(&out, "Wexa Mill"), 1, "{md}");
    assert!(
        pairs(&out).contains(&("Provider".into(), "Wexa Mill".into())),
        "{md}"
    );
    let out = printed("Wexa Mall");
    let md = common::markdown(&out);
    assert_eq!(times(&out, "Wexa Mill"), 1, "{md}");
    assert_eq!(times(&out, "Wexa Mall"), 1, "{md}");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Uncertain && l.what.contains("Text9")),
        "{:#?}",
        out.document.losses
    );
}

/// The Form table names each field by the label printed for its widget: a field with a
/// running name and one with a name that says something both keep their name and get the
/// label.
#[test]
fn the_form_table_names_a_field_by_its_printed_label() {
    let s = live_row(
        650.0,
        &[
            (60.0, 250.0, "Text9", "Wexa Mill", "Provider"),
            (300.0, 500.0, "email", "a@vorn.example", "Mail"),
        ],
    );
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    assert_eq!(
        form_cell(&md, "Text9", "Label").as_deref(),
        Some("Provider"),
        "{md}"
    );
    assert_eq!(
        form_cell(&md, "email", "Label").as_deref(),
        Some("Mail"),
        "{md}"
    );
    assert_eq!(form_cell(&md, "email", "Field").as_deref(), Some("email"));
}

/// A text that stands as near under one box as over the next names neither: the label stays
/// empty, in the text and in the Form table, and the value is still no heading.
#[test]
fn an_unclear_label_stays_empty() {
    let mut s = Sheet::default();
    // Two boxes one over the other, the label line right between them.
    s.widgets.push(Widget::text(
        "Text1",
        [60.0, 670.0, 300.0, 684.0],
        "Quill Lane 4",
    ));
    s.widgets
        .push(Widget::text("Text2", [60.0, 646.0, 300.0, 660.0], "Vorn"));
    s.content += &text(SMALL, 60.0, 662.5, "Street");
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    for (_, v) in pairs(&out) {
        assert!(v != "Quill Lane 4" && v != "Vorn", "{md}");
    }
    assert_eq!(times(&out, "Quill Lane 4"), 1, "{md}");
    assert_eq!(times(&out, "Vorn"), 1, "{md}");
    assert!(!headings(&out).iter().any(|h| h.contains("Quill")), "{md}");
    for name in ["Text1", "Text2"] {
        assert_eq!(
            form_cell(&md, name, "Label").unwrap_or_default(),
            "",
            "{md}"
        );
    }
}

/// Labels set over their boxes read the same: each value pairs with the label over it.
#[test]
fn a_label_over_its_box_pairs() {
    let mut s = Sheet::default();
    for (k, (v, l)) in STACKED.iter().enumerate() {
        let y = 680.0 - 30.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.content += &text(SMALL, 60.0, y + 16.0, l);
        s.flats.push(Flat::text([60.0, y, 300.0, y + 14.0], v));
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let found = pairs(&out);
    for (v, l) in STACKED {
        assert!(
            found.contains(&(l.into(), v.into())),
            "{l}: {v} in {found:?}\n{md}"
        );
    }
}

/// A label left of its box on its baseline pairs with the value in the box.
#[test]
fn a_label_left_of_its_box_pairs() {
    let mut s = Sheet::default();
    for (k, (v, l)) in STACKED.iter().enumerate() {
        let y = 680.0 - 24.0 * k as f32;
        s.content += &text(SMALL, 60.0, y + 3.15, &format!("{l}:"));
        s.content += &line(120.0, 360.0, y);
        s.flats.push(Flat::text([120.0, y, 360.0, y + 14.0], v));
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let found = pairs(&out);
    for (v, l) in STACKED {
        assert!(
            found.contains(&(format!("{l}:"), v.into())),
            "{l}: {v} in {found:?}\n{md}"
        );
    }
}

/// Two and three fields in one row, each label under its own box.
#[test]
fn fields_side_by_side_pair_each_with_its_own_label() {
    let two = flat_row(
        650.0,
        &[
            (60.0, 250.0, "Quill Lane 4", "Street"),
            (300.0, 500.0, "Vorn", "Town"),
        ],
    );
    let three = flat_row(
        650.0,
        &[
            (60.0, 200.0, "Quill Lane 4", "Street"),
            (220.0, 330.0, "Vorn", "Town"),
            (350.0, 520.0, "Wexa Mill", "Provider"),
        ],
    );
    for (s, want) in [(two, &STACKED[..2]), (three, &STACKED[..])] {
        let out = read(&sheets(&[s]));
        let md = common::markdown(&out);
        let found = pairs(&out);
        for (v, l) in want {
            assert!(
                found.contains(&((*l).into(), (*v).into())),
                "{l}: {v} in {found:?}\n{md}"
            );
        }
    }
}

/// A value printed in the page content on a field's line, with no `/Tx` marking and no
/// widget, is no known field: it is left as the page reads it, once.
#[test]
fn a_value_without_field_marking_is_left_as_it_reads() {
    let mut s = Sheet::default();
    for (k, (v, l)) in STACKED.iter().enumerate() {
        let y = 680.0 - 30.0 * k as f32;
        s.content += &line(60.0, 300.0, y);
        s.content += &under(60.0, y, l);
        s.content += &text(VALUE, 62.0, y + 3.15, v);
    }
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    for (v, _) in STACKED {
        assert_eq!(times(&out, v), 1, "{md}");
    }
}

/// A combo box, a text widget without an appearance and a multi-line text widget each write
/// their value at their box, paired with their label; a check box widget writes its state.
#[test]
fn other_widgets_write_their_value_at_their_box() {
    let mut s = Sheet::default();
    let at = |k: usize| 690.0 - 34.0 * k as f32;
    let mut combo = Widget::text("Dropdown2", [60.0, at(0), 300.0, at(0) + 14.0], "Wexa");
    combo.kind = "Ch";
    combo.extra = "/Ff 131072 /Opt [(Wexa) (Vorn)]".into();
    let mut bare = Widget::text("Text3", [60.0, at(1), 300.0, at(1) + 14.0], "Quill Lane 4");
    bare.shows = None;
    let mut multi = Widget::text("Text4", [60.0, at(2) - 14.0, 300.0, at(2) + 14.0], "x");
    multi.value = Some("(First vorn line\\rSecond vorn line)".into());
    multi.shows = Some(
        "/Tx BMC q BT /Helv 11 Tf 2 16 Td (First vorn line) Tj 0 -13 Td (Second vorn line) \
         Tj ET Q EMC"
            .into(),
    );
    multi.extra = "/Ff 4096".into();
    for (w, l) in [(combo, "Plan"), (bare, "Street"), (multi, "Note")] {
        s.content += &line(w.rect[0], w.rect[2], w.rect[1]);
        s.content += &under(w.rect[0], w.rect[1], l);
        s.widgets.push(w);
    }
    let y = at(3);
    s.widgets.push(Widget {
        name: "Check5",
        kind: "Btn",
        value: Some("/Yes".into()),
        rect: [60.0, y, 68.0, y + 8.0],
        shows: Some("q 0 g BT /ZaDb 8 Tf 1 1 Td (4) Tj ET Q".into()),
        extra: "/AS /Yes".into(),
        da: None,
    });
    s.content += &text(BODY, 72.0, y + 1.0, "Send the plan by post");
    let out = read(&sheets(&[s]));
    let md = common::markdown(&out);
    let found = pairs(&out);
    for (l, v) in [("Plan", "Wexa"), ("Street", "Quill Lane 4")] {
        assert!(
            found.contains(&(l.into(), v.into())),
            "{l}: {v} in {found:?}\n{md}"
        );
    }
    assert!(
        found.iter().any(|(l, v)| l == "Note"
            && v.contains("First vorn line")
            && v.contains("Second vorn line")),
        "{found:?}\n{md}"
    );
    assert!(md.contains("[x] Send the plan by post"), "{md}");
}

mod raised;
mod review;
mod tagged;
