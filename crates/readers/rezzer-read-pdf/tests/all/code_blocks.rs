// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Code in a monospaced face on a page whose body is set in a proportional one: a block of
//! indented YAML with comments and a block scalar of SQL, and short statements inside the
//! lines of a paragraph. The page is written as a browser prints a page of documentation: the
//! body in Helvetica, the code in a font with a subset name that says nothing of its kind, so
//! the kind comes from the font's flags or its widths. All names are invented.

use crate::common;
use crate::common::{Builder, helvetica_width, markdown, read, read_engine_pages, region_texts};

/// The size of the body text.
const BODY: f32 = 10.0;
/// The size of the code: a little smaller than the body, as a browser sets it.
const CODE: f32 = 9.0;
/// The advance of one character of the monospaced face, in text sizes.
const ADVANCE: f32 = 0.6;
/// The left edge of the body.
const LEFT: f32 = 72.0;

/// The code block: each line with its indentation in characters.
pub const YAML: [(usize, &str); 18] = [
    (0, "pipeline:"),
    (2, "name: signup_events_daily"),
    (2, "schedule: \"5 MINUTE\""),
    (2, "target:"),
    (4, "table: signups_final"),
    (
        4,
        "append_only: true # Since we only add new event rows (no",
    ),
    (0, "updates)"),
    (2, "columns:"),
    (4, "- name: user_id"),
    (6, "type: VARCHAR"),
    (4, "- name: created_at"),
    (6, "type: TIMESTAMP # stored in UTC"),
    (2, "sql: |"),
    (4, "MERGE INTO signups_final AS t"),
    (4, "USING (SELECT user_id, created_at FROM raw_events) AS s"),
    (4, "ON t.user_id = s.user_id"),
    (4, "WHEN NOT MATCHED THEN"),
    (
        6,
        "INSERT (user_id, created_at) VALUES (s.user_id, s.created_at);",
    ),
];

/// The paragraphs over and under the code, in lines.
const OVER: [&str; 3] = [
    "The pipeline below reads the new rows of the event table every five minutes and",
    "writes them to the final table. Each part of the file has a short note that says",
    "what it does, so a reader can change one part without reading the rest of it.",
];

/// The paragraph with code inside its lines: each line in parts, the parts in the monospaced
/// face marked `true`.
const INLINE: [&[(&str, bool)]; 3] = [
    &[
        (
            "To load the old files once before the first run, call ",
            false,
        ),
        ("CREATE PIPE load_events AS", true),
    ],
    &[
        ("COPY INTO raw_events", true),
        (" and wait for the first batch. The key ", false),
        ("append_only", true),
        (" says", false),
    ],
    &[(
        "that rows are only added, never changed or taken out of the table.",
        false,
    )],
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

/// How the monospaced face states its kind.
#[derive(Debug, Clone, Copy)]
pub enum Mono {
    /// The descriptor's FixedPitch flag, and widths that are all the same.
    Flag,
    /// Only the widths: every glyph 600 units wide, no FixedPitch flag.
    Widths,
    /// Neither: the widths differ as a proportional face's do. The face is then not known as
    /// monospaced and nothing is code.
    Proportional,
    /// Widths of one size for the space, the signs and the digits only (no letter), as the
    /// digits of a proportional face share one width: not known as monospaced.
    Digits,
    /// Widths of one size for five letters only: too few glyphs to tell.
    FewLetters,
}

impl Mono {
    /// The FixedPitch flag of the descriptor and the widths of codes 32 to 126.
    fn font(self) -> (u32, Vec<u32>) {
        let code = |k: u32| char::from_u32(32 + k).unwrap_or(' ');
        match self {
            Mono::Flag => (33, vec![600; 95]),
            Mono::Widths => (32, vec![600; 95]),
            Mono::Proportional => (32, (0..95).map(|k| 400 + (k * 37) % 300).collect()),
            Mono::Digits => (
                32,
                (0..95)
                    .map(|k| if code(k) <= '9' { 600 } else { 0 })
                    .collect(),
            ),
            Mono::FewLetters => (
                32,
                (0..95)
                    .map(|k| {
                        if ('a'..='e').contains(&code(k)) {
                            600
                        } else {
                            0
                        }
                    })
                    .collect(),
            ),
        }
    }
}

/// How the page is drawn: its scale and shift, and how the code is set.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// 1 is A4.
    pub scale: f32,
    pub shift: (f32, f32),
    /// Each word of a line of code is a text object of its own, as a browser writes it.
    pub tokens: bool,
    /// The keywords of the SQL are set in the bold monospaced face (with `tokens`).
    pub bold: bool,
    /// The indentation is written as blanks at the start of the line, not by its place.
    pub blanks: bool,
    /// The code is set at the size of the body.
    pub body_size: bool,
    /// The code in the paragraph is set this many times the body size and this far off its
    /// baseline, in body sizes (`None`: as the code block is set, on the baseline).
    pub span: Option<(f32, f32)>,
    /// Each code span of the paragraph is drawn in two runs, cut after its first word; with
    /// `bold` its second word is set in the bold monospaced face.
    pub split_spans: bool,
}

impl Default for Shape {
    fn default() -> Shape {
        Shape {
            scale: 1.0,
            shift: (0.0, 0.0),
            tokens: false,
            bold: false,
            blanks: false,
            body_size: false,
            span: None,
            split_spans: false,
        }
    }
}

/// The keywords the bold face sets.
const KEYWORDS: [&str; 12] = [
    "MERGE", "INTO", "AS", "USING", "SELECT", "FROM", "ON", "WHEN", "NOT", "MATCHED", "THEN",
    "INSERT",
];

/// The page: a paragraph, the code block, a paragraph with code in its lines and a last
/// paragraph, at `scale` (1 is A4) and moved by `(dx, dy)`.
pub fn page(mono: Mono, scale: f32, shift: (f32, f32)) -> Vec<u8> {
    page_with(
        mono,
        Shape {
            scale,
            shift,
            ..Shape::default()
        },
    )
}

/// The page of [`page`], drawn as `shape` says.
pub fn page_with(mono: Mono, shape: Shape) -> Vec<u8> {
    let (scale, (dx, dy)) = (shape.scale, shape.shift);
    let at = |x: f32, y: f32| (x * scale + dx, y * scale + dy);
    let code_size = if shape.body_size { BODY } else { CODE };
    let body = BODY * scale;
    let code = code_size * scale;
    let step = ADVANCE * code_size;
    let mut c = String::new();
    let mut y = 760.0;
    for line in OVER {
        let (x, yy) = at(LEFT, y);
        c += &show("F1", body, x, yy, line);
        y -= 14.0;
    }
    y -= 10.0;
    for (indent, line) in YAML {
        if shape.tokens {
            let mut col = indent;
            for word in line.split(' ') {
                let (x, yy) = at(LEFT + col as f32 * step, y);
                let face = if shape.bold && KEYWORDS.contains(&word) {
                    "F4"
                } else {
                    "F3"
                };
                if !word.is_empty() {
                    c += &show(face, code, x, yy, word);
                }
                col += word.chars().count() + 1;
            }
        } else if shape.blanks {
            let (x, yy) = at(LEFT, y);
            c += &show("F3", code, x, yy, &format!("{}{line}", " ".repeat(indent)));
        } else {
            let (x, yy) = at(LEFT + indent as f32 * step, y);
            c += &show("F3", code, x, yy, line);
        }
        y -= 12.0;
    }
    y -= 12.0;
    for parts in INLINE {
        let mut x = LEFT;
        for &(text, mono) in parts {
            let (px, py) = at(x, y);
            if mono {
                let (size, rise) = shape.span.unwrap_or((code_size / BODY, 0.0));
                let cut = if shape.split_spans {
                    text.find(' ').unwrap_or(text.len() / 2).max(1)
                } else {
                    text.len()
                };
                let (head, tail) = text.split_at(cut);
                c += &show("F3", size * body, px, py + rise * body, head);
                if !tail.is_empty() {
                    let face = if shape.bold { "F4" } else { "F3" };
                    let tx = px + head.chars().count() as f32 * ADVANCE * size * body;
                    c += &show(face, size * body, tx, py + rise * body, tail);
                }
                x += text.chars().count() as f32 * ADVANCE * size * BODY;
            } else {
                c += &show("F1", body, px, py, text);
                x += helvetica_width(text, BODY);
            }
        }
        y -= 14.0;
    }
    y -= 10.0;
    let (x, yy) = at(LEFT, y);
    c += &show(
        "F1",
        body,
        x,
        yy,
        "The table keeps every row it was given, in the order of their time.",
    );

    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let bold = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>");
    let (flags, widths) = mono.font();
    let desc = b.add(format!(
        "<< /Type /FontDescriptor /FontName /QWERTY+CodeFace /Flags {flags} \
         /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
         /CapHeight 700 /StemV 80 >>"
    ));
    let widths: Vec<String> = widths.iter().map(u32::to_string).collect();
    let mono_font = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFace /FirstChar 32 \
         /LastChar 126 /Widths [{}] /FontDescriptor {desc} 0 R /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    ));
    let bold_desc = b.add(format!(
        "<< /Type /FontDescriptor /FontName /QWERTY+CodeFaceHeavy /Flags {} \
         /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
         /CapHeight 700 /StemV 140 /FontWeight 700 >>",
        flags | (1 << 18)
    ));
    let bold_mono = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFaceHeavy /FirstChar 32 \
         /LastChar 126 /Widths [{}] /FontDescriptor {bold_desc} 0 R \
         /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    ));
    let content = b.stream("", c.as_bytes());
    let (w, h) = (595.0 * scale, 842.0 * scale);
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R /F3 {mono_font} 0 R \
         /F4 {bold_mono} 0 R >> >> \
         /Contents {content} 0 R >>"
    ));
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// The fenced block the code must read as: its lines with their indentation.
fn fenced() -> String {
    let lines: Vec<String> = YAML
        .iter()
        .map(|(indent, line)| format!("{}{line}", " ".repeat(*indent)))
        .collect();
    format!("```\n{}\n```", lines.join("\n"))
}

#[test]
fn the_face_is_monospaced_by_its_flag_or_by_enough_widths_of_letters() {
    for (mono, want) in [
        (Mono::Flag, true),
        (Mono::Widths, true),
        (Mono::Proportional, false),
        (Mono::Digits, false),
        (Mono::FewLetters, false),
    ] {
        let (_, pages) = read_engine_pages(&page(mono, 1.0, (0.0, 0.0)));
        let mono_kind = rezzer_read_pdf::layoutregions::FontKind::Monospace;
        let texts = &pages[0].input.texts;
        let code: Vec<_> = texts
            .iter()
            .filter(|t| t.text.contains("signups_final"))
            .collect();
        if want {
            assert!(!code.is_empty(), "{mono:?}");
            assert!(code.iter().all(|t| t.font_kind == mono_kind), "{mono:?}");
        } else {
            // A face with widths of a few glyphs only may read in pieces: no run is
            // monospaced.
            assert!(texts.iter().all(|t| t.font_kind != mono_kind), "{mono:?}");
        }
    }
}

#[test]
fn a_block_in_a_monospaced_face_reads_as_code_with_its_indentation() {
    for mono in [Mono::Flag, Mono::Widths] {
        let out = read(&page(mono, 1.0, (0.0, 0.0)));
        let md = markdown(&out);
        assert!(
            md.contains(&fenced()),
            "{mono:?}: the code block is not one fence with its indentation:\n{md}"
        );
        // No line of the code is a cell of a table or a pair.
        assert!(
            !md.contains("| name"),
            "{mono:?}: a table of the code:\n{md}"
        );
    }
}

#[test]
fn no_label_and_value_pairs_are_made_of_the_code() {
    let (_, pages) = read_engine_pages(&page(Mono::Flag, 1.0, (0.0, 0.0)));
    for p in &pages {
        for r in &p.regions.regions {
            let texts = region_texts(p, r);
            let code = texts
                .iter()
                .any(|t| YAML.iter().any(|(_, line)| t.trim() == *line));
            assert!(
                !(code && matches!(r.kind.name(), "label_value" | "table" | "list")),
                "a {} region of the code: {texts:?}",
                r.kind.name()
            );
        }
    }
}

#[test]
fn short_statements_in_a_paragraph_read_as_code_spans() {
    for mono in [Mono::Flag, Mono::Widths] {
        let md = markdown(&read(&page(mono, 1.0, (0.0, 0.0))));
        assert!(
            md.contains("call `CREATE PIPE load_events AS COPY INTO raw_events` and wait"),
            "{mono:?}: the statement over the line end is not one code span:\n{md}"
        );
        assert!(
            md.contains("The key `append_only` says"),
            "{mono:?}: the key is not a code span:\n{md}"
        );
    }
}

/// The read must not move when the page is scaled or shifted, when the code is written word
/// by word or with its indentation as blanks, with bold keywords, or at the size of the body.
#[test]
fn the_code_reads_the_same_however_the_page_is_drawn() {
    let base = Shape::default();
    let shapes = [
        Shape { scale: 0.5, ..base },
        Shape { scale: 2.0, ..base },
        Shape {
            shift: (-30.0, 45.0),
            ..base
        },
        Shape {
            tokens: true,
            ..base
        },
        Shape {
            tokens: true,
            bold: true,
            ..base
        },
        Shape {
            blanks: true,
            ..base
        },
        Shape {
            body_size: true,
            ..base
        },
        Shape {
            body_size: true,
            tokens: true,
            scale: 1.5,
            ..base
        },
    ];
    for shape in shapes {
        let md = markdown(&read(&page_with(Mono::Flag, shape)));
        assert!(
            md.contains(&fenced()),
            "{shape:?}: the code block is not one fence with its indentation:\n{md}"
        );
        assert!(
            md.contains("call `CREATE PIPE load_events AS COPY INTO raw_events` and wait"),
            "{shape:?}: the statement is not one code span:\n{md}"
        );
        assert!(
            md.contains("The key `append_only` says"),
            "{shape:?}: the key is not a code span:\n{md}"
        );
    }
}

/// A run in the monospaced face is code in its line when it is set at the size of the text or
/// smaller, on its baseline. Larger than the text, or off its baseline, it is a value a form
/// prints into its line.
#[test]
fn a_span_is_set_in_the_text_of_its_line() {
    let read = |span: (f32, f32)| {
        markdown(&read(&page_with(
            Mono::Flag,
            Shape {
                span: Some(span),
                ..Shape::default()
            },
        )))
    };
    let span = "The key `append_only` says";
    for at in [(1.04, 0.0), (0.8, 0.0), (1.0, 0.04), (1.0, -0.04)] {
        assert!(read(at).contains(span), "{at:?}: {}", read(at));
    }
    for at in [(1.1, 0.0), (1.0, 0.11), (1.0, -0.11)] {
        let md = read(at);
        assert!(
            !md.contains("`append_only`") && !md.contains("`CREATE") && !md.contains("`COPY"),
            "{at:?}: {md}"
        );
        assert!(md.contains("append_only"), "{at:?}: {md}");
    }
}

/// A code span drawn in more runs reads as one span: each span of the paragraph cut after its
/// first word, the rest in the same face or in the bold monospaced face, reads as the page
/// drawn with each span in one run (runs split keep the read).
#[test]
fn a_span_cut_in_runs_reads_as_one_span() {
    // The body of the read: the front matter names the size of the file, which the cuts change.
    let body = |md: String| {
        md.split_once("\n# ")
            .map(|(_, b)| b.to_string())
            .unwrap_or(md)
    };
    let base = body(markdown(&read(&page(Mono::Flag, 1.0, (0.0, 0.0)))));
    assert!(
        base.contains("`CREATE PIPE load_events AS COPY INTO raw_events`"),
        "{base}"
    );
    for bold in [false, true] {
        let md = body(markdown(&read(&page_with(
            Mono::Flag,
            Shape {
                split_spans: true,
                bold,
                ..Shape::default()
            },
        ))));
        assert_eq!(md, base, "the spans cut in two runs, bold {bold}");
    }
}

#[test]
fn a_face_with_widths_of_a_proportional_one_makes_no_code() {
    let md = markdown(&read(&page(Mono::Proportional, 1.0, (0.0, 0.0))));
    assert!(
        !md.contains("```"),
        "a fence without a monospaced face:\n{md}"
    );
    assert!(
        !md.contains('`'),
        "a code span without a monospaced face:\n{md}"
    );
}

/// The read of the page with the regions and their texts, for a path trace:
/// `cargo test --test all -- --ignored --nocapture code_blocks::trace`.
#[test]
#[ignore]
fn trace() {
    let bytes = page(Mono::Flag, 1.0, (0.0, 0.0));
    let (out, pages) = read_engine_pages(&bytes);
    for p in &pages {
        for r in &p.regions.regions {
            let signals: Vec<String> = r
                .signals
                .iter()
                .map(|s| format!("{}={}", s.id, s.weight))
                .collect();
            let alts: Vec<String> = r
                .alternatives
                .iter()
                .map(|a| format!("{}:{}", a.kind.name(), a.score.0))
                .collect();
            println!(
                "{} {:?} score {} {signals:?} alts {alts:?}\n    {:?}",
                r.kind.name(),
                r.certainty,
                r.score.0,
                region_texts(p, r)
            );
        }
        let kinds: Vec<String> = p
            .input
            .texts
            .iter()
            .map(|t| format!("{:?}:{:?}", t.font_kind, t.text))
            .collect();
        println!("runs {kinds:?}");
    }
    println!("{}", markdown(&out));
}

/// For each PDF under `$CENSUS_DIR`: each page with text in a monospaced face, its share of
/// the ink characters, and its monospaced lines. A tool to look for monospaced pages in a set:
/// `CENSUS_DIR=<dir> cargo test --test all -- --ignored --nocapture code_blocks::census`.
#[test]
#[ignore]
fn census() {
    let Ok(dir) = std::env::var("CENSUS_DIR") else {
        return;
    };
    let mut files = Vec::new();
    let mut todo = vec![std::path::PathBuf::from(dir)];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) {
                files.push(p);
            }
        }
    }
    files.sort();
    let mono_kind = rezzer_read_pdf::layoutregions::FontKind::Monospace;
    for f in files {
        let Ok(bytes) = std::fs::read(&f) else {
            continue;
        };
        let (_, pages) = read_engine_pages(&bytes);
        for p in &pages {
            let ink = |t: &str| t.chars().filter(|c| !c.is_whitespace()).count();
            let all: usize = p.input.texts.iter().map(|t| ink(&t.text)).sum();
            let mono: usize = p
                .input
                .texts
                .iter()
                .filter(|t| t.font_kind == mono_kind)
                .map(|t| ink(&t.text))
                .sum();
            if mono == 0 {
                continue;
            }
            println!(
                "{} page {}: {mono} of {all} ink characters monospaced",
                f.display(),
                p.input.page
            );
            let mut lines: std::collections::BTreeMap<u32, Vec<String>> = Default::default();
            let mono_lines: std::collections::BTreeSet<u32> = p
                .input
                .texts
                .iter()
                .filter(|t| t.font_kind == mono_kind)
                .map(|t| t.line)
                .collect();
            for t in p
                .input
                .texts
                .iter()
                .filter(|t| mono_lines.contains(&t.line))
            {
                let face = if t.font_kind == mono_kind { "M" } else { "P" };
                lines.entry(t.line).or_default().push(format!(
                    "{face}{:.1}{}@{:.1}:{}",
                    t.size,
                    if t.bold { "b" } else { "" },
                    t.y,
                    t.text
                ));
            }
            for (l, texts) in lines.iter().take(12) {
                println!("    {l}: {texts:?}");
            }
        }
    }
}

/// A long listing over a page break: lines at the listing's left edge first, comments aligned
/// after their values (on more than a quarter of the lines of the first part), a parent key over its children, comments the source wrapped at the
/// listing's right edge onto a line at the left edge. Each page: its lines, each with its
/// indentation in characters.
pub const LISTING: [&[(usize, &str)]; 2] = [
    &[
        (0, "# Example spec for a pipeline"),
        (0, "database: ALPHA_DB      # main database"),
        (0, "schema: beta_schema   # where the tables live"),
        (0, "stage:                  # where files land"),
        (2, "name: gamma_stage"),
        (2, "url: s3://bucket/path/"),
        (0, "storage_integration: delta_int   # set up once"),
        (0, "file_format: epsilon_format   # shared format"),
        (0, "file_format_opts:   # Format for files (could be"),
        (0, "defined globally)"),
        (0, "pipe:"),
        (2, "append_only: true # Since we only add new rows (no"),
        (0, "updates to raw)"),
        (2, "auto_ingest: true"),
    ],
    &[
        (0, "table: # Final table"),
        (2, "name: final_events"),
        (2, "columns:"),
        (4, "- id"),
        (4, "- created_at"),
        (0, "# ... other fields ..."),
    ],
];

/// Two pages: a paragraph over the first part of [`LISTING`] at the foot of page 1, the rest
/// at the head of page 2 over a paragraph.
pub fn listing_pages() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let para = |c: &mut String, y: &mut f32, lines: &[&str]| {
        for line in lines {
            *c += &show("F1", BODY, LEFT, *y, line);
            *y -= 14.0;
        }
    };
    let code = |c: &mut String, y: &mut f32, lines: &[(usize, &str)]| {
        for (indent, line) in lines {
            *c += &show("F3", CODE, LEFT + *indent as f32 * step, *y, line);
            *y -= 12.0;
        }
    };
    let mut first = String::new();
    let mut y = 400.0;
    para(&mut first, &mut y, &OVER);
    y -= 10.0;
    code(&mut first, &mut y, LISTING[0]);
    let mut second = String::new();
    let mut y = 780.0;
    code(&mut second, &mut y, LISTING[1]);
    y -= 12.0;
    para(
        &mut second,
        &mut y,
        &["The table keeps every row it was given, in the order of their time."],
    );

    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let (flags, widths) = Mono::Flag.font();
    let desc = b.add(format!(
        "<< /Type /FontDescriptor /FontName /QWERTY+CodeFace /Flags {flags} \
         /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
         /CapHeight 700 /StemV 80 >>"
    ));
    let widths: Vec<String> = widths.iter().map(u32::to_string).collect();
    let mono_font = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFace /FirstChar 32 \
         /LastChar 126 /Widths [{}] /FontDescriptor {desc} 0 R /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    ));
    let mut kids = Vec::new();
    for c in [first, second] {
        let content = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font} 0 R /F3 {mono_font} 0 R >> >> \
             /Contents {content} 0 R >>"
        ));
        kids.push(format!("{kid} 0 R"));
    }
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{}] /Count 2 >>", kids.join(" ")),
    );
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// Each part of a long listing, bounded by text in a proportional face or by the edge of the
/// page, is one code block with its lines as written: lines at its left edge, a wrapped
/// comment and aligned comments included. None of its lines is a pair, a table or a list.
#[test]
fn a_listing_bounded_by_text_is_one_block_with_its_lines_at_the_edge() {
    let bytes = listing_pages();
    let md = markdown(&read(&bytes));
    for part in LISTING {
        let lines: Vec<String> = part
            .iter()
            .map(|(indent, line)| format!("{}{line}", " ".repeat(*indent)))
            .collect();
        let fence = format!("```\n{}\n```", lines.join("\n"));
        assert!(
            md.contains(&fence),
            "a part is not one fence:\n{fence}\n\n{md}"
        );
    }
    let (_, pages) = read_engine_pages(&bytes);
    for p in &pages {
        for r in &p.regions.regions {
            let texts = region_texts(p, r);
            let code = texts.iter().any(|t| {
                LISTING
                    .iter()
                    .flat_map(|part| part.iter())
                    .any(|(_, line)| t.trim() == *line)
            });
            assert!(
                !code || r.kind.name() == "preformatted",
                "a {} region of the listing: {texts:?}",
                r.kind.name()
            );
        }
    }
}

/// A listing whose sections stand a blank line apart (an empty text marks the blank line): a
/// flat head of three lines at the left edge, an indented section, a flat section of three
/// lines with a wrapped comment, an indented section at the foot of page 1, and a tail of one
/// flat line at the head of page 2.
pub const SECTIONS: [&[(usize, &str)]; 2] = [
    &[
        (0, "# Example spec for a pipeline"),
        (0, "database: ALPHA_DB      # main database"),
        (0, "schema: beta_schema     # where the tables live"),
        (0, ""),
        (0, "stage:                  # where files land"),
        (2, "name: gamma_stage"),
        (2, "url: s3://bucket/path/"),
        (0, ""),
        (0, "append_only: true # Since we only add new rows (no"),
        (0, "updates to raw)"),
        (0, "table: # Final table"),
        (0, ""),
        (0, "pipe:"),
        (2, "auto_ingest: true"),
        (2, "columns:"),
        (4, "- id"),
    ],
    &[(0, "# ... other fields ...")],
];

/// The two pages of [`SECTIONS`]: a paragraph over the first part at the foot of page 1, the
/// tail at the head of page 2 over a paragraph, and a running footer with the page number on
/// both pages.
pub fn section_pages() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut contents = Vec::new();
    for (n, part) in SECTIONS.iter().enumerate() {
        let mut c = String::new();
        let mut y = if n == 0 { 420.0 } else { 780.0 };
        if n == 0 {
            for line in OVER {
                c += &show("F1", BODY, LEFT, y, line);
                y -= 14.0;
            }
            y -= 10.0;
        }
        for (indent, line) in part.iter() {
            if !line.is_empty() {
                c += &show("F3", CODE, LEFT + *indent as f32 * step, y, line);
            }
            y -= 12.0;
        }
        if n == 1 {
            y -= 12.0;
            c += &show(
                "F1",
                BODY,
                LEFT,
                y,
                "The table keeps every row it was given, in the order of their time.",
            );
        }
        c += &show("F1", 8.0, 290.0, 40.0, &format!("Page {}", n + 1));
        contents.push(c);
    }
    two_pages(&contents)
}

/// A file of pages with the contents `contents`, with Helvetica as `/F1` and the monospaced
/// face with its flag as `/F3`.
fn two_pages(contents: &[String]) -> Vec<u8> {
    pages_of(contents, 600, "0 0 595 842")
}

/// [`two_pages`] with each glyph of the monospaced face `width` thousandths of its size wide,
/// on pages of the media box `media`.
fn pages_of(contents: &[String], width: u32, media: &str) -> Vec<u8> {
    pages_with(contents, width, media, false)
}

/// [`pages_of`], with the bold of the monospaced face as `/F4` when `heavy`.
fn pages_with(contents: &[String], width: u32, media: &str, heavy: bool) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let flags = Mono::Flag.font().0;
    let desc = b.add(format!(
        "<< /Type /FontDescriptor /FontName /QWERTY+CodeFace /Flags {flags} \
         /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
         /CapHeight 700 /StemV 80 >>"
    ));
    let widths: Vec<String> = (0..95).map(|_| width.to_string()).collect();
    let mono_font = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFace /FirstChar 32 \
         /LastChar 126 /Widths [{}] /FontDescriptor {desc} 0 R /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    ));
    let heavy_font = heavy.then(|| {
        let heavy_desc = b.add(format!(
            "<< /Type /FontDescriptor /FontName /QWERTY+CodeFaceHeavy /Flags {} \
             /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
             /CapHeight 700 /StemV 140 /FontWeight 700 >>",
            flags | (1 << 18)
        ));
        let heavy_mono = b.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFaceHeavy /FirstChar 32 \
             /LastChar 126 /Widths [{}] /FontDescriptor {heavy_desc} 0 R \
             /Encoding /WinAnsiEncoding >>",
            widths.join(" ")
        ));
        format!(" /F4 {heavy_mono} 0 R")
    });
    let mut kids = Vec::new();
    for c in contents {
        let content = b.stream("", c.as_bytes());
        let kid = b.add(format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [{media}] \
             /Resources << /Font << /F1 {font} 0 R /F3 {mono_font} 0 R{} >> >> \
             /Contents {content} 0 R >>",
            heavy_font.as_deref().unwrap_or("")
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
    b.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    b.finish(catalog)
}

/// A listing is judged as a whole, its blank lines between sections included: one fence on
/// each page with an empty line for each blank line, its flat sections and its tail after the
/// page break in it. None of its lines is a pair, a table, a list or a paragraph.
#[test]
fn a_listing_with_blank_lines_and_flat_sections_is_one_fence() {
    let bytes = section_pages();
    common::assert_every_run_in_one_region(&bytes);
    let md = markdown(&read(&bytes));
    // Every line of the listing is written once.
    for (_, line) in SECTIONS.iter().flat_map(|p| p.iter()) {
        if !line.is_empty() {
            assert_eq!(md.matches(line).count(), 1, "{line}:\n{md}");
        }
    }
    for part in SECTIONS {
        let lines: Vec<String> = part
            .iter()
            .map(|(indent, line)| {
                if line.is_empty() {
                    String::new()
                } else {
                    format!("{}{line}", " ".repeat(*indent))
                }
            })
            .collect();
        let fence = format!("```\n{}\n```", lines.join("\n"));
        assert!(
            md.contains(&fence),
            "a part is not one fence:\n{fence}\n\n{md}"
        );
    }
    let (_, pages) = read_engine_pages(&bytes);
    for p in &pages {
        for r in &p.regions.regions {
            let texts = region_texts(p, r);
            let code = texts.iter().any(|t| {
                SECTIONS
                    .iter()
                    .flat_map(|part| part.iter())
                    .any(|(_, line)| !line.is_empty() && t.trim() == *line)
            });
            assert!(
                !code || r.kind.name() == "preformatted",
                "a {} region of the listing: {texts:?}",
                r.kind.name()
            );
        }
    }
}

/// A listing whose list of fields sits deeper under its parent key, between flat lines, with
/// no blank line and no other text between its lines.
pub const NESTED: [(usize, &str); 16] = [
    (0, "target:"),
    (2, "table: final_events"),
    (2, "columns:"),
    (4, "- name: alpha_field   # the key"),
    (6, "type: TEXT"),
    (4, "- name: beta_field    # when it came"),
    (6, "type: TIMESTAMP"),
    (4, "- name: gamma_field   # how many"),
    (6, "type: NUMBER"),
    (4, "- name: delta_field"),
    (6, "type: TEXT"),
    (0, "pipe:"),
    (2, "auto_ingest: true"),
    (2, "schedule: daily"),
    (0, "owner: data_team"),
    (0, "notes: none"),
];

/// One page: a paragraph, [`NESTED`] on a filled background box, a paragraph.
pub fn nested_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    for line in OVER {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 10.0;
    // The background of the listing, as a browser draws it: a filled box with a border.
    let top = y + 12.0;
    let bottom = y - 12.0 * NESTED.len() as f32 + 6.0;
    c += &format!(
        "0.95 g 0.8 G {} {bottom} 400 {} re B 0 g 0 G\n",
        LEFT - 6.0,
        top - bottom
    );
    for (indent, line) in NESTED {
        c += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
        y -= 12.0;
    }
    y -= 12.0;
    c += &show(
        "F1",
        BODY,
        LEFT,
        y,
        "The table keeps every row it was given, in the order of their time.",
    );
    two_pages(&[c])
}

/// The deeper part of a listing stays under its parent: one fence for the whole listing,
/// every line indented from the listing's leftmost line.
#[test]
fn a_nested_list_stays_in_its_listing_with_its_indent() {
    let bytes = nested_page();
    let md = markdown(&read(&bytes));
    let lines: Vec<String> = NESTED
        .iter()
        .map(|(indent, line)| format!("{}{line}", " ".repeat(*indent)))
        .collect();
    let fence = format!("```\n{}\n```", lines.join("\n"));
    assert!(
        md.contains(&fence),
        "the listing is not one fence:\n{fence}\n\n{md}"
    );
    assert_eq!(md.matches("```").count(), 2, "more than one fence:\n{md}");
}

/// One line of a paragraph in parts: each part's text and whether it is in the monospaced
/// face.
type Parts = &'static [(&'static str, bool)];

/// Short code in running text: a path broken over a line end, a key and its value as the
/// only code of a line (the line wraps before a long span that does not fit after it), one-line code between lines of text, and a short listing after a
/// paragraph. Each entry is a paragraph (its lines in parts) or code lines (all in the
/// monospaced face, each with its indentation).
pub enum Piece {
    Text(&'static [Parts]),
    Code(&'static [(usize, &'static str)]),
}

pub const SHORT: [Piece; 9] = [
    Piece::Text(&[
        &[
            (
                "For a test of the pipe, an app could write a message into ",
                false,
            ),
            ("s3://alpha-", true),
        ],
        &[
            ("bucket/beta/{date}/", true),
            (" and the pipe reads it, with the field ", false),
            ("event_kind", true),
        ],
        &[(" set to the name of the event that made it.", false)],
    ]),
    Piece::Text(&[
        &[("The whole file might look like the example (with", false)],
        &[("auto_ingest: true", true), (" ,", false)],
        &[
            (
                "stage: '@alpha_db.beta_schema.gamma_stage_for_events'",
                true,
            ),
            (" and", false),
        ],
        &[
            ("file_format: plain", true),
            ("). The result is the same.", false),
        ],
    ]),
    Piece::Text(&[&[("In the config example, we showed a", false)]]),
    Piece::Code(&[(0, "transform:")]),
    Piece::Text(&[&[("mapping where", false)]]),
    Piece::Code(&[(0, "id: \"GET($1, 'id')\"")]),
    Piece::Text(&[&[("means that the field is read from the message.", false)]]),
    Piece::Text(&[&[("Access is set per column with a policy:", false)]]),
    Piece::Code(&[
        (0, "row_access_policies:"),
        (2, "- name: gamma_policy"),
        (4, "on_column: delta_id"),
    ]),
];

/// One page of [`SHORT`], each piece under the one before it.
pub fn short_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    for piece in &SHORT {
        match piece {
            Piece::Text(lines) => {
                for parts in lines.iter() {
                    let mut x = LEFT;
                    for &(text, mono) in parts.iter() {
                        if mono {
                            c += &show("F3", CODE, x, y, text);
                            x += text.chars().count() as f32 * step;
                        } else {
                            c += &show("F1", BODY, x, y, text);
                            x += helvetica_width(text, BODY);
                        }
                    }
                    y -= 14.0;
                }
            }
            Piece::Code(lines) => {
                for (indent, line) in lines.iter() {
                    c += &show("F3", CODE, LEFT + *indent as f32 * step, y, line);
                    y -= 14.0;
                }
            }
        }
        y -= 8.0;
    }
    two_pages(&[c])
}

/// Monospaced text that is no long listing never reaches the pair and table rules: a line all
/// in the face between lines of text is code, a run in a line of text is a code span, and a
/// span broken over a line end is one span.
#[test]
fn short_code_in_running_text_is_code_and_never_a_table() {
    let bytes = short_page();
    let md = markdown(&read(&bytes));
    for want in [
        "into `s3://alpha-bucket/beta/{date}/` and the pipe",
        "the field `event_kind` set to",
        "(with `auto_ingest: true` , `stage: '@alpha_db.beta_schema.gamma_stage_for_events'` \
         and `file_format: plain`). The result",
        "```\ntransform:\n```",
        "```\nid: \"GET($1, 'id')\"\n```",
        "```\nrow_access_policies:\n  - name: gamma_policy\n    on_column: delta_id\n```",
    ] {
        assert!(md.contains(want), "missing {want:?}:\n{md}");
    }
    for line in md.lines().filter(|l| l.starts_with('|')) {
        for word in [
            "auto_ingest",
            "GET(",
            "transform",
            "s3://",
            "bucket",
            "event_kind",
            "policy",
        ] {
            assert!(!line.contains(word), "a table of the code: {line}\n{md}");
        }
    }
    let (_, pages) = read_engine_pages(&bytes);
    for p in &pages {
        for r in &p.regions.regions {
            assert!(
                !matches!(r.kind.name(), "label_value" | "table" | "totals"),
                "a {} region: {:?}",
                r.kind.name(),
                region_texts(p, r)
            );
        }
    }
}

/// A page with code spans in its text and no line all in the monospaced face: the spans stay
/// spans, the line with a key and its value is no pair.
#[test]
fn spans_on_a_page_without_code_lines_are_no_pairs() {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    if let Piece::Text(lines) = &SHORT[1] {
        for parts in lines.iter() {
            let mut x = LEFT;
            for &(text, mono) in parts.iter() {
                if mono {
                    c += &show("F3", CODE, x, y, text);
                    x += text.chars().count() as f32 * step;
                } else {
                    c += &show("F1", BODY, x, y, text);
                    x += helvetica_width(text, BODY);
                }
            }
            y -= 14.0;
        }
    }
    let md = markdown(&read(&two_pages(&[c])));
    assert!(md.contains("(with `auto_ingest: true` ,"), "{md}");
    for line in md.lines().filter(|l| l.starts_with('|')) {
        assert!(
            !line.contains("auto_ingest"),
            "a pair of the code: {line}\n{md}"
        );
    }
}

/// Lines of running text, each a line of the paragraph they stand in.
const RUNNING: [&str; 2] = [
    "The pipe reads each new file once and keeps a note of the files it has read so far,",
    "so a file that is written again under the same name is not read a second time.",
];

/// A page with running text, short flat code lines between its paragraphs (no listing shaped
/// as code: the use of the face is not proven) and a paragraph with a path broken over a line
/// end and a key in its text.
pub fn unsure_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    let para = |c: &mut String, y: &mut f32| {
        for line in RUNNING {
            *c += &show("F1", BODY, LEFT, *y, line);
            *y -= 14.0;
        }
        *y -= 8.0;
    };
    for code in ["transform:", "id: \"GET($1, 'id')\"", "mode: append"] {
        para(&mut c, &mut y);
        c += &show("F3", CODE, LEFT, y, code);
        y -= 22.0;
    }
    if let Piece::Text(lines) = &SHORT[0] {
        for parts in lines.iter() {
            let mut x = LEFT;
            for &(text, mono) in parts.iter() {
                if mono {
                    c += &show("F3", CODE, x, y, text);
                    x += text.chars().count() as f32 * step;
                } else {
                    c += &show("F1", BODY, x, y, text);
                    x += helvetica_width(text, BODY);
                }
            }
            y -= 14.0;
        }
    }
    two_pages(&[c])
}

/// Where the use of the monospaced face is not proven, its lines are kept as laid out and its
/// runs in lines of text stay plain text: no pair, no table, no code span, no line joined.
#[test]
fn an_unsure_face_is_kept_as_laid_out_and_never_a_table() {
    let bytes = unsure_page();
    let md = markdown(&read(&bytes));
    for line in md.lines().filter(|l| l.starts_with('|')) {
        for word in ["GET(", "transform", "mode", "s3://", "bucket", "event_kind"] {
            assert!(!line.contains(word), "a table of the code: {line}\n{md}");
        }
    }
    assert!(
        md.contains("into s3://alpha-bucket/beta/{date}/ and the pipe"),
        "the path is not plain text of its paragraph:\n{md}"
    );
    assert!(
        !md.contains("`event_kind`"),
        "a code span on an unsure page:\n{md}"
    );
    let (_, pages) = read_engine_pages(&bytes);
    for p in &pages {
        for r in &p.regions.regions {
            let texts = region_texts(p, r);
            let code = texts
                .iter()
                .any(|t| ["transform:", "mode: append"].contains(&t.trim()) || t.contains("GET("));
            assert!(
                !code || r.kind.name() == "spatial",
                "a {} region of a code line: {texts:?}",
                r.kind.name()
            );
        }
    }
}

/// A listing that ends page 1 as code and goes on at the head of page 2, a page whose own use
/// of the face is not proven: the lines that go on are code too.
pub fn continued_pages() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut first = String::new();
    let mut y = 300.0;
    for line in RUNNING {
        first += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 8.0;
    for (indent, line) in [
        (0, "table:"),
        (2, "name: epsilon"),
        (2, "columns: [id, at]"),
    ] {
        first += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
        y -= 12.0;
    }
    first += &show("F1", 8.0, 290.0, 40.0, "Page 1");
    let mut second = String::new();
    let mut y = 780.0;
    for (indent, line) in [
        (0, "policy_list:"),
        (2, "- name: gamma_policy"),
        (4, "on_column: delta_id"),
    ] {
        second += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
        y -= 12.0;
    }
    y -= 10.0;
    for code in [
        "owner: data_team",
        "notes: none",
        "mode: append",
        "level: low",
    ] {
        for line in RUNNING {
            second += &show("F1", BODY, LEFT, y, line);
            y -= 14.0;
        }
        y -= 8.0;
        second += &show("F3", CODE, LEFT, y, code);
        y -= 22.0;
    }
    second += &show("F1", 8.0, 290.0, 40.0, "Page 2");
    two_pages(&[first, second])
}

#[test]
fn a_listing_that_goes_on_from_a_code_page_is_code_on_any_page() {
    let md = markdown(&read(&continued_pages()));
    assert!(
        md.contains("```\npolicy_list:\n  - name: gamma_policy\n    on_column: delta_id\n```"),
        "the lines that go on are not code:\n{md}"
    );
    for line in md.lines().filter(|l| l.starts_with('|')) {
        assert!(
            !line.contains("gamma_policy"),
            "a table of the code: {line}\n{md}"
        );
    }
}

/// The engine's own path (the decisions the metamorphic tests compare) finds the listings that
/// go on over a page break as the read does: the running footer at the foot of page 1 parts no
/// listing, so the listing over it goes on at the head of page 2 and the lines there are code.
/// With the footer not known as running, the last line of page 1 was the footer, no listing
/// went on, and the head of page 2 was kept as laid out on an unsure page.
#[test]
fn the_engine_path_finds_the_listing_edges_with_the_running_lines() {
    use rezzer_read_pdf::layoutregions::{FaceIn, Kind, PrimId};
    let (_, pages) = read_engine_pages(&continued_pages());
    let head = |texts: &[rezzer_read_pdf::layoutregions::TextRun]| {
        texts
            .iter()
            .position(|t| t.text.contains("policy_list:"))
            .expect("the head line") as u32
    };
    // The read: the head of page 2 is in a block of the face.
    let read_head = match &pages[1].input.face {
        FaceIn::Judged(f) => {
            let at = head(&pages[1].input.texts);
            f.blocks.iter().flatten().any(|&i| i == at)
        }
        _ => false,
    };
    assert!(read_head, "the read keeps the head of page 2 as code");
    let inputs: Vec<_> = pages
        .iter()
        .map(|p| {
            let mut input = p.input.clone();
            input.given.clear();
            input.face = FaceIn::Unjudged;
            input
        })
        .collect();
    let at = head(&inputs[1].texts);
    let decided = rezzer_read_pdf::engine_decisions(&inputs, pages[0].tagged);
    let kind = decided[1]
        .iter()
        .find(|(_, prims, _)| prims.contains(&PrimId::Text(at)))
        .map(|(k, ..)| *k);
    assert_eq!(
        kind,
        Some(Kind::Preformatted),
        "the engine path reads the head of page 2"
    );
}

/// A paragraph whose code spans each stand on a filled background box with a thin border drawn
/// as four bars, as a browser draws them; the path is broken over a line end, so it has a box on each line. `box_code` says
/// whether the boxes are drawn.
pub fn boxed_spans_page(box_code: bool) -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    // Flat one-line code between paragraphs: the page's use of the face is not proven.
    for code in ["transform:", "mode: append"] {
        for line in RUNNING {
            c += &show("F1", BODY, LEFT, y, line);
            y -= 14.0;
        }
        y -= 8.0;
        c += &show("F3", CODE, LEFT, y, code);
        y -= 22.0;
    }
    let lines: [&[(&str, bool)]; 4] = [
        &[
            (
                "For a test of the pipe, an app could write a message into ",
                false,
            ),
            ("s3://alpha-", true),
        ],
        &[
            ("bucket/beta/{date}/", true),
            (" with this structure: it includes fields like ", false),
            ("event_kind", true),
        ],
        &[
            ("and ", false),
            ("event_time", true),
            (
                ", and the pipe reads each of them into its own column.",
                false,
            ),
        ],
        &[(
            "The rest of the message is kept as it is, in a column of its own.",
            false,
        )],
    ];
    for parts in lines {
        let mut x = LEFT;
        for &(text, mono) in parts {
            if mono {
                let w = text.chars().count() as f32 * step;
                if box_code {
                    // The background, and its border as four thin filled bars, as a browser's
                    // print engine draws them.
                    let (bx, by, bw, bh) = (x - 1.5, y - 0.25 * CODE, w + 3.0, 1.2 * CODE);
                    c += &format!("0.94 g {bx} {by} {bw} {bh} re f\n");
                    c += &format!(
                        "0.8 g {bx} {by} {bw} 0.5 re f {bx} {} {bw} 0.5 re f \
                         {bx} {by} 0.5 {bh} re f {} {by} 0.5 {bh} re f 0 g\n",
                        by + bh - 0.5,
                        bx + bw - 0.5
                    );
                }
                c += &show("F3", CODE, x, y, text);
                x += w;
            } else {
                c += &show("F1", BODY, x, y, text);
                x += helvetica_width(text, BODY);
            }
        }
        y -= 14.0;
    }
    y -= 8.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    two_pages(&[c])
}

/// The background boxes of code spans are no cells or reading regions: the paragraph reads as
/// one paragraph, with or without them, and no table holds its words. The page's use of the
/// face is unsure, so the code stays plain text.
#[test]
fn code_backgrounds_are_no_table() {
    for box_code in [false, true] {
        let md = markdown(&read(&boxed_spans_page(box_code)));
        if std::env::var_os("SHOW_MD").is_some() {
            println!("{md}");
        }
        for line in md.lines().filter(|l| l.starts_with('|')) {
            for word in ["bucket", "event_kind", "structure", "event_time"] {
                assert!(
                    !line.contains(word),
                    "{box_code}: a table of the paragraph: {line}\n{md}"
                );
            }
        }
        assert!(
            md.contains(
                "write a message into s3://alpha-bucket/beta/{date}/ with this structure: it \
                 includes fields like event_kind and event_time, and the pipe reads"
            ),
            "{box_code}: the paragraph is not one paragraph:\n{md}"
        );
    }
}

/// What stands over a table on a page: two paragraphs and, between them, a listing shaped as
/// code (the face is code on the page), one flat command line and a paragraph with a code span
/// in it (its use is unsure), or nothing in the face.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Head {
    Listing,
    Unsure,
    Plain,
}

/// A table under the paragraphs: its shape and which of its cells are set in the monospaced
/// face.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grid {
    /// Drawn rules around every cell, the names in the face.
    RuledNames,
    /// Drawn rules around every cell, two defaults in the face.
    RuledSome,
    /// Drawn rules around every cell, a word in the face inside the text of a cell: a code
    /// span in a line of text, but in a cell of a grid.
    RuledSpan,
    /// No rules, the names in the face.
    BorderlessNames,
    /// No rules, two defaults in the face.
    BorderlessSome,
    /// Labels in Helvetica, their values in the face a cell gap to the right.
    Pairs,
    /// Rows of three columns all in the face, the amounts flush right.
    AllMono,
}

/// The rows of the table of options: a name, what it means and its default.
const OPTIONS: [(&str, &str, &str); 5] = [
    ("Name", "Meaning", "Default"),
    ("batch_size", "Rows read in one step", "500"),
    ("retry_count", "Tries before the pipe gives up", "3"),
    ("timeout", "Seconds to wait for a file", "30"),
    ("target_table", "Where the rows are written", "events"),
];

/// A page of `head` over the table `grid`, at `scale` and moved by `shift`, with a line of
/// text under it.
fn table_page(head: Head, grid: Grid, scale: f32, shift: (f32, f32)) -> Vec<u8> {
    let at = |x: f32, y: f32| (x * scale + shift.0, y * scale + shift.1);
    let put = |c: &mut String, font: &str, size: f32, x: f32, y: f32, text: &str| {
        let (px, py) = at(x, y);
        *c += &show(font, size * scale, px, py, text);
    };
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    let para = |c: &mut String, y: &mut f32| {
        for line in RUNNING {
            put(c, "F1", BODY, LEFT, *y, line);
            *y -= 14.0;
        }
        *y -= 8.0;
    };
    para(&mut c, &mut y);
    match head {
        Head::Listing => {
            for (indent, line) in [
                (0, "pipe:"),
                (2, "name: load_events"),
                (2, "source:"),
                (4, "stage: gamma_stage"),
                (4, "format: plain"),
                (2, "mode: append"),
            ] {
                put(&mut c, "F3", CODE, LEFT + indent as f32 * step, y, line);
                y -= 12.0;
            }
            y -= 10.0;
        }
        Head::Unsure => {
            put(&mut c, "F3", CODE, LEFT, y, "pipe run load_events");
            y -= 22.0;
            let before = "To stop the pipe for a while, set ";
            put(&mut c, "F1", BODY, LEFT, y, before);
            let x = LEFT + helvetica_width(before, BODY);
            put(&mut c, "F3", CODE, x, y, "paused");
            let x = x + 6.0 * step;
            put(
                &mut c,
                "F1",
                BODY,
                x,
                y,
                " to true and keep the rest of the file.",
            );
            y -= 22.0;
        }
        Head::Plain => {}
    }
    para(&mut c, &mut y);
    y -= 6.0;
    let rule = |c: &mut String, (x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        let (a, b) = at(x0, y0);
        let (d, e) = at(x1, y1);
        *c += &format!("{a} {b} m {d} {e} l S\n");
    };
    match grid {
        Grid::RuledNames
        | Grid::RuledSome
        | Grid::RuledSpan
        | Grid::BorderlessNames
        | Grid::BorderlessSome => {
            let ruled = matches!(grid, Grid::RuledNames | Grid::RuledSome | Grid::RuledSpan);
            let cols = [LEFT, 190.0, 400.0, 500.0];
            let top = y + 12.0;
            for (k, (a, b, d)) in OPTIONS.iter().enumerate() {
                let name_mono = k > 0 && matches!(grid, Grid::RuledNames | Grid::BorderlessNames);
                let default_mono =
                    (k == 2 || k == 4) && matches!(grid, Grid::RuledSome | Grid::BorderlessSome);
                let face = |mono: bool| if mono { ("F3", CODE) } else { ("F1", BODY) };
                let (f, s) = face(name_mono);
                put(&mut c, f, s, cols[0] + 4.0, y, a);
                if grid == Grid::RuledSpan && k == 2 {
                    // "Tries before the pipe gives up" with "pipe" in the face.
                    let before = "Tries before the ";
                    put(&mut c, "F1", BODY, cols[1] + 4.0, y, before);
                    let x = cols[1] + 4.0 + helvetica_width(before, BODY);
                    put(&mut c, "F3", CODE, x, y, "pipe");
                    let x = x + 4.0 * step;
                    put(&mut c, "F1", BODY, x, y, " gives up");
                } else {
                    put(&mut c, "F1", BODY, cols[1] + 4.0, y, b);
                }
                let (f, s) = face(default_mono);
                put(&mut c, f, s, cols[2] + 4.0, y, d);
                if ruled {
                    rule(&mut c, (cols[0], y - 5.0), (cols[3], y - 5.0));
                }
                y -= 18.0;
            }
            if ruled {
                let bottom = y + 18.0 - 5.0;
                rule(&mut c, (cols[0], top), (cols[3], top));
                for x in cols {
                    rule(&mut c, (x, top), (x, bottom));
                }
            }
        }
        Grid::Pairs => {
            for (label, value) in [
                ("Customer:", "Northwind Ltd"),
                ("Order:", "A-1044"),
                ("Carrier:", "Blue Freight"),
                ("Due:", "12.03.2026"),
                ("Total:", "1.250,00"),
            ] {
                put(&mut c, "F1", BODY, LEFT, y, label);
                put(&mut c, "F3", CODE, 200.0, y, value);
                y -= 16.0;
            }
        }
        Grid::AllMono => {
            for (a, q, amt) in [
                ("Item", "Qty", "Amount"),
                ("Widget small", "2", "19.00"),
                ("Widget large", "10", "250.00"),
                ("Freight", "1", "8.50"),
                ("Total", "", "277.50"),
            ] {
                put(&mut c, "F3", CODE, LEFT, y, a);
                if !q.is_empty() {
                    let x = LEFT + (30 - q.len()) as f32 * step;
                    put(&mut c, "F3", CODE, x, y, q);
                }
                let x = LEFT + (45 - amt.len()) as f32 * step;
                put(&mut c, "F3", CODE, x, y, amt);
                y -= 12.0;
            }
        }
    }
    y -= 22.0;
    put(&mut c, "F1", BODY, LEFT, y, RUNNING[0]);
    two_pages(&[c])
}

/// The Markdown of a table page from the table on: from the first word of the table to the
/// end of the body (the line under it included), without the notes.
fn table_part(md: &str, grid: Grid) -> String {
    let first = match grid {
        Grid::Pairs => "Customer",
        Grid::AllMono => "Item",
        _ => "Name",
    };
    let from = md
        .lines()
        .position(|l| l.contains(first))
        .unwrap_or(md.lines().count());
    md.lines()
        .skip(from)
        .take_while(|l| !l.starts_with("## ") && !l.starts_with("> ") && !l.starts_with("[^"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

/// The cells of each row of the table `grid`, in order.
fn grid_rows(grid: Grid) -> Vec<Vec<&'static str>> {
    match grid {
        Grid::Pairs => vec![
            vec!["Customer:", "Northwind Ltd"],
            vec!["Order:", "A-1044"],
            vec!["Carrier:", "Blue Freight"],
            vec!["Due:", "12.03.2026"],
            vec!["Total:", "1.250,00"],
        ],
        Grid::AllMono => vec![
            vec!["Item", "Qty", "Amount"],
            vec!["Widget small", "2", "19.00"],
            vec!["Widget large", "10", "250.00"],
            vec!["Freight", "1", "8.50"],
            vec!["Total", "277.50"],
        ],
        _ => OPTIONS.iter().map(|(a, b, d)| vec![*a, *b, *d]).collect(),
    }
}

/// A table on a page with code reads as the same table does on a page without code: its cells
/// set in the monospaced face are cell text, never code, and never taken from the table. A
/// ruled grid is structure the page states, and so are labels with their values a cell gap
/// apart: both read as without the code. A table without rules may fall back to its lines kept
/// as laid out, with a note; in no case is a row read empty with its values elsewhere.
#[test]
fn a_table_on_a_page_with_code_reads_as_without_the_code() {
    let mut wrong = Vec::new();
    for grid in [
        Grid::RuledNames,
        Grid::RuledSome,
        Grid::RuledSpan,
        Grid::BorderlessNames,
        Grid::BorderlessSome,
        Grid::Pairs,
        Grid::AllMono,
    ] {
        let plain = markdown(&read(&table_page(Head::Plain, grid, 1.0, (0.0, 0.0))));
        let want = table_part(&plain, grid);
        assert!(
            want.lines().any(|l| l.starts_with('|')),
            "{grid:?}: no table without the code:\n{plain}"
        );
        let strict = matches!(
            grid,
            Grid::RuledNames | Grid::RuledSome | Grid::RuledSpan | Grid::Pairs
        );
        for head in [Head::Listing, Head::Unsure] {
            let md = markdown(&read(&table_page(head, grid, 1.0, (0.0, 0.0))));
            let got = table_part(&md, grid);
            if std::env::var_os("SHOW_MD").is_some() {
                println!("===== {head:?} {grid:?}\n{got}");
            }
            let fallback = got.contains("kept as laid out") && got.contains("Needs vision");
            if got != want && (strict || !fallback) {
                wrong.push(format!(
                    "{head:?} {grid:?}: the table reads otherwise with the code:\n{got}\n---- \
                     without it:\n{want}"
                ));
            }
            // Each row whole on one line of the read, the rows in order, no row empty.
            let lines: Vec<&str> = got.lines().collect();
            let mut at = 0;
            for row in grid_rows(grid) {
                match lines[at..].iter().position(|l| {
                    let mut from = 0;
                    row.iter().all(|cell| match l[from..].find(cell) {
                        Some(k) => {
                            from += k + cell.len();
                            true
                        }
                        None => false,
                    })
                }) {
                    Some(k) => at += k + 1,
                    None => {
                        wrong.push(format!(
                            "{head:?} {grid:?}: the row {row:?} is not whole:\n{got}"
                        ));
                        break;
                    }
                }
            }
            if let Some(l) = lines
                .iter()
                .find(|l| l.starts_with('|') && l.split('|').all(|c| c.trim().is_empty()))
            {
                wrong.push(format!("{head:?} {grid:?}: an empty row {l:?}:\n{got}"));
            }
            if head == Head::Listing && !md.contains("```\npipe:\n  name: load_events") {
                wrong.push(format!("{grid:?}: the listing is no code:\n{md}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A table with cells in the monospaced face on a page with code reads the same however the
/// page is drawn: at half and twice the size, and moved.
#[test]
fn a_table_on_a_page_with_code_reads_the_same_however_the_page_is_drawn() {
    for grid in [Grid::RuledSome, Grid::RuledSpan, Grid::Pairs] {
        let want = table_part(
            &markdown(&read(&table_page(Head::Listing, grid, 1.0, (0.0, 0.0)))),
            grid,
        );
        assert!(
            want.lines().any(|l| l.starts_with('|')),
            "{grid:?}: no table:\n{want}"
        );
        for (scale, shift) in [(0.5, (0.0, 0.0)), (2.0, (0.0, 0.0)), (1.0, (-30.0, 45.0))] {
            let md = markdown(&read(&table_page(Head::Listing, grid, scale, shift)));
            assert_eq!(
                table_part(&md, grid),
                want,
                "{grid:?} at {scale} moved by {shift:?}:\n{md}"
            );
        }
    }
}

/// A listing in a drawn frame (one box, no grid of cells) is still code: a frame is no table.
#[test]
fn a_listing_in_a_drawn_frame_is_code() {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 14.0;
    let top = y + 12.0;
    for (indent, line) in [
        (0, "pipe:"),
        (2, "name: load_events"),
        (2, "source:"),
        (4, "stage: gamma_stage"),
        (4, "format: plain"),
        (2, "mode: append"),
    ] {
        c += &show("F3", CODE, LEFT + 6.0 + indent as f32 * step, y, line);
        y -= 12.0;
    }
    let bottom = y + 6.0;
    c += &format!("{} {bottom} {} {} re S\n", LEFT, 300.0, top - bottom);
    y -= 14.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    let md = markdown(&read(&two_pages(&[c])));
    assert!(
        md.contains(
            "```\npipe:\n  name: load_events\n  source:\n    stage: gamma_stage\n    \
             format: plain\n  mode: append\n```"
        ),
        "the framed listing is no code:\n{md}"
    );
    for line in md.lines().filter(|l| l.starts_with('|')) {
        assert!(
            !line.contains("load_events"),
            "a table of the code: {line}\n{md}"
        );
    }
}

/// A page of two columns of running text, with a listing and a line with a code span in the
/// right column, on the baselines of the left one.
pub fn two_column_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let words = [
        "The pipe reads each new file once",
        "and keeps a note of the files it",
        "has read so far, so a file that is",
        "written again under the same name",
        "is not read a second time by it.",
    ];
    let code: [(usize, &str); 6] = [
        (0, "pipe:"),
        (2, "name: load_events"),
        (2, "source:"),
        (4, "stage: gamma_stage"),
        (4, "format: plain"),
        (2, "mode: append"),
    ];
    let mut c = String::new();
    // The right column: text, the listing, text, a line with a span, text.
    let mut right: Vec<(f32, String, &str, f32)> = Vec::new();
    for w in words {
        right.push((0.0, w.to_string(), "F1", BODY));
    }
    for (indent, line) in code {
        right.push((indent as f32 * step, line.to_string(), "F3", CODE));
    }
    for w in words {
        right.push((0.0, w.to_string(), "F1", BODY));
    }
    let mut y = 760.0;
    for k in 0..24 {
        c += &show("F1", BODY, LEFT, y, words[k % words.len()]);
        if let Some((dx, text, face, size)) = right.get(k) {
            c += &show(face, *size, 320.0 + dx, y, text);
        }
        if k == right.len() {
            let before = "To stop it, set ";
            c += &show("F1", BODY, 320.0, y, before);
            let x = 320.0 + helvetica_width(before, BODY);
            c += &show("F3", CODE, x, y, "paused");
            c += &show("F1", BODY, x + 6.0 * step, y, " to true.");
        }
        y -= 14.0;
    }
    two_pages(&[c])
}

/// The page of [`two_column_page`] is judged once: the listing is one fence, the span is
/// inline code, and every run is in exactly one region.
#[test]
fn two_columns_with_code_read_the_code_once() {
    let bytes = two_column_page();
    let md = markdown(&read(&bytes));
    if std::env::var_os("SHOW_MD").is_some() {
        println!("{md}");
    }
    assert!(
        md.contains(
            "```\npipe:\n  name: load_events\n  source:\n    stage: gamma_stage\n    format: \
             plain\n  mode: append\n```"
        ),
        "the listing is not one fence:\n{md}"
    );
    assert!(md.contains("set `paused` to true."), "no code span:\n{md}");
    common::assert_every_run_in_one_region(&bytes);
}

/// A listing in a face of a narrow advance whose lines stand far to the right of each other: a
/// line keeps at most `MAX_PAD` blanks before a piece, so the block grows with its text, not
/// with the width the page draws it over.
#[test]
fn a_far_indent_is_written_as_at_most_max_pad_blanks() {
    use rezzer_read_pdf::layoutregions::segment::mono::MAX_PAD;
    let mut c = String::new();
    let mut y = 760.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 8.0;
    for k in 0..12 {
        c += &show(
            "F3",
            CODE,
            LEFT + 900.0 * k as f32,
            y,
            &format!("name{k}: x"),
        );
        y -= 12.0;
    }
    let bytes = pages_of(&[c], 100, "0 0 14000 842");
    let md = markdown(&read(&bytes));
    assert!(md.contains("```\nname0: x\n"), "no block:\n{md}");
    let longest = md.lines().map(|l| l.chars().count()).max().unwrap_or(0);
    assert!(
        longest <= MAX_PAD + "name11: x".len(),
        "a line of {longest} characters, {} bytes from a file of {}",
        md.len(),
        bytes.len()
    );
}

/// A listing on a drawn background with a bar over it (`gutter` false: a file name in the bar)
/// or a gutter of line numbers beside it (`gutter` true): two drawn boxes that touch, a grid of
/// two cells.
fn boxed_listing(gutter: bool) -> Vec<u8> {
    let step = ADVANCE * CODE;
    let lines: [(usize, &str); 6] = [
        (0, "pipe:"),
        (2, "name: load_events"),
        (2, "source:"),
        (4, "stage: gamma_stage"),
        (4, "format: plain"),
        (2, "mode: append"),
    ];
    let mut c = String::new();
    let mut y = 760.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 20.0;
    let top = y + 12.0;
    let bottom = top - 12.0 * lines.len() as f32 - 4.0;
    let code_x = if gutter { LEFT + 30.0 } else { LEFT + 6.0 };
    if gutter {
        c += &format!("0.9 g {LEFT} {bottom} 24 {} re f 0 g\n", top - bottom);
        c += &format!(
            "0.95 g {} {bottom} 300 {} re f 0 g\n",
            LEFT + 24.0,
            top - bottom
        );
    } else {
        c += &format!("0.9 g {LEFT} {top} 324 16 re f 0 g\n");
        c += &show("F1", BODY, LEFT + 6.0, top + 4.0, "pipe.yaml");
        c += &format!("0.95 g {LEFT} {bottom} 324 {} re f 0 g\n", top - bottom);
    }
    for (k, (indent, line)) in lines.iter().enumerate() {
        if gutter {
            c += &show("F3", CODE, LEFT + 6.0, y, &format!("{}", k + 1));
        }
        c += &show("F3", CODE, code_x + *indent as f32 * step, y, line);
        y -= 12.0;
    }
    y -= 20.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    two_pages(&[c])
}

/// A listing under a bar with its file name, or beside a gutter of line numbers, is still code
/// and no table: the two drawn boxes make a grid of two cells, and the listing fills one.
#[test]
fn a_listing_in_a_box_with_a_bar_or_a_gutter_is_code() {
    for gutter in [false, true] {
        let md = markdown(&read(&boxed_listing(gutter)));
        if std::env::var_os("SHOW_MD").is_some() {
            println!("{md}");
        }
        assert!(
            md.contains("  name: load_events\n  source:\n    stage: gamma_stage\n    format: plain\n  mode: append\n```"),
            "{gutter}: the listing is no code:\n{md}"
        );
        for line in md.lines().filter(|l| l.starts_with('|')) {
            assert!(
                !line.contains("load_events"),
                "{gutter}: a table of the code: {line}\n{md}"
            );
        }
    }
}

/// A page of running text with a listing in the left half and a grid of drawn lines in the
/// right half, beside it: the grid's cells are text in a proportional face, one of them a
/// word in the monospaced face.
pub fn code_beside_grid_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 14.0;
    let top = y + 14.0;
    for (indent, line) in [
        (0, "pipe:"),
        (2, "name: load_events"),
        (2, "source:"),
        (4, "stage: gamma_stage"),
        (4, "format: plain"),
        (2, "mode: append"),
    ] {
        c += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
        y -= 12.0;
    }
    // The grid beside the listing: three rows of two cells, ruled all round.
    let cols = [330.0, 420.0, 520.0];
    let mut row_y = top - 12.0;
    for (k, (a, b)) in [("Name", "Value"), ("Batch", "500"), ("Retry", "three")]
        .iter()
        .enumerate()
    {
        if k == 2 {
            c += &show("F3", CODE, cols[0] + 4.0, row_y, a);
        } else {
            c += &show("F1", BODY, cols[0] + 4.0, row_y, a);
        }
        c += &show("F1", BODY, cols[1] + 4.0, row_y, b);
        row_y -= 20.0;
    }
    let bottom = row_y + 20.0 - 6.0;
    for k in 0..=3 {
        let ry = top - k as f32 * 20.0;
        c += &format!("{} {ry} m {} {ry} l S\n", cols[0], cols[2]);
    }
    for x in cols {
        c += &format!("{x} {top} m {x} {bottom} l S\n");
    }
    y -= 14.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    two_pages(&[c])
}

/// `n` pages, each with running text, a listing and a line with a code span.
fn code_pages(n: usize) -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut contents = Vec::new();
    for _ in 0..n {
        let mut c = String::new();
        let mut y = 760.0;
        for line in RUNNING {
            c += &show("F1", BODY, LEFT, y, line);
            y -= 14.0;
        }
        y -= 8.0;
        for (indent, line) in [
            (0, "pipe:"),
            (2, "name: load_events"),
            (2, "source:"),
            (4, "stage: gamma_stage"),
            (2, "mode: append"),
        ] {
            c += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
            y -= 12.0;
        }
        y -= 10.0;
        let before = "To stop it, set ";
        c += &show("F1", BODY, LEFT, y, before);
        let x = LEFT + helvetica_width(before, BODY);
        c += &show("F3", CODE, x, y, "paused");
        c += &show("F1", BODY, x + 6.0 * step, y, " to true.");
        y -= 14.0;
        for line in RUNNING {
            c += &show("F1", BODY, LEFT, y, line);
            y -= 14.0;
        }
        contents.push(c);
    }
    two_pages(&contents)
}

/// The use of the monospaced face of a page is judged once per page, and every part of the
/// read (the reader's pre-pass, the segmentation, the typers, the blocks) reads that one
/// judgement.
#[cfg(debug_assertions)]
#[test]
fn the_page_face_is_judged_once_per_page() {
    use rezzer_read_pdf::layoutregions::segment::mono::page_face_calls;
    let calls = |bytes: &[u8]| {
        let before = page_face_calls().expect("a debug build counts");
        let md = markdown(&read(bytes));
        (
            page_face_calls().expect("a debug build counts") - before,
            md,
        )
    };
    // One page alone is judged once, so three pages judged three times are judged once each.
    let (one, md) = calls(&code_pages(1));
    assert!(md.contains("```\npipe:\n  name: load_events"), "{md}");
    assert_eq!(one, 1, "judgements of the face of one page");
    let (three, md) = calls(&code_pages(3));
    assert_eq!(
        md.matches("```\npipe:\n  name: load_events").count(),
        3,
        "a listing on each page:\n{md}"
    );
    assert_eq!(three, 3, "judgements of the face for three pages");
}

/// Every run of a page with monospaced text is in exactly one region: pages of a listing over
/// a page break, two columns with code in one, code beside a drawn table, a monospaced data
/// column, code spans in prose, and every file of the corpus with a run in the face.
#[test]
fn every_run_is_in_one_region_on_every_code_page() {
    for (name, bytes) in [
        ("listing pages", listing_pages()),
        ("two columns", two_column_page()),
        ("code beside a grid", code_beside_grid_page()),
        (
            "code over a ruled table",
            table_page(Head::Listing, Grid::RuledSome, 1.0, (0.0, 0.0)),
        ),
        (
            "a monospaced data column",
            table_page(Head::Plain, Grid::BorderlessNames, 1.0, (0.0, 0.0)),
        ),
        (
            "monospaced amounts",
            table_page(Head::Plain, Grid::AllMono, 1.0, (0.0, 0.0)),
        ),
        ("spans in prose", short_page()),
        ("spans on an unsure page", unsure_page()),
        ("spans and a block", page(Mono::Flag, 1.0, (0.0, 0.0))),
    ] {
        eprintln!("{name}");
        common::assert_every_run_in_one_region(&bytes);
    }
    let dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/corpus/pdf");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("the corpus")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
        .collect();
    files.sort();
    let mut seen = Vec::new();
    for path in files {
        let bytes = std::fs::read(&path).expect("a corpus file");
        let (_, pages) = read_engine_pages(&bytes);
        // A page with a run in the face, its running header and footer aside, has a face.
        if pages.iter().any(|p| {
            matches!(
                p.input.face,
                rezzer_read_pdf::layoutregions::FaceIn::Judged(_)
            )
        }) {
            common::assert_every_run_in_one_region(&bytes);
            seen.push(path.file_name().map(|n| n.to_string_lossy().to_string()));
        }
    }
    // The one file of the corpus with a monospaced face: a corpus change that drops it is
    // seen here.
    assert!(
        seen.contains(&Some("mustang-gnuaccounting-invoice-508.pdf".to_string())),
        "{seen:?}"
    );
}

/// A piece of a tagged element: its font, size, place and text.
type TaggedPiece = (&'static str, f32, f32, f32, String);

/// A tagged page of running text with a line that holds a code span, and an element with
/// ActualText over a word in Helvetica and two lines in the monospaced face under it: the
/// ActualText stands for all three, so the flow keeps the word with the ActualText as its text
/// and drops the two lines. `actual` says whether the element has the ActualText; without it
/// the two lines are flat lines in the face that leave the page's use of the face unsure.
pub fn tagged_actual_text_page(actual: bool) -> Vec<u8> {
    let step = ADVANCE * CODE;
    // Each element: whether it has the ActualText, and its pieces.
    let mut elems: Vec<(bool, Vec<TaggedPiece>)> = Vec::new();
    let mut y = 760.0;
    for line in RUNNING {
        elems.push((false, vec![("F1", BODY, LEFT, y, line.to_string())]));
        y -= 14.0;
    }
    y -= 8.0;
    elems.push((
        actual,
        vec![
            ("F1", BODY, LEFT, y, "Sample".to_string()),
            ("F3", CODE, LEFT, y - 14.0, "run --quiet".to_string()),
            ("F3", CODE, LEFT, y - 36.0, "run --loud".to_string()),
        ],
    ));
    y -= 58.0;
    let before = "To stop the pipe for a while, set ";
    let x = LEFT + helvetica_width(before, BODY);
    elems.push((
        false,
        vec![
            ("F1", BODY, LEFT, y, before.to_string()),
            ("F3", CODE, x, y, "paused".to_string()),
            (
                "F1",
                BODY,
                x + 6.0 * step,
                y,
                " to true and keep the rest of the file.".to_string(),
            ),
        ],
    ));
    y -= 22.0;
    for line in RUNNING {
        elems.push((false, vec![("F1", BODY, LEFT, y, line.to_string())]));
        y -= 14.0;
    }

    tagged_file(&[elems])
}

/// A tagged file of the pages `pages`: each page its elements, each element a paragraph
/// (`P`) with whether it has the ActualText `Sample command`, and its pieces, each in its own
/// marked content.
fn tagged_file(pages: &[Vec<(bool, Vec<TaggedPiece>)>]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let (flags, widths) = Mono::Flag.font();
    let desc = b.add(format!(
        "<< /Type /FontDescriptor /FontName /QWERTY+CodeFace /Flags {flags} \
         /FontBBox [0 -200 600 800] /ItalicAngle 0 /Ascent 800 /Descent -200 \
         /CapHeight 700 /StemV 80 >>"
    ));
    let widths: Vec<String> = widths.iter().map(u32::to_string).collect();
    let mono_font = b.add(format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /QWERTY+CodeFace /FirstChar 32 \
         /LastChar 126 /Widths [{}] /FontDescriptor {desc} 0 R /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    ));
    let root = b.reserve();
    let doc = b.reserve();
    let mut all = Vec::new();
    let mut kids = Vec::new();
    let mut nums = String::new();
    for (n, elems) in pages.iter().enumerate() {
        let kid = b.reserve();
        let mut c = String::new();
        let mut parents = String::new();
        let mut mcid = 0;
        for (actual, pieces) in elems {
            let mut ids = Vec::new();
            for (f, size, x, y, text) in pieces {
                c += &format!(
                    "/P <</MCID {mcid}>> BDC BT /{f} {size} Tf {x} {y} Td ({}) Tj ET EMC\n",
                    lit(text)
                );
                ids.push(mcid.to_string());
                mcid += 1;
            }
            let alt = if *actual {
                " /ActualText (Sample command)"
            } else {
                ""
            };
            let e = b.add(format!(
                "<< /Type /StructElem /S /P /P {doc} 0 R /Pg {kid} 0 R /K [{}]{alt} >>",
                ids.join(" ")
            ));
            // The parent tree names the element of each marked content by its MCID.
            for _ in pieces {
                parents += &format!("{e} 0 R ");
            }
            all.push(e);
        }
        let cs = b.stream("", c.as_bytes());
        b.set(
            kid,
            format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents {n} \
                 /Resources << /Font << /F1 {font} 0 R /F3 {mono_font} 0 R >> >> \
                 /Contents {cs} 0 R >>"
            ),
        );
        nums += &format!("{n} [{parents}] ");
        kids.push(format!("{kid} 0 R"));
    }
    let refs: String = all.iter().map(|r| format!("{r} 0 R ")).collect();
    b.set(
        doc,
        format!("<< /Type /StructElem /S /Document /P {root} 0 R /K [{refs}] >>"),
    );
    b.set(
        root,
        format!("<< /Type /StructTreeRoot /K {doc} 0 R /ParentTree << /Nums [{nums}] >> >>"),
    );
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        ),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

/// The use of the face is judged on the runs the read keeps. On a tagged page whose ActualText
/// stands for two flat lines in the face, those lines are not in the flow: the page's code is
/// the span in its text, so the span is code, as on the page without those lines. Before, the
/// reader judged the lines it then dropped (unsure, no spans) while the engine judged the flow
/// (code), and the two disagreed on the span. Without the ActualText the lines stay, the use
/// is unsure and the span is plain text.
#[test]
fn the_face_is_judged_on_the_runs_the_read_keeps() {
    let md = markdown(&read(&tagged_actual_text_page(true)));
    assert!(md.contains("Sample command"), "the ActualText:\n{md}");
    assert!(
        !md.contains("run --quiet"),
        "a line the ActualText stands for:\n{md}"
    );
    assert!(md.contains("set `paused` to true"), "no code span:\n{md}");
    let (_, pages) = read_engine_pages(&tagged_actual_text_page(true));
    let face = pages[0].input.face.clone();
    assert!(
        matches!(
            &face,
            rezzer_read_pdf::layoutregions::FaceIn::Judged(f)
                if f.face == rezzer_read_pdf::layoutregions::segment::mono::Face::Code
        ),
        "{face:?}"
    );
    let md = markdown(&read(&tagged_actual_text_page(false)));
    assert!(
        md.contains("run --quiet"),
        "the lines without ActualText:\n{md}"
    );
    assert!(
        !md.contains("`paused`"),
        "a code span on an unsure page:\n{md}"
    );
}

/// Two tagged pages. Page 1 ends with three lines in the face, indented on the grid of the
/// face: with `actual` in one element with the ActualText `Sample command` (the read keeps
/// its first line with that text and drops the other two), else each line in its own element. Page 2 starts with two flat lines in
/// the face, then running text and a line with a code span.
fn tagged_break_pages(actual: bool) -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut first: Vec<(bool, Vec<TaggedPiece>)> = Vec::new();
    let mut y = 300.0;
    for line in RUNNING {
        first.push((false, vec![("F1", BODY, LEFT, y, line.to_string())]));
        y -= 14.0;
    }
    y -= 10.0;
    let mut foot = Vec::new();
    for (indent, line) in [
        (0.0, "pipe:"),
        (2.0, "name: load_events"),
        (4.0, "stage: gamma"),
    ] {
        foot.push(("F3", CODE, LEFT + indent * step, y, line.to_string()));
        y -= 12.0;
    }
    // With the ActualText the three lines are one element; without it each line is one.
    if actual {
        first.push((true, foot));
    } else {
        first.extend(foot.into_iter().map(|p| (false, vec![p])));
    }
    let mut second: Vec<(bool, Vec<TaggedPiece>)> = Vec::new();
    let mut y = 780.0;
    for (indent, line) in [(2.0, "mode: append"), (0.0, "done: true")] {
        second.push((
            false,
            vec![("F3", CODE, LEFT + indent * step, y, line.to_string())],
        ));
        y -= 12.0;
    }
    y -= 12.0;
    for line in RUNNING {
        second.push((false, vec![("F1", BODY, LEFT, y, line.to_string())]));
        y -= 14.0;
    }
    let before = "To stop the pipe for a while, set ";
    let x = LEFT + helvetica_width(before, BODY);
    second.push((
        false,
        vec![
            ("F1", BODY, LEFT, y, before.to_string()),
            ("F3", CODE, x, y, "paused".to_string()),
            (
                "F1",
                BODY,
                x + 6.0 * step,
                y,
                " to true and keep the rest of the file.".to_string(),
            ),
        ],
    ));
    tagged_file(&[first, second])
}

/// The listing edges are found on the runs the read keeps. Lines in the face at the foot of a
/// page that an ActualText stands for are no part of a listing: the flat lines at the head of
/// the next page do not go on from them, the use of the face there is unsure, and the code
/// span in its text stays plain text. Without the ActualText the foot is a listing, the lines
/// at the head go on from it as code and the page's face is code.
#[test]
fn a_listing_goes_on_over_a_break_only_from_the_runs_the_read_keeps() {
    use rezzer_read_pdf::layoutregions::FaceIn;
    use rezzer_read_pdf::layoutregions::segment::mono::Face;
    // The use of the face of page 2, and whether its head lines are in a block.
    let page_two = |bytes: &[u8]| {
        let (_, pages) = read_engine_pages(bytes);
        let p = &pages[1];
        match &p.input.face {
            FaceIn::Judged(f) => {
                let head = f
                    .blocks
                    .iter()
                    .flatten()
                    .any(|&i| p.input.texts[i as usize].text.contains("mode: append"));
                (Some(f.face), head)
            }
            _ => (None, false),
        }
    };
    let bytes = tagged_break_pages(true);
    let md = markdown(&read(&bytes));
    assert!(md.contains("Sample command"), "the ActualText:\n{md}");
    assert_eq!(
        page_two(&bytes),
        (Some(Face::Unsure), false),
        "the head of page 2 goes on from lines the ActualText stands for"
    );
    assert!(
        md.contains("set paused to true"),
        "a code span on a page whose use of the face is unsure:\n{md}"
    );
    let bytes = tagged_break_pages(false);
    let md = markdown(&read(&bytes));
    assert_eq!(
        page_two(&bytes),
        (Some(Face::Code), true),
        "the listing that goes on over the break"
    );
    // The tags give each line a paragraph of its own, so the lines read as the tags say.
    assert!(md.contains("mode: append"), "{md}");
    // The face of page 2 is code, so its code span is one: the head lines that go on from the
    // listing count for code, not for data, whatever class the tags give their runs.
    assert!(
        md.contains("set `paused` to true"),
        "a code span on a page whose use of the face is code:\n{md}"
    );
}

/// The pages of the measured set `code` (`tests/corpus/code`), each with its file name: a
/// listing with indentation and a paragraph with code spans, the same page with each span
/// drawn in two runs, a listing over a page break, a code page over a ruled table with names
/// in the monospaced face, a page whose use of the face is unsure, a page of data rows all in
/// the face, and a form of labels with their values in the face.
fn measured_pages() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("code-block.pdf", page(Mono::Flag, 1.0, (0.0, 0.0))),
        (
            "code-split-spans.pdf",
            page_with(
                Mono::Flag,
                Shape {
                    split_spans: true,
                    ..Shape::default()
                },
            ),
        ),
        ("code-listing-break.pdf", listing_pages()),
        (
            "code-ruled-table.pdf",
            table_page(Head::Listing, Grid::RuledNames, 1.0, (0.0, 0.0)),
        ),
        ("code-unsure.pdf", unsure_page()),
        (
            "code-data-rows.pdf",
            table_page(Head::Plain, Grid::AllMono, 1.0, (0.0, 0.0)),
        ),
        (
            "code-data-form.pdf",
            table_page(Head::Plain, Grid::Pairs, 1.0, (0.0, 0.0)),
        ),
    ]
}

/// The measured set `code` is the files [`measured_pages`] writes, kept in
/// `tests/corpus/code` so that the reader of any commit reads the same files (see
/// `scripts/measure/scorecard.sh`); their facts are written by hand in `tests/scorecard/code`.
/// The files are CC0. With `REZZER_WRITE_CODE_PAGES` set, this test writes them instead.
#[test]
fn the_measured_code_pages_are_what_the_generators_write() {
    let dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/corpus/code");
    let write = std::env::var_os("REZZER_WRITE_CODE_PAGES").is_some();
    let mut names = Vec::new();
    for (name, bytes) in measured_pages() {
        let path = dir.join(name);
        if write {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &bytes).unwrap();
        } else {
            let kept = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(
                kept == bytes,
                "{name} differs from what its generator writes: write the set again and \
                 check its facts"
            );
        }
        names.push(name.to_string());
    }
    // No other file is in the set.
    let mut found: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    names.sort();
    assert_eq!(found, names);
}

/// Three pages of running text, each with a running footer set in the monospaced face (a form
/// number at the foot of each page), and with `listing` a listing shaped as code on each page
/// between its paragraphs. The text of each page stands lower than on the page before, and
/// each listing names its own stage, so that only the footer repeats.
fn footer_pages(listing: bool) -> Vec<u8> {
    let step = ADVANCE * CODE;
    let pages: Vec<String> = ["alpha", "beta", "gamma"]
        .iter()
        .enumerate()
        .map(|(k, stage)| {
            let mut c = String::new();
            let mut y = 760.0 - 90.0 * k as f32;
            let (first, last): (&[&str], &[&str]) = if k % 2 == 0 {
                (&RUNNING, &OVER)
            } else {
                (&OVER, &RUNNING)
            };
            for line in first {
                c += &show("F1", BODY, LEFT, y, line);
                y -= 14.0;
            }
            if listing {
                y -= 8.0;
                for (indent, line) in [
                    (0, "pipe:".to_string()),
                    (2, format!("name: load_{stage}")),
                    (2, "source:".to_string()),
                    (4, format!("stage: {stage}_stage")),
                ] {
                    c += &show("F3", CODE, LEFT + indent as f32 * step, y, &line);
                    y -= 12.0;
                }
            }
            y -= 8.0;
            for line in last {
                c += &show("F1", BODY, LEFT, y, line);
                y -= 14.0;
            }
            c += &show("F3", CODE, LEFT, 40.0, "QWERTY-0042 R7");
            c
        })
        .collect();
    pages_of(&pages, 600, "0 0 595 842")
}

/// The family key of a run names its family, never its face: on a code page the listing's runs
/// stay in the monospaced face and the running footer in the same font leaves it, and both
/// carry one key, so the engine (which takes runs out of the face by their kind alone) sees one
/// family on the read's path and on the path of the engine alone. A key with the face in it
/// would part the footer from its family on one path only.
#[test]
fn a_run_that_leaves_the_face_keeps_the_key_of_its_family() {
    use rezzer_read_pdf::layoutregions::FontKind;
    let (_, pages) = read_engine_pages(&footer_pages(true));
    for (n, p) in pages.iter().enumerate() {
        let texts = &p.input.texts;
        let footer = texts
            .iter()
            .find(|t| t.text.contains("QWERTY-0042"))
            .expect("the footer");
        let listing = texts
            .iter()
            .find(|t| t.text.contains("pipe:"))
            .expect("the listing");
        assert_eq!(footer.font_kind, FontKind::Unknown, "page {}", n + 1);
        assert_eq!(listing.font_kind, FontKind::Monospace, "page {}", n + 1);
        assert_eq!(footer.font, listing.font, "page {}", n + 1);
    }
}

/// A running header or footer set in the monospaced face says nothing of the page's use of the
/// face: the engine leaves it out of its one judgement, on the read's path and on the path of
/// the engine alone (a page handed in unjudged, its footer in the face as the file draws it).
/// On a page whose only run in the face is its footer the page has no face; on a code page the
/// footer does not make the face less sure.
#[test]
fn a_running_footer_in_the_face_is_left_out_of_the_judgement_on_both_paths() {
    use rezzer_read_pdf::layoutregions::segment::mono::Face;
    use rezzer_read_pdf::layoutregions::{FaceIn, FontKind, PrimId};
    for (listing, want) in [(false, None), (true, Some(Face::Code))] {
        let (_, pages) = read_engine_pages(&footer_pages(listing));
        let read: Vec<Option<Face>> = pages
            .iter()
            .map(|p| match &p.input.face {
                FaceIn::Judged(f) => Some(f.face),
                _ => None,
            })
            .collect();
        assert_eq!(read, vec![want; 3], "the read, listing {listing}");
        let inputs: Vec<_> = pages
            .iter()
            .map(|p| {
                let mut input = p.input.clone();
                input.given.clear();
                input.face = FaceIn::Unjudged;
                for t in &mut input.texts {
                    if t.text.contains("QWERTY-0042") {
                        t.font_kind = FontKind::Monospace;
                    }
                }
                input
            })
            .collect();
        let alone = rezzer_read_pdf::engine_faces(&inputs, pages[0].tagged);
        assert_eq!(alone, read, "the engine alone, listing {listing}");
        // The page each path reads on after the judgement: the footer's runs leave the face
        // on both, before the lines and segments are made, so no later step reads them as in
        // the face on one path only.
        let [_, facts] = rezzer_read_pdf::engine_facts_by_order(&inputs, pages[0].tagged);
        let index = rezzer_read_pdf::layoutregions::typers::FileIndex::new(&facts);
        for (n, (input, p)) in inputs.iter().zip(&pages).enumerate() {
            let running = index.running_lines(&input.texts, input.size[1]);
            assert!(
                !running.is_empty(),
                "page {}: the footer is a running line",
                n + 1
            );
            let on = rezzer_read_pdf::layoutregions::segment::mono::judge_page(
                input,
                Default::default(),
                &running,
            );
            let kinds = |texts: &[rezzer_read_pdf::layoutregions::TextRun]| {
                texts.iter().map(|t| t.font_kind).collect::<Vec<_>>()
            };
            assert_eq!(
                kinds(&on.texts),
                kinds(&p.input.texts),
                "page {}, listing {listing}",
                n + 1
            );
        }
        // And the same regions on both paths.
        let regions = |kinds: Vec<(String, Vec<PrimId>)>| {
            let mut v: Vec<(String, Vec<PrimId>)> = kinds
                .into_iter()
                .map(|(k, mut p)| {
                    p.sort_unstable();
                    (k, p)
                })
                .collect();
            v.sort();
            v
        };
        let decided = rezzer_read_pdf::engine_decisions(&inputs, pages[0].tagged);
        for (n, p) in pages.iter().enumerate() {
            let of_read = regions(
                p.regions
                    .regions
                    .iter()
                    .map(|r| (r.kind.name().to_string(), r.prims.clone()))
                    .collect(),
            );
            let of_engine = regions(
                decided[n]
                    .iter()
                    .map(|(k, prims, _)| (k.name().to_string(), prims.clone()))
                    .collect(),
            );
            assert_eq!(of_engine, of_read, "page {}, listing {listing}", n + 1);
        }
    }
}

/// A page with a listing and, under it, a ruled grid of examples: a frame with a head row
/// `Rule | Gives | Kind`, the boxes of the last two columns ruled row by row and the first
/// column open (no rule across it). Each example is a word and a line of code after it, set
/// token by token, the keyword in the bold face (a highlighted listing: one run per colour),
/// so the page's face marks the lines as code. The lines of the open column stand in rows of
/// two grid rows, so the grid parts one drawn cell and is refused quietly.
fn refused_grid_of_code_page() -> Vec<u8> {
    let step = ADVANCE * CODE;
    let mut c = String::new();
    let mut y = 760.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    y -= 10.0;
    for (indent, line) in [
        (0, "pipe:"),
        (2, "name: load_events"),
        (2, "source:"),
        (4, "stage: gamma_stage"),
        (4, "format: plain"),
        (2, "mode: append"),
    ] {
        c += &show("F3", CODE, LEFT + indent as f32 * step, y, line);
        y -= 12.0;
    }
    y -= 20.0;
    let (left, mid, far, right) = (LEFT, LEFT + 200.0, LEFT + 290.0, LEFT + 380.0);
    let top = y;
    let rows = 5;
    let pitch = 18.0;
    let bottom = top - pitch * rows as f32;
    c += "0.5 w ";
    for ry in [top, top - pitch, bottom] {
        c += &format!("{left} {ry} m {right} {ry} l S ");
    }
    for k in 2..rows {
        let ry = top - pitch * k as f32;
        c += &format!("{mid} {ry} m {right} {ry} l S ");
    }
    for x in [left, mid, far, right] {
        c += &format!("{x} {bottom} m {x} {top} l S ");
    }
    c += "\n";
    let base = |k: usize| top - pitch * k as f32 - 12.0;
    c += &show("F1", BODY, left + 6.0, base(0), "Rule");
    c += &show("F1", BODY, mid + 6.0, base(0), "Gives");
    c += &show("F1", BODY, far + 6.0, base(0), "Kind");
    for (k, (name, value, gives)) in [
        ("alpha", "1", "one"),
        ("gamma", "2", "two"),
        ("delta", "3", "three"),
        ("theta", "4", "four"),
    ]
    .iter()
    .enumerate()
    {
        let yy = base(k + 1);
        c += &show("F1", BODY, left + 6.0, yy, "Write");
        let at = left + 6.0 + helvetica_width("Write ", BODY);
        c += &show("F4", CODE, at, yy, "set");
        c += &show(
            "F3",
            CODE,
            at + 4.0 * step,
            yy,
            &format!("{name} = {value}"),
        );
        c += &show("F1", BODY, mid + 6.0, yy, gives);
        c += &show("F1", BODY, far + 6.0, yy, "plain");
    }
    y = bottom - 24.0;
    for line in RUNNING {
        c += &show("F1", BODY, LEFT, y, line);
        y -= 14.0;
    }
    pages_with(&[c], 600, "0 0 595 842", true)
}

/// Code in a ruled grid that is refused quietly (its rows would part the lines of one drawn
/// cell) keeps its code mark: its lines are code, never cut into cells at the gaps their
/// tokens share, and every token stands once. The grid is kept as one laid-out fence, its head
/// row and its rows together, aligned: each head stands over its column, and the plain cells
/// of the rows are no code.
#[test]
fn code_in_a_quietly_refused_grid_is_never_cut_at_its_token_gaps() {
    let md = markdown(&read(&refused_grid_of_code_page()));
    if std::env::var_os("SHOW_MD").is_some() {
        println!("{md}");
    }
    assert!(
        md.contains("would part the lines of one drawn cell"),
        "the grid is not refused as parting a drawn cell:\n{md}"
    );
    for name in ["alpha = 1", "gamma = 2", "delta = 3", "theta = 4"] {
        let lines: Vec<&str> = md.lines().filter(|l| l.contains(name)).collect();
        let [line] = lines[..] else {
            panic!("{name} stands {} times:\n{md}", lines.len());
        };
        let before = &line[..line.find(name).unwrap_or(0)];
        assert!(
            before.contains("set") && !before[before.rfind("set").unwrap_or(0)..].contains('|'),
            "the code line of {name} is cut into cells: {line}\n{md}"
        );
        let at = md.lines().position(|l| l.contains(name)).unwrap_or(0);
        let fence = md.lines().take(at).filter(|l| l.starts_with("```")).last();
        assert_eq!(
            fence,
            Some("```text"),
            "the row of {name} is not kept as laid out with the grid:\n{md}"
        );
    }
    // The head row stands in the same fence, each head over its column.
    let lines: Vec<&str> = md.lines().collect();
    let head = lines
        .iter()
        .position(|l| l.contains("Rule") && l.contains("Gives") && l.contains("Kind"))
        .unwrap_or_else(|| panic!("the head row is not one line:\n{md}"));
    let first = lines
        .iter()
        .position(|l| l.contains("alpha = 1"))
        .unwrap_or(0);
    assert!(
        head < first && !lines[head..first].iter().any(|l| l.starts_with("```")),
        "the head row stands apart from its rows:\n{md}"
    );
    let column = |line: &str, word: &str| line.find(word).map(|b| line[..b].chars().count());
    for (k, (gives, kind)) in [("one", "plain"), ("two", "plain"), ("three", "plain")]
        .iter()
        .enumerate()
    {
        let row = lines
            .iter()
            .find(|l| l.contains(["alpha = 1", "gamma = 2", "delta = 3"][k]))
            .copied()
            .unwrap_or_default();
        assert_eq!(
            column(row, gives),
            column(lines[head], "Gives"),
            "{gives} does not stand under Gives:\n{md}"
        );
        assert_eq!(
            column(row, kind),
            column(lines[head], "Kind"),
            "{kind} does not stand under Kind:\n{md}"
        );
    }
}
