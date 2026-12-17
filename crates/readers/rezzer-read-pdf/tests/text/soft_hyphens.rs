// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Soft hyphens (U+00AD) in the text of a page. A file marks a place where a word may be
//! broken with a soft hyphen: at a line end, where the word goes on in the next line, or inside
//! a line. The reader never writes one: a word broken at a line end joins in its next line when
//! that line goes on with a small letter; a soft hyphen before a capital or a digit is dropped
//! and the space kept (a compound broken at its joint stays two words); a soft hyphen drawn
//! with ink inside a line is a hyphen the page shows.

use super::common::{self, Builder, all_text, markdown};
use rezzer_model::ReadOutcome;

/// A piece of a line of a generated page.
#[derive(Clone, Copy, Debug)]
enum Seg<'a> {
    /// Text in Helvetica.
    T(&'a str),
    /// Text in Helvetica-Bold.
    B(&'a str),
    /// A hyphen glyph read as U+002D.
    Hard,
    /// A hyphen glyph drawn with its advance, read as U+00AD (the font's ToUnicode says so).
    Drawn,
    /// A glyph read as U+00AD with no advance: it takes no room on the line.
    Zero,
    /// A hyphen glyph read as U+002D in a span of its own whose ActualText is U+00AD: in a
    /// tagged file the structure element says so, in an untagged one the marked content.
    Actual,
    /// A glyph with no advance in a span of its own whose ActualText is U+00AD.
    ZeroActual,
    /// Text drawn as the first and read as the second (an ActualText span in the content).
    Says(&'a str, &'a str),
    /// The pen moved on by this many sizes, with nothing drawn.
    Gap(f32),
}

/// A paragraph of a generated page: where its first baseline starts and its lines.
#[derive(Clone)]
struct Para<'a> {
    x: f32,
    y: f32,
    lines: Vec<Vec<Seg<'a>>>,
}

/// How a generated file is made: the size of its text, a scale and a shift of the whole
/// page, a jitter of each line's start (up to `jitter` sizes across and up, the same for every
/// read), and whether it is tagged (one `P` element for each paragraph).
#[derive(Clone, Copy)]
struct Make {
    size: f32,
    scale: f32,
    dx: f32,
    dy: f32,
    jitter: f32,
    tagged: bool,
}

const PLAIN: Make = Make {
    size: 11.0,
    scale: 1.0,
    dx: 0.0,
    dy: 0.0,
    jitter: 0.0,
    tagged: false,
};

/// A fixed step of -1 to 1 for the jitter of line `k` of paragraph `j`, axis `axis`.
fn wobble(j: usize, k: usize, axis: usize) -> f32 {
    ((j * 7 + k * 3 + axis * 5) % 5) as f32 / 2.0 - 1.0
}

/// The CMap of the text fonts: the printable ASCII codes as themselves, code 0xAD as the soft
/// hyphen.
fn cmap() -> Vec<u8> {
    let mut chars: Vec<String> = (0x20u8..=0x7e)
        .map(|c| format!("<{c:02X}> <{:04X}>", u32::from(c)))
        .collect();
    chars.push("<AD> <00AD>".to_string());
    let mut body = String::new();
    for chunk in chars.chunks(90) {
        body += &format!(
            "{} beginbfchar\n{}\nendbfchar\n",
            chunk.len(),
            chunk.join("\n")
        );
    }
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def \
         1 begincodespacerange <00> <FF> endcodespacerange\n{body}endcmap CMapName \
         currentdict /CMap defineresource pop end end\n"
    )
    .into_bytes()
}

/// A PDF string of `s` (ASCII only), escaped.
fn lit(s: &str) -> String {
    let mut out = String::from("(");
    for c in s.chars() {
        assert!(c.is_ascii(), "{c:?} in a test string");
        if matches!(c, '(' | ')' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(')');
    out
}

/// A file of `pages`, each a list of paragraphs, made as `m` says. The lines of a paragraph
/// stand `1.25` sizes apart.
fn file(pages: &[Vec<Para<'_>>], m: Make) -> Vec<u8> {
    file_with(pages, m, &[], 0)
}

/// [`file`] with `drawn[n]` drawn on page `n` too (rules, as they are given). With `cols` more
/// than 0 the paragraphs of a page are the cells of a table of `cols` columns, row by row: in a
/// tagged file a `Table` of `TR` rows of `TD` cells.
fn file_with(pages: &[Vec<Para<'_>>], m: Make, drawn: &[String], cols: usize) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let cm = cmap();
    let cmap = b.stream("", &cm);
    let font = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding \
         /ToUnicode {cmap} 0 R >>"
    ));
    let bold = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding \
         /ToUnicode {cmap} 0 R >>"
    ));
    let zero = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QuillMarks /Encoding /WinAnsiEncoding \
         /FirstChar 173 /LastChar 173 /Widths [0] /ToUnicode {cmap} 0 R >>"
    ));
    let root = if m.tagged { Some(b.reserve()) } else { None };
    let doc = if m.tagged { Some(b.reserve()) } else { None };
    let refs = |ids: &[u32]| -> String { ids.iter().map(|r| format!("{r} 0 R ")).collect() };
    let mut kids = Vec::new();
    let mut paras = Vec::new();
    let mut nums = String::new();
    let size = m.size * m.scale;
    for (n, page) in pages.iter().enumerate() {
        let kid = b.reserve();
        let mut c = String::new();
        let mut mcid = 0u32;
        let mut page_elems: Vec<u32> = Vec::new();
        let table = (m.tagged && cols > 0).then(|| b.reserve());
        let mut rows: Vec<(u32, Vec<u32>)> = Vec::new();
        for (j, para) in page.iter().enumerate() {
            let elem = if m.tagged { Some(b.reserve()) } else { None };
            if let (Some(_), Some(e)) = (table, elem) {
                if j % cols == 0 {
                    rows.push((b.reserve(), Vec::new()));
                }
                rows.last_mut().unwrap().1.push(e);
            }
            let mut kids_of_para: Vec<String> = Vec::new();
            for (k, line) in para.lines.iter().enumerate() {
                let x = (para.x + m.jitter * m.size * wobble(j, k, 0)) * m.scale + m.dx;
                let y = (para.y - 1.25 * m.size * k as f32 + m.jitter * m.size * wobble(j, k, 1))
                    * m.scale
                    + m.dy;
                c += &format!("BT /F1 {size} Tf {x} {y} Td\n");
                for seg in line {
                    let (show, actual) = match *seg {
                        Seg::T(t) => (format!("{} Tj", lit(t)), None),
                        Seg::B(t) => (format!("/F2 {size} Tf {} Tj /F1 {size} Tf", lit(t)), None),
                        Seg::Hard => ("(-) Tj".to_string(), None),
                        Seg::Gap(em) => (format!("[{}] TJ", -1000.0 * em), None),
                        Seg::Drawn => ("<AD> Tj".to_string(), None),
                        Seg::Zero => (format!("/F3 {size} Tf <AD> Tj /F1 {size} Tf"), None),
                        Seg::ZeroActual => (
                            format!("/F3 {size} Tf <AD> Tj /F1 {size} Tf"),
                            Some("<FEFF00AD>".to_string()),
                        ),
                        Seg::Actual => ("(-) Tj".to_string(), Some("<FEFF00AD>".to_string())),
                        Seg::Says(shown, says) => {
                            let hex: String =
                                says.encode_utf16().map(|u| format!("{u:04X}")).collect();
                            (format!("{} Tj", lit(shown)), Some(format!("<FEFF{hex}>")))
                        }
                    };
                    match (m.tagged, actual) {
                        (true, actual) => {
                            // Text of its own marked content; a soft hyphen span is a `Span`
                            // element with the ActualText inside the paragraph.
                            c += &format!("/Span <</MCID {mcid}>> BDC {show} EMC\n");
                            match actual {
                                Some(a) => {
                                    let span = b.add(format!(
                                        "<< /Type /StructElem /S /Span /P {} 0 R /Pg {kid} 0 R \
                                         /ActualText {a} /K {mcid} >>",
                                        elem.unwrap()
                                    ));
                                    kids_of_para.push(format!("{span} 0 R"));
                                    page_elems.push(span);
                                }
                                None => {
                                    kids_of_para.push(mcid.to_string());
                                    page_elems.push(elem.unwrap());
                                }
                            }
                            mcid += 1;
                        }
                        (false, Some(a)) => {
                            c += &format!("/Span <</ActualText {a}>> BDC {show} EMC\n");
                        }
                        (false, None) => {
                            c += &show;
                            c.push('\n');
                        }
                    }
                }
                c += "ET\n";
            }
            if let Some(e) = elem {
                let (role, parent) = match rows.last() {
                    Some((tr, _)) if table.is_some() => ("TD", *tr),
                    _ => ("P", doc.unwrap()),
                };
                b.set(
                    e,
                    format!(
                        "<< /Type /StructElem /S /{role} /P {parent} 0 R /Pg {kid} 0 R /K [{}] >>",
                        kids_of_para.join(" ")
                    ),
                );
                if table.is_none() {
                    paras.push(e);
                }
            }
        }
        if let Some(t) = table {
            for (tr, cells) in &rows {
                b.set(
                    *tr,
                    format!(
                        "<< /Type /StructElem /S /TR /P {t} 0 R /K [{}] >>",
                        refs(cells)
                    ),
                );
            }
            let trs: Vec<u32> = rows.iter().map(|r| r.0).collect();
            b.set(
                t,
                format!(
                    "<< /Type /StructElem /S /Table /P {} 0 R /K [{}] >>",
                    doc.unwrap(),
                    refs(&trs)
                ),
            );
            paras.push(t);
        }
        if let Some(d) = drawn.get(n) {
            c += d;
        }
        let cs = b.stream("", c.as_bytes());
        let parents = if m.tagged {
            format!("/StructParents {n}")
        } else {
            String::new()
        };
        b.set(
            kid,
            format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {} {}] {parents} \
                 /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R /F3 {zero} 0 R >> >> \
                 /Contents {cs} 0 R >>",
                595.0 * m.scale + m.dx.max(0.0),
                842.0 * m.scale + m.dy.max(0.0)
            ),
        );
        nums += &format!("{n} [{}] ", refs(&page_elems));
        kids.push(kid);
    }
    if let (Some(root), Some(doc)) = (root, doc) {
        b.set(
            doc,
            format!(
                "<< /Type /StructElem /S /Document /P {root} 0 R /K [{}] >>",
                refs(&paras)
            ),
        );
        b.set(
            root,
            format!("<< /Type /StructTreeRoot /K {doc} 0 R /ParentTree << /Nums [{nums}] >> >>"),
        );
    }
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            refs(&kids),
            kids.len()
        ),
    );
    let tags = match root {
        Some(r) => format!("/MarkInfo << /Marked true >> /StructTreeRoot {r} 0 R"),
        None => String::new(),
    };
    b.set(
        catalog,
        format!("<< /Type /Catalog /Pages {tree} 0 R {tags} >>"),
    );
    b.finish(catalog)
}

fn read(bytes: &[u8]) -> ReadOutcome {
    common::read(bytes)
}

/// A paragraph of four lines at the left margin whose second line is `line`: prose around
/// it, so the block reads as one paragraph.
fn prose<'a>(first: Vec<Seg<'a>>, second: Vec<Seg<'a>>) -> Vec<Para<'a>> {
    vec![Para {
        x: 72.0,
        y: 700.0,
        lines: vec![
            vec![Seg::T(
                "The tally of the day was kept in the big book by the",
            )],
            first,
            second,
            vec![Seg::T("and the book went back on its shelf at night.")],
        ],
    }]
}

/// The two lines a word is broken over, in an English-like and a German-like sentence: the
/// first line up to the word part, the line after it from the rest, and the whole word.
const WORDS: [(&str, &str, &str); 2] = [
    (
        "clerk who wrote with a quil",
        "ling pen in blue ink",
        "quilling pen",
    ),
    (
        "Schreiber mit der Quillbrand",
        "werkerei im Hof und mit Tinte",
        "Quillbrandwerkerei im",
    ),
];

/// Every soft hyphen of a read, in its Markdown and its model: none is written.
/// The soft hyphens written in the Markdown and the JSON of `out`, with the reader's own mark
/// of an unsure one (U+FDE8), which must never leave the reader either.
fn soft_hyphens_in(out: &ReadOutcome) -> usize {
    let json = serde_json::to_string(&out.document).expect("json");
    let marks = ['\u{AD}', '\u{FDE8}'];
    markdown(out).matches(marks).count() + json.matches(marks).count()
}

/// Reads `bytes` and checks that no soft hyphen is written; the text of the body.
fn text_of(bytes: &[u8]) -> String {
    let out = read(bytes);
    assert_eq!(soft_hyphens_in(&out), 0, "{}", markdown(&out));
    all_text(&out)
}

/// Checks that the read of `bytes` holds `want` (and no soft hyphen).
#[track_caller]
fn has(bytes: &[u8], want: &str) {
    let t = text_of(bytes);
    assert!(t.contains(want), "no {want:?} in {t:?}");
}

/// The scales and shifts of the whole page every case is read at: the read stays the same.
fn makes(tagged: bool) -> [Make; 5] {
    let m = Make { tagged, ..PLAIN };
    [
        m,
        Make { scale: 0.5, ..m },
        Make { scale: 2.0, ..m },
        Make {
            dx: 37.0,
            dy: -55.0,
            ..m
        },
        // A twentieth of a size: lines a little off their place, as a producer that rounds
        // positions puts them.
        Make { jitter: 0.05, ..m },
    ]
}

#[test]
fn a_soft_hyphen_at_a_line_end_joins_the_word() {
    use Seg::*;
    for (first, rest, word) in WORDS {
        // The soft hyphen drawn as a hyphen, with no advance, as the ActualText of a drawn
        // hyphen (of the marked content, or of a span element of the tags).
        for (kind, tagged) in [
            (Drawn, false),
            (Zero, false),
            (Actual, false),
            (Actual, true),
            (Drawn, true),
        ] {
            for m in makes(tagged) {
                let t = text_of(&file(&[prose(vec![T(first), kind], vec![T(rest)])], m));
                assert!(t.contains(word), "{kind:?} {}: {t}", m.scale);
            }
        }
        // The word part cut into runs of two styles, the soft hyphen in a third.
        let (head, tail) = first.split_at(first.len() - 3);
        let split = prose(vec![T(head), B(tail), Drawn], vec![B("x"), T(rest)]);
        let t = text_of(&file(&[split], PLAIN));
        let joined = format!("{}x{}", tail, &rest[..4]);
        assert!(t.contains(&joined), "{t}");
    }
}

#[test]
fn a_soft_hyphen_and_space_inside_a_line_join_the_word() {
    use Seg::*;
    // A file that says the soft hyphen and a space after it inside a line (an ActualText of
    // the drawn word, of the marked content or of a span element), or draws a soft hyphen
    // with no advance and a space after it.
    for tagged in [false, true] {
        for m in makes(tagged) {
            let says = prose(
                vec![
                    T("clerk who wrote with a "),
                    Says("quilling", "quil\u{AD} ling"),
                    T(" pen"),
                ],
                vec![T("of brass in blue ink")],
            );
            has(&file(&[says], m), "a quilling pen");
            let german = prose(
                vec![
                    T("Schreiber mit "),
                    Says("Quillbrandwerk", "Quillbrand\u{AD} werk"),
                    T(" und"),
                ],
                vec![T("Tinte im Hof")],
            );
            has(&file(&[german], m), "mit Quillbrandwerk und");
        }
    }
    for m in makes(false) {
        let zero = prose(
            vec![T("clerk who wrote with a quil"), Zero, T(" ling pen")],
            vec![T("of brass in blue ink")],
        );
        has(&file(&[zero], m), "a quilling pen");
    }
    // A span whose ActualText is a soft hyphen over a glyph with no advance: the page draws
    // no hyphen, so none is written.
    for tagged in [false, true] {
        for m in makes(tagged) {
            let zero = prose(
                vec![T("clerk who wrote with a quil"), ZeroActual, T(" ling pen")],
                vec![T("of brass in blue ink")],
            );
            let t = text_of(&file(&[zero], m));
            assert!(t.contains("a quilling pen"), "{tagged} {}: {t}", m.scale);
        }
    }
}

#[test]
fn a_soft_hyphen_before_a_capital_keeps_the_space() {
    use Seg::*;
    for tagged in [false, true] {
        for m in makes(tagged) {
            // At a line end, before a capital and before a digit.
            for kind in [Drawn, Actual] {
                let capital = prose(
                    vec![T("clerk who kept the Quill"), kind],
                    vec![T("Tally of the day")],
                );
                has(&file(&[capital], m), "the Quill Tally of");
                let digit = prose(
                    vec![T("clerk who kept it in row"), kind],
                    vec![T("12 of the book")],
                );
                has(&file(&[digit], m), "in row 12 of");
            }
            // Inside a line, as an ActualText says it.
            let inside = prose(
                vec![
                    T("clerk who kept the "),
                    Says("Quill Tally", "Quill\u{AD} Tally"),
                    T(" book"),
                ],
                vec![T("of brass in blue ink")],
            );
            has(&file(&[inside], m), "the Quill Tally book");
        }
    }
}

/// A soft hyphen drawn as a hyphen inside a line is a hyphen the page shows: no word is
/// broken there (`Quill- und Ink`, `quill- and ink`, `Quill-Ink`). A page that draws one so
/// calls its hyphens soft, so its soft hyphens at line ends keep the rule of a hyphen there.
#[test]
fn a_soft_hyphen_drawn_inside_a_line_is_a_hyphen() {
    use Seg::*;
    for tagged in [false, true] {
        for kind in [Drawn, Actual] {
            for m in makes(tagged) {
                let german = prose(
                    vec![T("Schreiber mit Quill"), kind, T(" und Ink am Tisch")],
                    vec![T("der Stadt im Hof")],
                );
                has(&file(&[german], m), "mit Quill- und Ink am");
                let english = prose(
                    vec![T("clerk who used quill"), kind, T(" and ink pens")],
                    vec![T("of brass in blue ink")],
                );
                has(&file(&[english], m), "used quill- and ink pens");
                let word = prose(
                    vec![T("clerk who used a Quill"), kind, T("Ink pen")],
                    vec![T("of brass in blue ink")],
                );
                has(&file(&[word], m), "a Quill-Ink pen");
            }
            // The same page breaks a line after a soft hyphen: it reads as after a hyphen.
            let both = |end: Seg<'static>| {
                vec![Para {
                    x: 72.0,
                    y: 700.0,
                    lines: vec![
                        vec![T("Schreiber mit Quill"), kind, T(" und Ink am Tisch")],
                        vec![T("der Stadt im Hof mit Bran"), end],
                        vec![T("und Tally im Buch der Stadt")],
                        vec![T("und am Abend in das Regal.")],
                    ],
                }]
            };
            let m = Make { tagged, ..PLAIN };
            let soft = text_of(&file(&[both(kind)], m));
            let hard = text_of(&file(&[both(Hard)], m));
            assert_eq!(soft, hard);
            assert!(soft.contains("Bran-und Tally"), "{soft}");
        }
    }
}

#[test]
fn a_hyphen_at_a_line_end_keeps_its_rule() {
    use Seg::*;
    for m in makes(false) {
        let hard = prose(
            vec![T("clerk who wrote with a quil"), Hard],
            vec![T("ling pen")],
        );
        has(&file(&[hard], m), "a quil-ling pen");
    }
}

/// A soft hyphen that ends a paragraph, a column or a page joins no text of another one: it
/// is dropped and the word part kept.
#[test]
fn a_soft_hyphen_at_the_end_of_a_block_joins_nothing() {
    use Seg::*;
    for tagged in [false, true] {
        for kind in [Drawn, Actual] {
            for m in makes(tagged) {
                // The end of a paragraph, and another one far under it.
                let paras = vec![
                    Para {
                        x: 72.0,
                        y: 700.0,
                        lines: vec![
                            vec![T("The tally of the day was kept in the big book by the")],
                            vec![T("clerk who wrote it all with a quil"), kind],
                        ],
                    },
                    Para {
                        x: 72.0,
                        y: 620.0,
                        lines: vec![
                            vec![T("ling stands on a line of its own here, far")],
                            vec![T("under the first paragraph of the page.")],
                        ],
                    },
                ];
                let t = text_of(&file(&[paras], m));
                assert!(
                    t.contains("with a quil") && t.contains("ling stands"),
                    "{t}"
                );
                assert!(!t.contains("quilling"), "{t}");
                // The end of a page, and the next page.
                let first = prose(
                    vec![T("clerk who wrote it all")],
                    vec![T("with a quil"), kind],
                );
                let first = vec![Para {
                    lines: first[0].lines[..3].to_vec(),
                    ..first.into_iter().next().unwrap()
                }];
                let second = vec![Para {
                    x: 72.0,
                    y: 760.0,
                    lines: vec![vec![T("ling pen of brass on the next page.")]],
                }];
                let t = text_of(&file(&[first, second], m));
                assert!(t.contains("with a quil") && t.contains("ling pen"), "{t}");
                assert!(!t.contains("quilling"), "{t}");
            }
        }
    }
}

/// Two columns of prose side by side: a word broken at a line end of the left column goes on
/// in the next line of that column, never in the line of the right column beside it.
#[test]
fn a_soft_hyphen_in_a_column_joins_its_own_next_line() {
    use Seg::*;
    for tagged in [false, true] {
        for kind in [Drawn, Actual] {
            for m in makes(tagged) {
                let left = Para {
                    x: 72.0,
                    y: 700.0,
                    lines: vec![
                        vec![T("The tally of the day was kept")],
                        vec![T("in the big book by a quil"), kind],
                        vec![T("ling clerk who wrote it all")],
                        vec![T("in blue ink at his desk by")],
                        vec![T("the window of the hall.")],
                    ],
                };
                let right = Para {
                    x: 320.0,
                    y: 700.0,
                    lines: vec![
                        vec![T("brass lamps stood on the desk")],
                        vec![T("brass doors kept the hall shut")],
                        vec![T("and the bran was kept in a")],
                        vec![T("tally box under the stairs")],
                        vec![T("of the old hall in the town.")],
                    ],
                };
                let t = text_of(&file(&[vec![left, right]], m));
                assert!(!t.contains("quilbrass"), "{t}");
                assert!(t.contains("a quilling clerk"), "{t}");
            }
        }
    }
}

/// A ruled table whose cells hold two lines each: a word broken at the end of a cell's first
/// line goes on in that cell, never in the cell beside it.
#[test]
fn a_soft_hyphen_in_a_table_cell_joins_its_word() {
    use Seg::*;
    let mut rules = String::new();
    for y in [720.0, 690.0, 650.0, 620.0] {
        rules += &common::hrule(70.0, 400.0, y);
    }
    for x in [70.0, 230.0, 400.0] {
        rules += &format!("0.5 w {x} 620 m {x} 720 l S\n");
    }
    for kind in [Drawn, Zero, Actual] {
        let cell = |x: f32, y: f32, lines: Vec<Vec<Seg<'static>>>| Para { x, y, lines };
        let paras = vec![
            cell(74.0, 705.0, vec![vec![T("Item")]]),
            cell(234.0, 705.0, vec![vec![T("Count")]]),
            cell(
                74.0,
                677.0,
                vec![vec![T("Quillbrand"), kind], vec![T("halter")]],
            ),
            cell(234.0, 677.0, vec![vec![T("twelve")], vec![T("boxes")]]),
            cell(74.0, 632.0, vec![vec![T("Tally")]]),
            cell(234.0, 632.0, vec![vec![T("seven")]]),
        ];
        for tagged in [false, true] {
            let m = Make { tagged, ..PLAIN };
            let out = read(&file_with(
                std::slice::from_ref(&paras),
                m,
                std::slice::from_ref(&rules),
                2,
            ));
            assert_eq!(soft_hyphens_in(&out), 0);
            let md = markdown(&out);
            if tagged {
                // The cell of the tags holds both lines.
                assert!(md.contains("| Quillbrandhalter |"), "{kind:?}: {md}");
            } else {
                // The layout reads each line of the row as a row of its own (as it does with a
                // hyphen there): the word part stays in its cell, joined with no other.
                assert!(md.contains("| Quillbrand | twelve |"), "{kind:?}: {md}");
                assert!(md.contains("| halter | boxes |"), "{kind:?}: {md}");
            }
        }
    }
}

/// No read writes a soft hyphen: not the corpus files with golden snapshots (their snapshots
/// are what the reader writes for them), not a generated page with soft hyphens in every place
/// the tests above put them (each read there is checked by [`text_of`] too).
#[test]
fn no_soft_hyphen_is_ever_written() {
    use Seg::*;
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/corpus/snapshots");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).expect("corpus snapshots") {
        let path = entry.expect("entry").path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if !name.contains(".pdf.") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("snapshot");
        assert!(!text.contains('\u{AD}'), "a soft hyphen in {name}");
        seen += 1;
    }
    assert!(seen > 0, "no PDF snapshot in {}", dir.display());
    // Soft hyphens at every place of a line, of a page and of a file, tagged and not.
    let lines = vec![
        vec![Zero, T("Quill"), Drawn, T(" und "), Actual, T("Ink"), Zero],
        vec![T("Tally"), Says("Bran", "Br\u{AD}an\u{AD}"), Zero, Drawn],
        vec![Drawn, Actual],
        vec![T("ink"), Actual],
    ];
    for m in makes(false).into_iter().chain(makes(true)) {
        let paras = vec![Para {
            x: 72.0,
            y: 700.0,
            lines: lines.clone(),
        }];
        let out = read(&file(&[paras], m));
        assert_eq!(soft_hyphens_in(&out), 0, "{}", markdown(&out));
    }
    // Texts the file stores of its own: properties, outline, form field, annotation.
    let out = read(&stored());
    let md = markdown(&out);
    let json = serde_json::to_string(&out.document).expect("json");
    assert_eq!(soft_hyphens_in(&out), 0, "{md}\n{json}");
    let front = md.split("\n---\n").next().unwrap_or_default();
    assert!(!front.contains('\u{AD}'), "{front}");
    // Inside one value a soft hyphen goes; before white space and a small letter it joins.
    // The two fields keep two anchors, and the sum reads both.
    let fields = &out.document.facets.fields;
    assert_eq!(fields.len(), 3, "{json}");
    assert_ne!(fields[0].anchor, fields[1].anchor, "{json}");
    let sum = &out.document.facets.formulas;
    assert_eq!(sum.len(), 1, "{json}");
    assert_eq!(sum[0].references.len(), 2, "{json}");
    for want in [
        "Quillbrandwerk der Stadt",
        "Bran Tally",
        "Inkfass",
        "Quillfeld",
        "Tallyanteil",
        "Brandzahl",
        "Talbuch der Stadt",
        "Quill Bran",
    ] {
        assert!(json.contains(want), "no {want:?} in {json}");
    }
}

/// A UTF-16 string of a PDF file, in hex.
fn utf16(text: &str) -> String {
    let mut hex = String::from("<FEFF");
    for u in text.encode_utf16() {
        hex += &format!("{u:04X}");
    }
    hex + ">"
}

/// A page of text whose file stores soft hyphens in its own texts: the document properties, an
/// outline entry, a form field (name, label, value) and a note annotation (text and author).
fn stored() -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let page = b.reserve();
    let outlines = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let cs = b.stream(
        "",
        b"BT /F1 12 Tf 72 700 Td (The tally of the day was kept in the book.) Tj ET",
    );
    let field = b.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T {} /TU {} /V {} /Rect [72 600 300 620] \
         /P {page} 0 R >>",
        utf16("Quill\u{AD}feld"),
        utf16("Tally\u{AD} anteil"),
        utf16("Brand\u{AD}zahl"),
    ));
    // A field named as the first without its soft hyphen, and a field that adds the first up.
    let twin = b.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (Quillfeld) /V (7) /Rect [72 570 300 590] \
         /P {page} 0 R >>"
    ));
    let sum = b.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (Summe) /Rect [72 540 300 560] \
         /P {page} 0 R /AA << /C << /S /JavaScript /JS {} >> >> >>",
        utf16("AFSimple_Calculate(\"SUM\", new Array(\"Quill\u{AD}feld\", \"Quillfeld\"));")
    ));
    let note = b.add(format!(
        "<< /Type /Annot /Subtype /Text /Rect [72 650 90 668] /Contents {} /T {} >>",
        utf16("Tal\u{AD} buch der Stadt"),
        utf16("Quill\u{AD} Bran"),
    ));
    b.set(
        page,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R \
             /Annots [{field} 0 R {twin} 0 R {sum} 0 R {note} 0 R] >>"
        ),
    );
    let item = b.add(format!(
        "<< /Title {} /Parent {outlines} 0 R /Dest [{page} 0 R /XYZ 0 842 0] >>",
        utf16("Ink\u{AD}fass")
    ));
    b.set(
        outlines,
        format!("<< /Type /Outlines /First {item} 0 R /Last {item} 0 R /Count 1 >>"),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /Outlines {outlines} 0 R \
             /AcroForm << /Fields [{field} 0 R {twin} 0 R {sum} 0 R] /CO [{sum} 0 R] >> >>"
        ),
    );
    let info = b.add(format!(
        "<< /Title {} /Author {} /Subject {} /Keywords {} >>",
        utf16("Quill\u{AD}brand\u{AD} werk der Stadt"),
        utf16("Bran\u{AD} Tally"),
        utf16("\u{AD}Ink\u{AD}"),
        utf16("Tal\u{AD}ly, Quill\u{AD}"),
    ));
    b.finish_with(catalog, &format!("/Info {info} 0 R"))
}

/// A drawn soft hyphen inside a line with a wide space after it (a justified line) is still a
/// hyphen the page shows: the words after it are no part of its word. Past the gap that parts
/// the pieces of a line (0.8 sizes) the page cannot tell it from the end of a cell with the
/// next cell beside it; the block that joins the line's pieces can.
#[test]
fn a_wide_space_after_a_drawn_soft_hyphen_keeps_it_a_hyphen() {
    use Seg::*;
    for gap in [0.6, 0.9, 1.2, 2.0, 4.0] {
        for (kind, tagged) in [
            (Drawn, false),
            (Drawn, true),
            (Actual, true),
            (Actual, false),
        ] {
            for m in makes(tagged) {
                let short = prose(
                    vec![
                        T("Schreiber mit Quill"),
                        kind,
                        Gap(gap),
                        T("und Ink am Tisch"),
                    ],
                    vec![T("der Stadt im Hof")],
                );
                has(&file(&[short], m), "Quill- und Ink");
                let long = vec![Para {
                    x: 72.0,
                    y: 700.0,
                    lines: vec![
                        vec![T(
                            "The tally of the day was kept in the big book by the clerk",
                        )],
                        vec![T("who wrote it all down at his desk by the window of the")],
                        vec![
                            T("old hall, and his quill"),
                            kind,
                            Gap(gap),
                            T("and ink lay on the desk"),
                        ],
                        vec![T("all day long while the bran was weighed and kept in")],
                        vec![T("the tally box under the stairs of the old hall in the")],
                        vec![T("town, where the clerk kept the book and the keys of")],
                        vec![T("the hall for the day and the night and the weekend.")],
                    ],
                }];
                has(&file(&[long], m), "his quill- and ink lay");
            }
        }
    }
}

/// A soft hyphen glyph is seen when the next glyph on its line starts more than a word gap
/// (`WORD_GAP`, 0.15 sizes) after it: at 0.1 sizes it takes no room and joins its word, at 0.2
/// sizes it is a hyphen the page shows.
#[test]
fn a_soft_hyphen_is_seen_by_the_room_it_takes() {
    use Seg::*;
    for m in makes(false) {
        let near = prose(
            vec![
                T("clerk who wrote with a quil"),
                Zero,
                Gap(0.1),
                T(" ling pen"),
            ],
            vec![T("of brass in blue ink")],
        );
        has(&file(&[near], m), "a quilling pen");
        let far = prose(
            vec![
                T("clerk who wrote with a quil"),
                Zero,
                Gap(0.2),
                T(" ling pen"),
            ],
            vec![T("of brass in blue ink")],
        );
        has(&file(&[far], m), "a quil- ling pen");
    }
}

/// A word whose ActualText ends in a soft hyphen over a drawn hyphen, inside a line with more
/// words after it: the page shows the hyphen, so it stays. At a line end the word joins the
/// next line as any soft hyphen does.
#[test]
fn an_actual_text_word_ending_in_a_soft_hyphen_over_a_drawn_hyphen_keeps_it_inside_a_line() {
    use Seg::*;
    for tagged in [false, true] {
        for m in makes(tagged) {
            let inside = prose(
                vec![
                    T("Schreiber mit "),
                    Says("Quill-", "Quill\u{AD}"),
                    T(" und Ink am Tisch"),
                ],
                vec![T("der Stadt im Hof")],
            );
            has(&file(&[inside], m), "mit Quill- und Ink");
            let inner = prose(
                vec![
                    T("clerk who kept the "),
                    Says("bran-", "br\u{AD}an\u{AD}"),
                    T(" and ink"),
                ],
                vec![T("of the hall in the book")],
            );
            has(&file(&[inner], m), "the bran- and ink");
            let end = prose(
                vec![T("Schreiber mit der "), Says("Quill-", "Quill\u{AD}")],
                vec![T("brandwerkerei im Hof")],
            );
            has(&file(&[end], m), "der Quillbrandwerkerei im");
        }
    }
}

/// A hyphen glyph at a line end whose ToUnicode maps to a soft hyphen joins its word: ISO 32000
/// (Tagged PDF, hyphenation) writes a hyphen a line break put into a word as U+00AD, so the
/// producer's own mapping is the evidence that the word was broken there. If a font maps hard
/// hyphens to U+00AD, those words join: that is the file's own wrong mapping. A hyphen glyph
/// mapped to U+00AD inside a line on the same page shows such a font, and then the line end
/// keeps its hyphen (see `a_soft_hyphen_drawn_inside_a_line_is_a_hyphen`).
#[test]
fn a_glyph_mapped_to_a_soft_hyphen_at_a_line_end_joins_its_word() {
    use Seg::*;
    for tagged in [false, true] {
        for m in makes(tagged) {
            let alone = prose(
                vec![T("Schreiber mit Quill"), Drawn],
                vec![T("und Ink am Tisch der Stadt")],
            );
            has(&file(&[alone], m), "mit Quillund Ink");
            let shown = prose(
                vec![T("Schreiber mit Quill"), Drawn],
                vec![T("und Ink"), Drawn, T(" und Bran am Tisch")],
            );
            has(&file(&[shown], m), "mit Quill-und Ink- und Bran");
        }
    }
}

/// A soft hyphen on the last line of a column or of a table cell never joins the first word of
/// the next column or cell: the word part is kept, the soft hyphen goes. (The last line of a
/// page: `a_soft_hyphen_at_the_end_of_a_block_joins_nothing`.)
#[test]
fn a_soft_hyphen_at_the_end_of_a_column_or_a_cell_joins_nothing_beyond_it() {
    use Seg::*;
    let mut rules = String::new();
    for y in [720.0, 695.0, 670.0, 645.0] {
        rules += &common::hrule(70.0, 400.0, y);
    }
    for x in [70.0, 230.0, 400.0] {
        rules += &format!("0.5 w {x} 645 m {x} 720 l S\n");
    }
    for tagged in [false, true] {
        for kind in [Drawn, Zero, Actual] {
            for m in makes(tagged) {
                let left = Para {
                    x: 72.0,
                    y: 700.0,
                    lines: vec![
                        vec![T("The tally of the day was kept")],
                        vec![T("in the big book by a clerk")],
                        vec![T("who wrote it all in blue ink")],
                        vec![T("at his desk by the old quil"), kind],
                    ],
                };
                let right = Para {
                    x: 320.0,
                    y: 700.0,
                    lines: vec![
                        vec![T("ling lamps stood on the desk")],
                        vec![T("brass doors kept the hall shut")],
                        vec![T("and the bran was kept in a")],
                        vec![T("tally box under the stairs.")],
                    ],
                };
                let t = text_of(&file(&[vec![left, right]], m));
                assert!(!t.contains("quilling"), "{kind:?} {tagged}: {t}");
                assert!(
                    t.contains("the old quil") && t.contains("ling lamps"),
                    "{kind:?} {tagged}: {t}"
                );
            }
            let cell = |x: f32, y: f32, seg: Vec<Seg<'static>>| Para {
                x,
                y,
                lines: vec![seg],
            };
            let paras = vec![
                cell(74.0, 705.0, vec![T("Item")]),
                cell(234.0, 705.0, vec![T("Count")]),
                cell(74.0, 680.0, vec![T("Quillbrand"), kind]),
                cell(234.0, 680.0, vec![T("halter")]),
                cell(74.0, 655.0, vec![T("werkstatt")]),
                cell(234.0, 655.0, vec![T("seven")]),
            ];
            let m = Make { tagged, ..PLAIN };
            let t = text_of(&file_with(
                std::slice::from_ref(&paras),
                m,
                std::slice::from_ref(&rules),
                2,
            ));
            assert!(
                !t.contains("Quillbrandhalter") && !t.contains("Quillbrandwerk"),
                "{kind:?} {tagged}: {t}"
            );
            assert!(
                t.contains("Quillbrand") && t.contains("halter") && t.contains("werkstatt"),
                "{kind:?} {tagged}: {t}"
            );
        }
    }
}
