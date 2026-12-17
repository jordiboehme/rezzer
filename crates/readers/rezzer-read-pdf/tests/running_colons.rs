// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Single lines of running text with a colon inside them: the titles of a list of references
//! (a marker line, the title, the address on a line of its own) and a paragraph that opens
//! with a bold run-in label. The page is written as a browser prints a page of
//! documentation, without tags, the body in Helvetica. A colon in one line, with no second
//! line that parts the same way, says nothing of a label and its value. All words are
//! invented.

mod common;

use common::{Builder, helvetica_width, markdown, read, read_engine_pages, region_texts};

/// The size of the body text.
const BODY: f32 = 10.0;
/// The pitch of the lines of a paragraph.
const PITCH: f32 = 14.0;
/// The space between two paragraphs, over the pitch.
const PARA: f32 = 8.0;
/// The left edge of the body.
const LEFT: f32 = 72.0;

/// The paragraph over the bold label, in lines.
const OVER: [&str; 3] = [
    "The service takes the new rows of the event table every few minutes and writes",
    "them to the final table. Each part of the service has a short note that says what",
    "it does, so a reader can change one part without reading the rest of the text.",
];

/// The run-in label and the rest of its line.
const LABEL: &str = "Diagram:";
const AFTER_LABEL: &str = " The architecture can be shown as:";

/// The lines of the diagram, each a paragraph of its own.
const DIAGRAM: [&str; 3] = [
    "Client to Gateway to Worker",
    "Worker to Store and Queue",
    "Queue back to Gateway",
];

/// The paragraph under the diagram.
const UNDER: [&str; 2] = [
    "The worker keeps every row it was given, in the order of their time, and the",
    "gateway answers once the store has them.",
];

/// The references: the marker, the title and the address. Only some titles hold a colon.
pub const REFERENCES: [(&str, &str, &str); 5] = [
    (
        "[7]",
        "Plain Notes on Lorem Services",
        "https://example.org/notes/lorem-services",
    ),
    (
        "[8]",
        "Alpha Beta and Gamma: Delta Practices (2025) - Epsilon Today",
        "https://example.org/epsilon/alpha-beta-gamma",
    ),
    (
        "[9]",
        "A Short Guide to Ipsum Queues",
        "https://example.org/ipsum/queues",
    ),
    (
        "[10]",
        "Zeta-Level Rules in Eta: Step-by-Step Guide | Theta",
        "https://example.org/theta/zeta-level-rules",
    ),
    (
        "[11]",
        "Dolor Store Basics",
        "https://example.org/dolor/store-basics",
    ),
];

/// A literal string of PDF with `(`, `)` and `\` escaped.
fn lit(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// A text object that shows `text` in `font` at `size` at `(x, y)`.
fn show(font: &str, size: f32, x: f32, y: f32, text: &str) -> String {
    format!("BT /{font} {size} Tf {x} {y} Td ({}) Tj ET\n", lit(text))
}

/// The width of `text` in Helvetica Bold at `size`: Helvetica's width and a share more, as
/// the bold face is set a little wider.
fn bold_width(text: &str, size: f32) -> f32 {
    helvetica_width(text, size) * 1.06
}

/// How the page is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// 1 is A4.
    pub scale: f32,
    pub shift: (f32, f32),
    /// Each word is a text object of its own.
    pub words: bool,
    /// The lines of a reference are set as one paragraph (at the pitch of its lines), not
    /// each as a paragraph of its own.
    pub joined: bool,
}

impl Default for Shape {
    fn default() -> Shape {
        Shape {
            scale: 1.0,
            shift: (0.0, 0.0),
            words: false,
            joined: false,
        }
    }
}

/// The page drawn as `shape` says.
pub fn page_with(shape: Shape) -> Vec<u8> {
    let (scale, (dx, dy)) = (shape.scale, shape.shift);
    let at = |x: f32, y: f32| (x * scale + dx, y * scale + dy);
    let size = BODY * scale;
    let mut c = String::new();
    let put = |font: &str, x: f32, y: f32, text: &str, c: &mut String| {
        if shape.words {
            let mut xx = x;
            for word in text.split(' ') {
                if !word.is_empty() {
                    let (px, py) = at(xx, y);
                    *c += &show(font, size, px, py, word);
                }
                let w = if font == "F2" {
                    bold_width(word, BODY)
                } else {
                    helvetica_width(word, BODY)
                };
                xx += w + helvetica_width(" ", BODY);
            }
        } else {
            let (px, py) = at(x, y);
            *c += &show(font, size, px, py, text);
        }
    };
    let mut y = 780.0;
    for line in OVER {
        put("F1", LEFT, y, line, &mut c);
        y -= PITCH;
    }
    y -= PARA;
    put("F2", LEFT, y, LABEL, &mut c);
    put("F1", LEFT + bold_width(LABEL, BODY), y, AFTER_LABEL, &mut c);
    y -= PITCH + PARA;
    for line in DIAGRAM {
        put("F1", LEFT, y, line, &mut c);
        y -= PITCH + PARA;
    }
    for line in UNDER {
        put("F1", LEFT, y, line, &mut c);
        y -= PITCH;
    }
    y -= PARA + 10.0;
    let (hx, hy) = at(LEFT, y);
    c += &show("F2", 14.0 * scale, hx, hy, "References");
    y -= 22.0;
    let inner = if shape.joined { PITCH } else { PITCH + PARA };
    for (marker, title, url) in REFERENCES {
        put("F1", LEFT, y, marker, &mut c);
        y -= inner;
        put("F1", LEFT, y, title, &mut c);
        y -= inner;
        put("F1", LEFT, y, url, &mut c);
        y -= PITCH + PARA;
    }

    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let bold = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>");
    let content = b.stream("", c.as_bytes());
    let (w, h) = (595.0 * scale, 842.0 * scale);
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R >> >> \
         /Contents {content} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The page as a browser prints it.
pub fn page() -> Vec<u8> {
    page_with(Shape::default())
}

/// The regions of the page that hold one of `lines`, as their kind and their texts.
fn regions_of(bytes: &[u8], lines: &[&str]) -> Vec<(&'static str, String)> {
    let (_, pages) = read_engine_pages(bytes);
    let mut found = Vec::new();
    for p in &pages {
        for r in &p.regions.regions {
            let text = region_texts(p, r).concat();
            if lines.iter().any(|l| text.contains(l)) {
                found.push((r.kind.name(), text));
            }
        }
    }
    found
}

/// The Markdown of the page, after the table of the document's properties.
fn page_part(md: &str) -> &str {
    md.split_once(":status[Page 1]")
        .map_or(md, |(_, page)| page)
}

/// The lines of the page with a colon inside them.
fn colon_lines() -> Vec<String> {
    let mut lines: Vec<String> = REFERENCES
        .iter()
        .map(|(_, title, _)| title.to_string())
        .filter(|t| t.contains(": "))
        .collect();
    lines.push(format!("{LABEL}{AFTER_LABEL}"));
    lines
}

#[test]
fn a_title_with_a_colon_in_a_list_of_references_reads_as_a_line() {
    let md = markdown(&read(&page()));
    for (_, title, _) in REFERENCES {
        let line = title.replace('|', "\\|");
        assert!(
            md.lines().any(|l| l.trim_end_matches('\\') == line),
            "the title is not a line of its own:\n{line}\n{md}"
        );
    }
    assert!(
        !page_part(&md).contains("| --- |"),
        "a table on the page:\n{md}"
    );
}

#[test]
fn a_bold_run_in_label_stays_in_its_paragraph() {
    let md = markdown(&read(&page()));
    assert!(
        md.lines()
            .any(|l| l == "**Diagram:** The architecture can be shown as:"),
        "the label is not in its paragraph:\n{md}"
    );
}

#[test]
fn no_line_with_a_colon_is_a_pair_or_a_table() {
    let lines = colon_lines();
    let refs: Vec<&str> = lines.iter().map(|l| l.trim_start()).collect();
    for (kind, text) in regions_of(&page(), &refs) {
        assert!(
            !matches!(kind, "label_value" | "table"),
            "a {kind} region of one line: {text}"
        );
    }
}

/// The read must not move when the page is scaled or shifted, when each word is a text
/// object of its own, or when the lines of a reference are set as one paragraph.
#[test]
fn the_lines_read_the_same_however_the_page_is_drawn() {
    let base = Shape::default();
    let shapes = [
        Shape { scale: 0.5, ..base },
        Shape { scale: 2.0, ..base },
        Shape {
            shift: (-30.0, 45.0),
            ..base
        },
        Shape {
            words: true,
            ..base
        },
        Shape {
            joined: true,
            ..base
        },
        Shape {
            joined: true,
            words: true,
            ..base
        },
    ];
    let lines = colon_lines();
    let refs: Vec<&str> = lines.iter().map(|l| l.trim_start()).collect();
    for shape in shapes {
        let bytes = page_with(shape);
        let md = markdown(&read(&bytes));
        assert!(
            !page_part(&md).contains("| --- |"),
            "{shape:?}: a table:\n{md}"
        );
        assert!(
            md.contains("**Diagram:** The architecture can be shown as:"),
            "{shape:?}: the label is not in its paragraph:\n{md}"
        );
        for (kind, text) in regions_of(&bytes, &refs) {
            assert!(
                !matches!(kind, "label_value" | "table"),
                "{shape:?}: a {kind} region of one line: {text}"
            );
        }
    }
}

/// A page of lines: each its face (`F1` Helvetica, `F2` Helvetica Bold), its place and its
/// text.
fn lines_page(lines: &[(&str, f32, f32, &str)]) -> Vec<u8> {
    let mut c = String::new();
    for &(font, x, y, text) in lines {
        c += &show(font, BODY, x, y, text);
    }
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let bold = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>");
    let content = b.stream("", c.as_bytes());
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
         /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R >> >> \
         /Contents {content} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The head of a delivery note: a block of labels with numbers and dates, the address of
/// the receiver, and far under them one line of a label and a short value of words. The
/// page reads as a form by its other pairs, so that line is a pair too.
fn form_page() -> Vec<u8> {
    lines_page(&[
        ("F2", LEFT, 780.0, "Delivery Note"),
        ("F1", LEFT, 740.0, "Note no: 20481"),
        ("F1", LEFT, 726.0, "Issued on: 03.04.2026"),
        ("F1", LEFT, 712.0, "Parcels: 3"),
        ("F1", LEFT, 650.0, "Lorem Ipsum Trading"),
        ("F1", LEFT, 636.0, "Dolor Street 12"),
        ("F1", LEFT, 622.0, "Amet City"),
        ("F1", LEFT, 560.0, "Carrier: Northwind Freight"),
        ("F1", LEFT, 420.0, "Thank you for your order."),
    ])
}

#[test]
fn a_lone_colon_line_on_a_page_of_pairs_is_a_pair() {
    let found = regions_of(&form_page(), &["Carrier:"]);
    assert!(
        found.iter().any(|(kind, _)| *kind == "label_value"),
        "the line is no pair: {found:?}"
    );
}

/// A line of a label and a value of words a little under and left of the bold name of a
/// bank (the name stands in a column of its own to the right), on a page of running text:
/// it stays text, and it stays a line of its own, never joined to the name over it.
#[test]
fn a_colon_line_that_stays_text_does_not_join_the_line_over_it() {
    let mut lines: Vec<(&str, f32, f32, &str)> = OVER
        .iter()
        .enumerate()
        .map(|(k, t)| ("F1", LEFT, 780.0 - PITCH * k as f32, *t))
        .collect();
    lines.push(("F2", 430.0, 700.0, "Lorem Bank"));
    lines.push(("F1", 286.0, 688.4, "Account: Dolor Ipsum"));
    for (k, t) in UNDER.iter().enumerate() {
        lines.push(("F1", LEFT, 620.0 - PITCH * k as f32, t));
    }
    let md = markdown(&read(&lines_page(&lines)));
    assert!(
        !md.contains("Lorem Bank** Account") && !md.contains("Lorem Bank Account"),
        "the line joins the line over it:\n{md}"
    );
    assert!(
        md.lines()
            .any(|l| l.trim_end_matches('\\') == "Account: Dolor Ipsum"),
        "the line is no line of its own:\n{md}"
    );
}

/// A colon line that goes on the sentence of the line over it joins it: that line ends with no
/// full stop at the measure of its paragraph, which the first line shows too (it ends 9.5
/// points short of the second, within a space and one size), and the colon line opens with a
/// small letter or a capital. The same two lines without the first show no measure and keep
/// the break (no text is lost by it). Under a line that ends its sentence, or under a short
/// name with no end mark, the colon line keeps a line of its own.
#[test]
fn a_colon_line_joins_the_line_over_it_only_to_go_on_its_sentence() {
    let page = |over: &[&'static str], colon: &'static str| {
        let mut lines: Vec<(&str, f32, f32, &str)> = over
            .iter()
            .enumerate()
            .map(|(k, t)| ("F1", LEFT, 780.0 - PITCH * k as f32, *t))
            .collect();
        lines.push(("F1", LEFT, 780.0 - PITCH * over.len() as f32, colon));
        lines.push((
            "F1",
            LEFT,
            680.0,
            "The worker keeps every row in the order of their time.",
        ));
        markdown(&read(&lines_page(&lines)))
    };
    let first = "The worker keeps every row in the order of their time, and it writes";
    let over = "the rows of each day to the store of the gateway and then it writes to";
    assert!((helvetica_width(over, BODY) - helvetica_width(first, BODY)).abs() < 12.5);
    let md = page(&[first, over], "three tables: alpha beta");
    assert!(
        md.contains("then it writes to three tables: alpha beta"),
        "the sentence is cut:\n{md}"
    );
    let md = page(&[first, over], "Tables: Alpha Beta");
    assert!(
        md.contains("then it writes to Tables: Alpha Beta"),
        "the sentence is cut:\n{md}"
    );
    let own_line = |md: &str, line: &str| md.lines().any(|l| l.trim_end_matches('\\') == line);
    let md = page(&[over], "Tables: Alpha Beta");
    assert!(own_line(&md, "Tables: Alpha Beta"), "the line joins:\n{md}");
    let md = page(
        &[
            first,
            "the rows of each day to the store of the gateway and the tables.",
        ],
        "Tables: Alpha Beta",
    );
    assert!(own_line(&md, "Tables: Alpha Beta"), "the line joins:\n{md}");
    let md = page(&["Quill Works"], "Phone: 0400/123-");
    assert!(own_line(&md, "Phone: 0400/123-"), "the line joins:\n{md}");
}
