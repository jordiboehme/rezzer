// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Code in a monospaced face on a page whose body is set in a proportional one: a block of
//! indented YAML with comments and a block scalar of SQL, and short statements inside the
//! lines of a paragraph. The page is written as a browser prints a page of documentation: the
//! body in Helvetica, the code in a font with a subset name that says nothing of its kind, so
//! the kind comes from the font's flags or its widths. All names are invented.

mod common;

use common::{Builder, helvetica_width, markdown, read, read_engine_pages, region_texts};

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

/// The page: a paragraph, the code block, a paragraph with code in its lines and a last
/// paragraph, at `scale` (1 is A4) and moved by `(dx, dy)`.
pub fn page(mono: Mono, scale: f32, (dx, dy): (f32, f32)) -> Vec<u8> {
    let at = |x: f32, y: f32| (x * scale + dx, y * scale + dy);
    let body = BODY * scale;
    let code = CODE * scale;
    let mut c = String::new();
    let mut y = 760.0;
    for line in OVER {
        let (x, yy) = at(LEFT, y);
        c += &show("F1", body, x, yy, line);
        y -= 14.0;
    }
    y -= 10.0;
    for (indent, line) in YAML {
        let (x, yy) = at(LEFT + indent as f32 * ADVANCE * CODE, y);
        c += &show("F3", code, x, yy, line);
        y -= 12.0;
    }
    y -= 12.0;
    for parts in INLINE {
        let mut x = LEFT;
        for &(text, mono) in parts {
            let (px, py) = at(x, y);
            if mono {
                c += &show("F3", code, px, py, text);
                x += text.chars().count() as f32 * ADVANCE * CODE;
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
    let content = b.stream("", c.as_bytes());
    let (w, h) = (595.0 * scale, 842.0 * scale);
    let kid = b.add(format!(
        "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R /F3 {mono_font} 0 R >> >> \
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
/// `cargo test --test code_blocks -- --ignored --nocapture trace`.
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
/// `CENSUS_DIR=<dir> cargo test --test code_blocks -- --ignored --nocapture census`.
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
            let mut lines: std::collections::BTreeMap<u32, Vec<&str>> = Default::default();
            for t in p.input.texts.iter().filter(|t| t.font_kind == mono_kind) {
                lines.entry(t.line).or_default().push(&t.text);
            }
            for (l, texts) in lines.iter().take(12) {
                println!("    {l}: {texts:?}");
            }
        }
    }
}
