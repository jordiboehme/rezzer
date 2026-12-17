// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rezzer_model::{
    Align, Anchor, Annotation, Asset, Block, CalloutKind, Cell, Completeness, Confidence,
    Detection, Document, Edge, Embedded, Event as TimelineEvent, FormatId, Formula, FormulaKind,
    Graph, Inline, Loss, LossReason, Node, OutlineEntry, Overview, OverviewPart, Parameter,
    ReaderInfo, Role, Rule, SectionKind, Severity, SourceInfo, StatusColor, TaskState, Value,
};
use rezzer_render::{
    Link, OutputSection, RenderOptions, UnitMeta, paginate, render, render_overview, source_date,
};

fn source() -> SourceInfo {
    SourceInfo {
        path: Some("/data/report.md".into()),
        name: "report.md".into(),
        sha256: "abc123".into(),
        size: 42,
        format: FormatId::Markdown,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "extension .md and text".into(),
        },
        modified: Some("2026-01-05T10:00:00Z".into()),
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: Some("utf-8".into()),
        reader: Some(ReaderInfo {
            id: "markdown".into(),
            version: "0.1.0".into(),
        }),
    }
}

fn doc() -> Document {
    Document::new(source())
}

fn opts() -> RenderOptions {
    RenderOptions {
        sections: None,
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        archive_ref: None,
        math: true,
        ..RenderOptions::default()
    }
}

fn txt(text: &str) -> Inline {
    Inline::Text {
        text: text.into(),
        emphasis: false,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    }
}

fn para(text: &str) -> Block {
    Block::Paragraph {
        inlines: vec![txt(text)],
        role: None,
        anchor: None,
    }
}

fn body_of(blocks: Vec<Block>) -> String {
    let mut d = doc();
    d.body = blocks;
    render(&d, Completeness::Complete, &opts())
}

/// The part after the frontmatter.
fn after_frontmatter(md: &str) -> &str {
    let rest = md.strip_prefix("---\n").expect("frontmatter");
    let end = rest.find("\n---\n").expect("frontmatter end");
    &rest[end + 5..]
}

fn frontmatter_of(md: &str) -> &str {
    let rest = md.strip_prefix("---\n").expect("frontmatter");
    let end = rest.find("\n---\n").expect("frontmatter end");
    &rest[..end + 1]
}

fn loss(location: &str, what: &str, why: LossReason, severity: Severity) -> Loss {
    Loss {
        location: location.into(),
        what: what.into(),
        why,
        severity,
    }
}

fn formula(anchor: &str, expr: &str, refs: &[&str], pattern: Option<&str>) -> Formula {
    Formula {
        anchor: Anchor(anchor.into()),
        expression: expr.into(),
        dialect: "excel".into(),
        references: refs.iter().map(|r| Anchor((*r).into())).collect(),
        cached: None,
        role: Some(Role::Result),
        pattern: pattern.map(Into::into),
        latex: None,
        note: None,
        kind: None,
        range: None,
        original: None,
    }
}

fn node(id: &str, label: &str) -> Node {
    Node {
        id: id.into(),
        label: label.into(),
        kind: None,
        anchor: None,
    }
}

fn edge(from: &str, to: &str, kind: &str) -> Edge {
    Edge {
        from: from.into(),
        to: to.into(),
        kind: kind.into(),
        anchor: None,
    }
}

#[test]
fn frontmatter_key_order() {
    let mut d = doc();
    d.source.created = Some("2025-11-29T07:00:00Z".into());
    d.source.downloaded_from = Some("https://example.org/report.md".into());
    d.source.file_tags = vec!["Red".into(), "Work Items".into()];
    d.properties.title = Some("Report".into());
    d.properties.description = Some("A test".into());
    d.properties.keywords = vec!["alpha".into(), "beta".into()];
    d.properties.authors = vec!["Ann \"A\"".into(), "Bob".into()];
    d.properties.language = Some("de".into());
    d.properties.created = Some(Value::DateTime {
        value: "2025-11-30T08:00:00Z".into(),
    });
    d.properties.modified = Some(Value::Date {
        value: "2025-12-01".into(),
    });
    d.properties.facts.pages = Some(3);
    d.losses.push(loss(
        "page 1",
        "a picture",
        LossReason::Unsupported,
        Severity::Info,
    ));
    let mut o = opts();
    o.archive_ref = Some("rezzer://sha256/abc123/report.md".into());
    o.table_style = rezzer_render::TableStyle::Records;
    o.parts = Some(4);
    let md = render(&d, Completeness::Partial, &o);
    let expected = "---\n\
type: source\n\
title: \"Report\"\n\
description: \"A test\"\n\
resource: \"/data/report.md\"\n\
tags: [\"rezzer\", \"markdown\", \"alpha\", \"beta\", \"red\", \"work-items\"]\n\
generated: { by: rezzer/0.1.0, at: 2026-10-20T12:00:00Z }\n\
source_date: 2025-12-01\n\
temporal_confidence: explicit\n\
sources: [\"rezzer://sha256/abc123/report.md\"]\n\
status: stable\n\
source_sha256: \"abc123\"\n\
source_size: 42\n\
file_created: 2025-11-29T07:00:00Z\n\
file_modified: 2026-01-05T10:00:00Z\n\
downloaded_from: \"https://example.org/report.md\"\n\
file_tags: [\"Red\", \"Work Items\"]\n\
format: markdown\n\
detected_by: \"extension .md and text\"\n\
encoding: \"utf-8\"\n\
reader: \"markdown/0.1.0\"\n\
completeness: partial\n\
losses: 1\n\
parts: 4\n\
pages: 3\n\
table_style: \"records\"\n\
authors: [\"Ann \\\"A\\\"\", \"Bob\"]\n\
language: \"de\"\n\
keywords: [\"alpha\", \"beta\"]\n\
created: \"2025-11-30T08:00:00Z\"\n\
modified: \"2025-12-01\"\n\
---\n\
\n\
# Report\n";
    assert!(md.starts_with(expected), "{md}");
}

#[test]
fn frontmatter_minimal_uses_file_name_and_file_date() {
    let mut s = source();
    s.path = None;
    s.encoding = None;
    s.reader = None;
    let mut d = Document::new(s);
    d.body = vec![para("one"), para("two")];
    let md = render(&d, Completeness::Complete, &opts());
    let expected = "---\n\
type: source\n\
title: \"report.md\"\n\
description: \"Markdown, 42 bytes.\"\n\
resource: \"report.md\"\n\
tags: [\"rezzer\", \"markdown\"]\n\
generated: { by: rezzer/0.1.0, at: 2026-10-20T12:00:00Z }\n\
source_date: 2026-01-05\n\
temporal_confidence: inferred\n\
status: stable\n\
source_sha256: \"abc123\"\n\
source_size: 42\n\
file_modified: 2026-01-05T10:00:00Z\n\
format: markdown\n\
detected_by: \"extension .md and text\"\n\
completeness: complete\n\
losses: 0\n\
---\n\
\n\
# report.md\n\
\n\
one\n\
\n\
two\n";
    assert_eq!(md, expected);
}

#[test]
fn frontmatter_escapes_file_values() {
    let mut d = doc();
    d.properties.title = Some("He said: \"hi\"\nbye".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("title: \"He said: \\\"hi\\\"\\nbye\"\n"),
        "{md}"
    );
    // The heading is one line.
    assert!(md.contains("\n# He said: \"hi\" bye\n"), "{md}");
}

#[test]
fn frontmatter_round_trips_hostile_values_through_yaml() {
    let hostile = "a\\b \"q\"\n\t\u{1}\u{7f}\u{85}\u{2028}\u{feff}---\n# x: y";
    let mut d = doc();
    d.properties.title = Some(hostile.into());
    d.properties.description = Some(hostile.into());
    d.properties.keywords = vec![hostile.into()];
    d.source.detection.evidence = hostile.into();
    d.source.downloaded_from = Some(hostile.into());
    d.source.file_tags = vec![hostile.into()];
    let mut o = opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 1,
        count: 2,
        location: hostile.into(),
        title: hostile.into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    let fm = frontmatter_of(&md);
    let mut scalars = Vec::new();
    for item in saphyr_parser::Parser::new_from_str(fm) {
        let (event, _) = item.expect("valid yaml");
        if let saphyr_parser::Event::Scalar(value, _, _, _) = event {
            scalars.push(value.into_owned());
        }
    }
    let value = |key: &str| {
        let pos = scalars.iter().position(|s| s == key).expect(key);
        scalars[pos + 1].clone()
    };
    for key in [
        "title",
        "keywords",
        "detected_by",
        "downloaded_from",
        "file_tags",
        "location",
    ] {
        assert_eq!(value(key), hostile, "{key}");
    }
    assert_eq!(
        value("description"),
        format!("Part 1 of 2 of \"{hostile}\": {hostile}.")
    );
    // A hostile keyword does not fold into a tag.
    assert_eq!(value("tags"), "rezzer");
}

#[test]
fn callout_folded() {
    let md = body_of(vec![
        Block::Callout {
            kind: CalloutKind::Details,
            title: Some("Rollback".into()),
            folded: Some(true),
            blocks: vec![para("Stop it."), para("Restore.")],
            anchor: None,
        },
        Block::Callout {
            kind: CalloutKind::Note,
            title: Some("Background".into()),
            folded: Some(false),
            blocks: vec![para("Open.")],
            anchor: None,
        },
        Block::Callout {
            kind: CalloutKind::Warning,
            title: None,
            folded: None,
            blocks: vec![para("Careful.")],
            anchor: None,
        },
    ]);
    assert!(
        md.contains("> [!DETAILS]- Rollback\n> Stop it.\n>\n> Restore.\n"),
        "{md}"
    );
    assert!(md.contains("> [!NOTE]+ Background\n> Open.\n"), "{md}");
    assert!(md.contains("> [!WARNING]\n> Careful.\n"), "{md}");
}

#[test]
fn status_label() {
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            txt("The rollout is "),
            Inline::Status {
                text: "In review".into(),
                color: StatusColor::Blue,
            },
            txt("."),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains("The rollout is :status[In review]{blue}.\n"),
        "{md}"
    );
}

#[test]
fn math_inline_and_block() {
    let md = body_of(vec![
        Block::Paragraph {
            inlines: vec![
                txt("Inline "),
                Inline::Math {
                    latex: "a^2 + b^2".into(),
                },
                txt(" and "),
                Inline::Math {
                    latex: "a`b".into(),
                },
            ],
            role: None,
            anchor: None,
        },
        Block::Math {
            latex: "E = mc^2".into(),
            source_kind: "latex".into(),
            anchor: None,
        },
        Block::Math {
            latex: "a\n$$\nb".into(),
            source_kind: "latex".into(),
            anchor: None,
        },
    ]);
    assert!(md.contains("Inline $`a^2 + b^2`$ and $$a`b$$\n"), "{md}");
    assert!(md.contains("\n$$\nE = mc^2\n$$\n"), "{md}");
    assert!(md.contains("\n```math\na\n$$\nb\n```\n"), "{md}");
}

#[test]
fn task_states() {
    let task = |state, text: &str| Block::Task {
        state,
        inlines: vec![txt(text)],
        anchor: None,
    };
    let md = body_of(vec![
        task(TaskState::Open, "open"),
        task(TaskState::Done, "done"),
        task(TaskState::Cancelled, "not applicable"),
    ]);
    assert!(
        md.contains("\n- [ ] open\n- [x] done\n- [~] not applicable\n"),
        "{md}"
    );
}

#[test]
fn lists_nest_and_neighbours_do_not_merge() {
    let list = |ordered, items: Vec<Vec<Block>>| Block::List {
        ordered,
        start: None,
        items,
        anchor: None,
    };
    let md = body_of(vec![
        list(
            false,
            vec![
                vec![para("one"), list(true, vec![vec![para("inner")]])],
                vec![para("two")],
            ],
        ),
        list(false, vec![vec![para("three")]]),
    ]);
    assert!(
        md.contains("\n- one\n  1. inner\n- two\n\n* three\n"),
        "{md}"
    );
}

#[test]
fn inline_styles_links_images_breaks() {
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            Inline::Text {
                text: "bold ".into(),
                emphasis: false,
                strong: true,
                strike: false,
                mark: None,
                no_label: false,
            },
            Inline::Text {
                text: "gone".into(),
                emphasis: false,
                strong: false,
                strike: true,
                mark: None,
                no_label: false,
            },
            Inline::LineBreak,
            Inline::Link {
                target: "https://example.org/a b".into(),
                title: Some("T \"q\"".into()),
                internal: false,
                wiki: false,
                inlines: vec![txt("site")],
            },
            txt(" "),
            Inline::Image {
                target: "img/p.png".into(),
                alt: "a [pic]".into(),
                title: Some("cap".into()),
            },
            txt(" "),
            Inline::Code { text: "a`b".into() },
            Inline::FootnoteRef { id: "1".into() },
            Inline::LineBreak,
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(
            "**bold** ~~gone~~\\\n[site](https://example.org/a%20b \"T \\\"q\\\"\") \
![a \\[pic\\]](img/p.png \"cap\") ``a`b``[^1]\n"
        ),
        "{md}"
    );
}

#[test]
fn table_alignment_merged_cells_and_pipes() {
    let mut merged = Cell::new(vec![txt("wide")]);
    merged.col_span = 2;
    let md = body_of(vec![Block::Table {
        caption: Some("Costs".into()),
        header_rows: 1,
        role: None,
        rows: vec![
            vec![
                Cell::new(vec![txt("A")]),
                Cell::new(vec![txt("B")]),
                Cell::new(vec![txt("C")]),
            ],
            vec![Cell::new(vec![txt("x | y")]), merged],
            vec![
                Cell::new(vec![Inline::Code { text: "a|b".into() }]),
                Cell::new(vec![txt("-5")]),
            ],
        ],
        alignments: vec![Align::Left, Align::Center, Align::Right],
        anchor: None,
        layout: None,
    }]);
    let expected = "**Costs**\n\n\
| A | B | C |\n\
| :--- | :---: | ---: |\n\
| x \\| y | wide |  |\n\
| `a\\|b` | -5 |  |\n\
\n\
Merged cells: `wide` (row 2 column 2) over 2 columns. Each has its text in its first cell, the \
cells it covers are empty.\n";
    assert!(md.contains(expected), "{md}");
}

#[test]
fn sheet_tables_keep_a1_merge_notes() {
    // Cells with sheet anchors: the note names the range as the sheet does. The text stands
    // once, in the first cell, as in the sheet.
    let cell = |text: &str, at: &str| {
        let mut c = Cell::new(vec![txt(text)]);
        c.anchor = Some(Anchor(format!("Sheet1!{at}")));
        c
    };
    let mut merged = cell("wide", "B2");
    merged.col_span = 2;
    merged.row_span = 2;
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![cell("A", "A1"), cell("B", "B1"), cell("C", "C1")],
            vec![cell("x", "A2"), merged],
            vec![cell("y", "A3")],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains(
            "| x | wide |  |\n| y |  |  |\n\n\
             Merged cells: B2:C3. Each has its text in its first cell, the cells it covers \
             are empty.\n"
        ),
        "{md}"
    );
}

#[test]
fn merge_note_uses_sheet_addresses() {
    // A table that starts at B2: the ranges come from each merged cell's own anchor, not
    // from its place in the table.
    let cell = |text: &str, at: &str| {
        let mut c = Cell::new(vec![txt(text)]);
        c.anchor = Some(Anchor(format!("'My!Sheet'!{at}")));
        c
    };
    let mut wide = cell("wide", "B3");
    wide.col_span = 2;
    let mut tall = cell("tall", "D3");
    tall.row_span = 2;
    // A merged cell without a sheet anchor is named by its place in the table, which is no
    // sheet address.
    let mut bare = Cell::new(vec![txt("bare")]);
    bare.col_span = 2;
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![
                cell("A", "B2"),
                cell("B", "C2"),
                cell("C", "D2"),
                cell("D", "E2"),
            ],
            vec![wide, tall, cell("x", "E3")],
            vec![bare, cell("y", "E4")],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains(
            "Merged cells: B3:C3, D3:D4, `bare` (table row 3 column 1) over 2 columns. Each \
             has its text in its first cell, the cells it covers are empty.\n"
        ),
        "{md}"
    );
}

#[test]
fn rule_is_never_frontmatter_or_setext() {
    let md = body_of(vec![
        para("above"),
        Block::Rule { anchor: None },
        para("below"),
    ]);
    assert!(md.contains("\nabove\n\n---\n\nbelow\n"), "{md}");
}

#[test]
fn code_fence_is_longer_than_inner_backticks() {
    let md = body_of(vec![Block::Code {
        lang: Some("rust".into()),
        text: "let a = 1;\n````\n".into(),
        anchor: None,
    }]);
    assert!(
        md.contains("\n`````rust\nlet a = 1;\n````\n`````\n"),
        "{md}"
    );
}

#[test]
fn hostile_text_injects_no_structure() {
    let hostile = [
        "---\ntitle: x\n---",
        "<!-- -->",
        "| a |",
        "# not a heading",
        "$`x`$",
        "1. not a list\n> not a quote\n    - not code\n===",
        "[!WARNING] not a callout *x* _y_ ~z~ [l](u) \\",
    ];
    let md = body_of(hostile.iter().map(|t| para(t)).collect());
    assert!(!md.contains("<!--"), "{md}");
    let body = after_frontmatter(&md);
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM;
    let mut texts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_para = false;
    for event in Parser::new_ext(body, opts) {
        match event {
            Event::Start(Tag::Heading { .. }) | Event::End(TagEnd::Heading(_)) => {}
            Event::Start(Tag::Paragraph) => {
                in_para = true;
                current.clear();
            }
            Event::End(TagEnd::Paragraph) => {
                in_para = false;
                texts.push(current.clone());
            }
            Event::Text(t) if in_para => current.push_str(&t),
            Event::Text(_) => {}
            Event::SoftBreak => current.push('\n'),
            other => panic!("unexpected event {other:?} in\n{body}"),
        }
    }
    // The first paragraph-free event is the title heading; the rest are the paragraphs.
    let expected: Vec<String> = hostile
        .iter()
        .map(|t| {
            t.lines()
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect();
    assert_eq!(texts, expected, "{body}");
}

#[test]
fn logic_table_and_mermaid() {
    let mut d = doc();
    d.facets.formulas = vec![
        Formula {
            cached: Some(Value::Number {
                value: 12.0,
                unit: Some("kg".into()),
            }),
            ..formula(
                "Sheet1!D1",
                "=SUM(C2:C3)",
                &["Sheet1!C2", "Sheet1!C3"],
                None,
            )
        },
        formula(
            "Sheet1!C2",
            "=A2*B2",
            &["Sheet1!A2", "Sheet1!B2"],
            Some("p1"),
        ),
        formula(
            "Sheet1!C3",
            "=A3*B3",
            &["Sheet1!A3", "Sheet1!B3"],
            Some("p1"),
        ),
    ];
    d.facets.graphs = vec![Graph {
        id: "deps".into(),
        kind: "dependency".into(),
        nodes: vec![
            node("Sheet1!C2", "C2 \"total\" <b>"),
            node("Sheet1 C2", "other"),
            node("end", "End"),
        ],
        edges: vec![
            edge("Sheet1!C2", "Sheet1 C2", "reads"),
            edge("Sheet1 C2", "end", ""),
            edge("end", "missing", "reads"),
        ],
    }];
    let md = render(&d, Completeness::Complete, &opts());
    let expected = "## Logic\n\n\
Spreadsheet formulas.\n\n\
| Cells | Formula | Reads | Role | Value |\n\
| --- | --- | --- | --- | --- |\n\
| Sheet1!D1 | `=SUM(C2:C3)` | Sheet1!C2, Sheet1!C3 | result | 12 kg |\n\
\n\
### Pattern: p1\n\n\
Spreadsheet formulas.\n\n\
| Cells | Formula | Reads | Role | Value |\n\
| --- | --- | --- | --- | --- |\n\
| Sheet1!C2 | `=A2*B2` | Sheet1!A2, Sheet1!B2 | result |  |\n\
| Sheet1!C3 | `=A3*B3` | Sheet1!A3, Sheet1!B3 | result |  |\n\
\n\
### Graph: deps\n\n\
Kind dependency, 3 nodes, 3 edges.\n\
```mermaid\n\
flowchart LR\n    \
n_Sheet1_C2[\"C2 #quot;total#quot; #lt;b#gt;\"]\n    \
n_Sheet1_C2_2[\"other\"]\n    \
n_end[\"End\"]\n    \
n_Sheet1_C2 -->|\"reads\"| n_Sheet1_C2_2\n    \
n_Sheet1_C2_2 --> n_end\n\
```\n\
1 edge points to a node that is not in the graph and is left out.\n";
    assert!(md.contains(expected), "{md}");
}

#[test]
fn mermaid_caps_at_200_nodes() {
    let mut d = doc();
    let nodes: Vec<Node> = (0..205).map(|i| node(&format!("v{i}"), "x")).collect();
    let edges: Vec<Edge> = (0..204)
        .map(|i| edge(&format!("v{i}"), &format!("v{}", i + 1), "next"))
        .collect();
    d.facets.graphs = vec![Graph {
        id: "big".into(),
        kind: "link".into(),
        nodes,
        edges,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    let fence_start = md.find("```mermaid\n").expect("fence");
    let fence = &md[fence_start..];
    let fence_end = fence[11..].find("```").expect("fence end") + 11;
    let inside = &fence[..fence_end];
    assert_eq!(inside.matches("[\"x\"]").count(), 200, "{md}");
    assert_eq!(inside.matches("-->").count(), 199, "{md}");
    assert!(
        md.contains(
            "```\nOnly the first 200 of 205 nodes are shown: 5 nodes and 5 edges are left out."
        ),
        "{md}"
    );
}

#[test]
fn not_read_table() {
    let mut d = doc();
    d.losses = vec![
        loss(
            "page 3",
            "table | odd",
            LossReason::NotImplemented,
            Severity::Warning,
        ),
        loss(
            "A1",
            "header guessed",
            LossReason::Uncertain,
            Severity::Info,
        ),
        loss(
            "document",
            "reader stopped",
            LossReason::Internal,
            Severity::Error,
        ),
    ];
    let md = render(&d, Completeness::Partial, &opts());
    let expected = "## Not read\n\n\
| Where | What | Why | Severity |\n\
| --- | --- | --- | --- |\n\
| page 3 | table \\| odd | not implemented | warning |\n\
| A1 | header guessed | uncertain | info |\n\
| document | reader stopped | internal error | error |\n";
    assert!(md.ends_with(expected), "{md}");
}

fn rich_document() -> Document {
    let mut d = doc();
    d.properties.title = Some("Quarterly report".into());
    d.properties.authors = vec!["Ann".into()];
    d.properties.keywords = vec!["finance".into()];
    d.properties.custom.insert(
        "department".into(),
        Value::Text {
            value: "Sales".into(),
        },
    );
    d.properties.created = Some(Value::DateTime {
        value: "2025-11-30T08:00:00Z".into(),
    });
    d.overview = Some(Overview {
        parts: vec![
            part("Numbers", "3 rows x 2 columns", Some(Role::Input), &[]),
            part("Sheet 1", "1 paragraph", Some(Role::Result), &["Numbers"]),
        ],
        facts: vec![
            ("Formulas".into(), "1".into()),
            ("Not read".into(), "2".into()),
            ("Last changed".into(), "2025-11-30T08:00:00Z".into()),
        ],
    });
    d.body = vec![
        Block::Heading {
            level: 1,
            inlines: vec![txt("Quarterly report")],
            anchor: Some(Anchor("h:quarterly-report".into())),
        },
        para("Intro text with <!-- hidden --> and a pipe |."),
        Block::Heading {
            level: 2,
            inlines: vec![txt("Numbers")],
            anchor: Some(Anchor("h:numbers".into())),
        },
        Block::Table {
            caption: None,
            header_rows: 1,
            role: None,
            rows: vec![
                vec![Cell::new(vec![txt("Item")]), Cell::new(vec![txt("Cost")])],
                vec![Cell::new(vec![txt("Pen")]), Cell::new(vec![txt("2")])],
            ],
            alignments: vec![Align::None, Align::Right],
            anchor: None,
            layout: None,
        },
        Block::Callout {
            kind: CalloutKind::Tip,
            title: Some("Hint".into()),
            folded: None,
            blocks: vec![para("Check the totals.")],
            anchor: None,
        },
        Block::Quote {
            blocks: vec![para("Quoted words.")],
            cite: None,
            kind: None,
            anchor: None,
        },
        Block::Task {
            state: TaskState::Done,
            inlines: vec![txt("Review")],
            anchor: None,
        },
        Block::Math {
            latex: "x = y".into(),
            source_kind: "latex".into(),
            anchor: None,
        },
        Block::Media {
            asset: "img1".into(),
            alt: None,
            anchor: None,
        },
        Block::Media {
            asset: "img2".into(),
            alt: None,
            anchor: None,
        },
        Block::Section {
            kind: SectionKind::Sheet,
            title: Some("Sheet 1".into()),
            anchor: Some(Anchor("Sheet 1".into())),
            blocks: vec![para("Inside the sheet.")],
        },
        Block::Section {
            kind: SectionKind::Other,
            title: Some("Footnotes".into()),
            anchor: None,
            blocks: vec![Block::Section {
                kind: SectionKind::Other,
                title: None,
                anchor: Some(Anchor("fn:1".into())),
                blocks: vec![para("A note."), para("More of it.")],
            }],
        },
    ];
    d.assets = vec![Asset {
        id: "img1".into(),
        path: Some("assets/img1.png".into()),
        sha256: "ff".into(),
        mime: "image/png".into(),
        caption: Some("Figure 1".into()),
        alt: Some("A chart".into()),
        needs_vision: true,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }];
    d.facets.formulas = vec![formula("Sheet 1!B2", "=A2*2", &["Sheet 1!A2"], None)];
    d.facets.annotations = vec![Annotation {
        kind: "comment".into(),
        author: Some("Bob".into()),
        date: Some("2025-12-02".into()),
        anchor: Some(Anchor("p2".into())),
        quoted: Some("Intro text".into()),
        body: vec![txt("Please check <!-- this -->.")],
        replies: vec![Annotation {
            kind: "comment".into(),
            author: Some("Ann".into()),
            date: None,
            anchor: None,
            quoted: None,
            body: vec![txt("Done.")],
            replies: Vec::new(),
            resolved: None,
        }],
        resolved: Some(true),
    }];
    d.facets.timeline = vec![TimelineEvent {
        time: Some("2025-12-01T09:00:00Z".into()),
        actor: Some("Ann".into()),
        kind: "insert".into(),
        anchor: Some(Anchor("p2".into())),
        text: Some("and a pipe".into()),
    }];
    d.facets.embedded = vec![Embedded {
        text: None,
        kind: "macro".into(),
        name: "AutoOpen".into(),
        detail: Some("VBA".into()),
        target: Some("https://example.org/x".into()),
    }];
    d.losses = vec![loss(
        "page 9",
        "an embedded font",
        LossReason::Unsupported,
        Severity::Info,
    )];
    d
}

#[test]
fn no_html_comments() {
    let md = render(&rich_document(), Completeness::Partial, &opts());
    assert!(!md.contains("<!--"), "{md}");
}

#[test]
fn sections_filter() {
    let mut o = opts();
    o.sections = Some(vec![OutputSection::NotRead]);
    let md = render(&rich_document(), Completeness::Partial, &o);
    assert!(md.contains("## Not read"), "{md}");
    assert!(!md.contains("Intro text"), "{md}");
    assert!(!md.contains("## Logic"), "{md}");
    assert!(md.contains("\n# Quarterly report\n"), "{md}");
}

fn part(name: &str, size: &str, role: Option<Role>, reads: &[&str]) -> OverviewPart {
    OverviewPart {
        id: name.into(),
        name: name.into(),
        kind: "sheet".into(),
        size: size.into(),
        role,
        reads: reads.iter().map(|r| (*r).to_string()).collect(),
    }
}

#[test]
fn overview_is_none_without_data() {
    let mut d = doc();
    assert_eq!(render_overview(&d), None);
    d.overview = Some(Overview::default());
    assert_eq!(render_overview(&d), None);
}

#[test]
fn overview_table_facts_and_graph() {
    let mut d = doc();
    d.overview = Some(Overview {
        parts: vec![
            part("Input", "10 rows x 3 columns", Some(Role::Input), &[]),
            part("Calc", "4 rows x 2 columns", Some(Role::Result), &["Input"]),
        ],
        facts: vec![
            ("Formulas".into(), "2".into()),
            ("Last changed".into(), "2026-02-03".into()),
        ],
    });
    let expected = "## Overview\n\n\
| Part | Kind | Size | Role | Reads from |\n\
| --- | --- | --- | --- | --- |\n\
| Input | sheet | 10 rows x 3 columns | input |  |\n\
| Calc | sheet | 4 rows x 2 columns | result | Input |\n\n\
- Formulas: 2\n\
- Last changed: 2026-02-03\n\n\
```mermaid\n\
flowchart LR\n    p0[\"Input\"]\n    p1[\"Calc\"]\n    p0 --> p1\n```";
    assert_eq!(render_overview(&d).unwrap(), expected);
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("\n# report.md\n\n## Overview\n"), "{md}");
}

#[test]
fn overview_single_plain_part_has_a_table() {
    let mut d = doc();
    d.overview = Some(Overview {
        parts: vec![part("Only", "3 paragraphs", None, &[])],
        facts: vec![("Not read".into(), "1".into())],
    });
    assert_eq!(
        render_overview(&d).unwrap(),
        "## Overview\n\n\
| Part | Kind | Size | Role | Reads from |\n\
| --- | --- | --- | --- | --- |\n\
| Only | sheet | 3 paragraphs |  |  |\n\n\
- Not read: 1"
    );
}

#[test]
fn overview_text_is_escaped() {
    let mut d = doc();
    d.overview = Some(Overview {
        parts: vec![
            part("a | b <!-- x -->\n# h", "1", Some(Role::Input), &[]),
            part(
                "Q\"]\nend",
                "1",
                Some(Role::Result),
                &["a | b <!-- x -->\n# h"],
            ),
        ],
        facts: vec![("L".into(), "<script>\n# no".into())],
    });
    let out = render_overview(&d).unwrap();
    assert!(!out.contains("<!--"), "{out}");
    assert!(!out.contains("<script>"), "{out}");
    assert!(!out.contains("\n# "), "{out}");
    // The table has exactly header, separator and two rows.
    let table_lines = out.lines().filter(|l| l.starts_with('|')).count();
    assert_eq!(table_lines, 4, "{out}");
    let graph = out.split("```mermaid").nth(1).unwrap();
    assert!(!graph.contains("\"]\nend"), "{out}");
}

#[test]
fn snapshot_rich_document() {
    let md = render(&rich_document(), Completeness::Partial, &opts());
    insta::assert_snapshot!(md);
}

#[test]
fn paginate_splits_before_h2_not_in_fence() {
    let filler = "word ".repeat(40); // 200 chars, 50 tokens
    let md = format!(
        "---\ntype: document\n---\n\n# T\n\n{filler}\n\n## A\n\n{filler}\n\n```text\n## not a heading\n{filler}\n```\n\n## B\n\n{filler}\n"
    );
    let pages = paginate(&md, 150);
    assert_eq!(pages.concat(), md);
    assert!(pages.len() >= 3, "{pages:#?}");
    for page in &pages[1..] {
        assert!(
            page.starts_with("## A\n") || page.starts_with("## B\n"),
            "{pages:#?}"
        );
    }
    // The fence stays whole on one page.
    assert!(
        pages
            .iter()
            .any(|p| p.contains("```text\n## not a heading\n"))
    );
}

#[test]
fn paginate_keeps_frontmatter_on_page_1() {
    let long = "x".repeat(400);
    let md =
        format!("---\ntype: document\ntitle: \"{long}\"\n---\n\n# T\n\nshort\n\n## A\n\nmore\n");
    let pages = paginate(&md, 10);
    assert_eq!(pages.concat(), md);
    assert!(pages[0].starts_with("---\ntype: document\n"));
    // The title keeps its first block with it.
    assert!(
        pages[0].ends_with("\n---\n\n# T\n\nshort\n\n"),
        "{pages:#?}"
    );
    assert_eq!(pages.len(), 2, "{pages:#?}");
    assert!(pages[1].starts_with("## A\n"), "{pages:#?}");
}

#[test]
fn paginate_splits_large_section_at_h3_then_blank_line() {
    let filler = "word ".repeat(40);
    let md = format!(
        "# T\n\n## A\n\n{filler}\n\n### A1\n\n{filler}\n\n{filler}\n\n    indented\n\n---\n\nend\n"
    );
    let pages = paginate(&md, 60);
    assert_eq!(pages.concat(), md);
    assert!(
        pages.iter().any(|p| p.starts_with("### A1\n")),
        "{pages:#?}"
    );
    for page in &pages {
        assert!(!page.starts_with("    "), "{pages:#?}");
        assert!(!page.starts_with("---"), "{pages:#?}");
    }
    assert!(pages.len() >= 3, "{pages:#?}");
}

#[test]
fn paginate_small_or_zero_is_one_page() {
    let md = "# T\n\n## A\n\nx\n";
    assert_eq!(paginate(md, 20_000), vec![md.to_string()]);
    assert_eq!(paginate(md, 0), vec![md.to_string()]);
}

#[test]
fn headings_shift_below_the_title() {
    let heading = |level, text: &str| Block::Heading {
        level,
        inlines: vec![txt(text)],
        anchor: None,
    };
    let mut d = doc();
    d.properties.title = Some("Report".into());
    d.body = vec![heading(1, "Other"), heading(2, "C#"), heading(6, "Deep")];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\n# Report\n\n## Other\n\n### C\\#\n\n###### Deep\n"),
        "{md}"
    );
}

#[test]
fn a_title_heading_after_marks_only_is_the_title_line() {
    // A paragraph of anchor marks shows nothing: the level 1 heading after it still leads the
    // text, so it is the title line and is not written twice.
    let heading = |level, text: &str| Block::Heading {
        level,
        inlines: vec![txt(text)],
        anchor: None,
    };
    let marks = Block::paragraph(vec![Inline::AnchorMark {
        anchor: Anchor("id:top".into()),
    }]);
    let mut d = doc();
    d.properties.title = Some("Report".into());
    d.body = vec![marks.clone(), heading(1, "Report"), heading(2, "A")];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(md.matches("# Report\n").count(), 1, "{md}");
    assert!(!md.contains("## Report") && md.contains("\n## A\n"), "{md}");
    // Both ways: a paragraph with text before the heading keeps it in the text.
    d.body = vec![para("Intro"), heading(1, "Report"), heading(2, "A")];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("Intro\n\n## Report\n\n### A\n"), "{md}");
}

#[test]
fn deep_nesting_is_cut_visibly() {
    let mut block = para("core");
    for _ in 0..1000 {
        block = Block::Quote {
            blocks: vec![block],
            cite: None,
            kind: None,
            anchor: None,
        };
    }
    let md = body_of(vec![block]);
    assert!(md.contains("Nesting too deep"), "{}", &md[..500]);
    assert!(!md.contains("core"));
}

#[test]
fn dollar_signs_never_open_math() {
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            txt("costs $5 and $$x$$ and $"),
            Inline::Code { text: "y".into() },
            txt("$"),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains("costs \\$5 and \\$\\$x\\$\\$ and \\$`y`\\$\n"),
        "{md}"
    );
}

#[test]
fn hostile_spans_stay_bounded() {
    let mut huge = Cell::new(vec![txt("h")]);
    huge.col_span = u32::MAX;
    huge.row_span = u32::MAX;
    let row = || vec![Cell::new(vec![txt("a")]), Cell::new(vec![txt("b")])];
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![row(), vec![huge], row()],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains("| h |  |") && md.contains("\n|  |  |"),
        "{}",
        &md[..300]
    );
    assert!(
        md.contains("Merged cells: `h` (row 2 column 1) over 2 rows and 2 columns. Each has"),
        "{}",
        &md[..300]
    );
    assert!(md.len() < 1_000_000, "{}", md.len());
}

#[test]
fn inline_math_fallbacks_stay_safe_without_a_math_parser() {
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            Inline::Math {
                latex: "a`<!-- x -->".into(),
            },
            txt(" "),
            Inline::Math {
                latex: "a`$b".into(),
            },
        ],
        role: None,
        anchor: None,
    }]);
    for event in Parser::new_ext(after_frontmatter(&md), Options::ENABLE_TABLES) {
        assert!(
            !matches!(event, Event::Html(_) | Event::InlineHtml(_)),
            "{event:?} in {md}"
        );
    }
    assert!(md.contains("``a`<!-- x -->`` ``a`$b``"), "{md}");
}

#[test]
fn paginate_keeps_caption_table_and_merge_note_together() {
    let filler = "word ".repeat(40);
    let md = format!(
        "# T\n\n## A\n\n{filler}\n\n**Costs**\n\n| a |\n| --- |\n| x |\n\nMerged cells: A1:A2\n\n{filler}\n"
    );
    let pages = paginate(&md, 30);
    assert_eq!(pages.concat(), md);
    for page in &pages {
        assert!(!page.starts_with('|'), "{pages:#?}");
        assert!(!page.starts_with("Merged"), "{pages:#?}");
    }
}

#[test]
fn logic_names_dialects_and_shows_notes() {
    let mut d = doc();
    let derived = |anchor: &str, note: Option<&str>| Formula {
        dialect: "derived".into(),
        note: note.map(Into::into),
        ..formula(anchor, "Total = A + B", &["data!A:A"], None)
    };
    d.facets.formulas = vec![
        derived("data!C:C", Some("holds 20 of 20 rows")),
        derived("data!D:D", None),
        Formula {
            dialect: "openformula".into(),
            cached: Some(Value::Percent { value: 0.07 }),
            ..formula("B1", "of:=A1", &[], Some("g"))
        },
        Formula {
            dialect: "mathcad".into(),
            cached: Some(Value::Bool { value: true }),
            ..formula("B2", "x:=1", &[], Some("g"))
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    let expected = "## Logic\n\n\
Found in the data, not written as formulas in the file.\n\n\
| Cells | Formula | Reads | Role | Value | Note |\n\
| --- | --- | --- | --- | --- | --- |\n\
| data!C:C | `Total = A + B` | data!A:A | result |  | holds 20 of 20 rows |\n\
| data!D:D | `Total = A + B` | data!A:A | result |  |  |\n\
\n\
### Pattern: g\n\n\
OpenDocument formulas, mathcad.\n\n\
| Cells | Formula | Reads | Role | Value |\n\
| --- | --- | --- | --- | --- |\n\
| B1 | `of:=A1` |  | result | 7 % |\n\
| B2 | `x:=1` |  | result | true |\n";
    assert!(md.contains(expected), "{md}");
}

#[test]
fn custom_properties_get_a_section_before_the_content() {
    let mut d = doc();
    d.properties.custom.insert(
        "project | x".into(),
        Value::Text {
            value: "Apollo".into(),
        },
    );
    d.properties.custom.insert(
        "sizes".into(),
        Value::List {
            value: vec![
                Value::Number {
                    value: 1.5,
                    unit: None,
                },
                Value::Date {
                    value: "2025-01-02".into(),
                },
            ],
        },
    );
    d.body = vec![para("Body text.")];
    let md = render(&d, Completeness::Complete, &opts());
    let expected = "\n# report.md\n\n## Properties\n\n\
| Key | Value |\n\
| --- | --- |\n\
| project \\| x | Apollo |\n\
| sizes | 1.5, 2025-01-02 |\n\
\n\
Body text.\n";
    assert!(md.contains(expected), "{md}");
    let mut o = opts();
    o.sections = Some(vec![OutputSection::Content]);
    let only = render(&d, Completeness::Complete, &o);
    assert!(!only.contains("## Properties"), "{only}");
}

fn styled(text: &str, emphasis: bool, strong: bool) -> Inline {
    Inline::Text {
        text: text.into(),
        emphasis,
        strong,
        strike: false,
        mark: None,
        no_label: false,
    }
}

#[test]
fn emphasis_flanks_in_common_cases() {
    let p = |inlines: Vec<Inline>| {
        let md = body_of(vec![Block::Paragraph {
            inlines,
            role: None,
            anchor: None,
        }]);
        let body = after_frontmatter(&md).trim_start_matches("\n# report.md\n\n");
        // A one-line body gets the description under the title (Q001).
        body.strip_prefix("Markdown, 42 bytes.\n\n")
            .unwrap_or(body)
            .to_string()
    };
    assert_eq!(p(vec![styled("word", true, false), txt(".")]), "*word*.\n");
    assert_eq!(
        p(vec![txt("("), styled("word", true, false), txt(")")]),
        "(*word*)\n"
    );
    assert_eq!(
        p(vec![txt("a"), styled("b", true, false), txt("c")]),
        "a*b*c\n"
    );
    // Not left-flanking: the markers move out to the whole word run.
    assert_eq!(
        p(vec![
            txt("see foo"),
            styled("(bar)", false, true),
            txt(" now")
        ]),
        "see **foo(bar)** now\n"
    );
    assert_eq!(
        p(vec![txt("x "), styled("(bar)", false, true), txt("baz y")]),
        "x **(bar)baz** y\n"
    );
    // Punctuation on both sides flanks.
    assert_eq!(
        p(vec![
            Inline::Code { text: "c".into() },
            styled("(bar)", true, false),
            Inline::Code { text: "d".into() },
        ]),
        "`c`*(bar)*`d`\n"
    );
    // Every case parses as emphasis where markers were written.
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![txt("see foo"), styled("(bar)", false, true), txt(" now")],
        role: None,
        anchor: None,
    }]);
    let strong = Parser::new_ext(after_frontmatter(&md), Options::empty())
        .filter(|e| matches!(e, Event::Start(Tag::Strong)))
        .count();
    assert_eq!(strong, 1, "{md}");
}

#[test]
fn loose_list_items_keep_a_blank_line_before_nested_lists() {
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![
            para("a"),
            para("b"),
            Block::List {
                ordered: false,
                start: None,
                items: vec![vec![para("c")]],
                anchor: None,
            },
        ]],
        anchor: None,
    }]);
    assert!(md.contains("\n- a\n\n  b\n\n  - c\n"), "{md}");
}

fn cells_of_rows(md: &str) -> Vec<usize> {
    let mut rows = Vec::new();
    let mut n = 0;
    for e in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES) {
        match e {
            Event::Start(Tag::TableRow) | Event::Start(Tag::TableHead) => n = 0,
            Event::Start(Tag::TableCell) => n += 1,
            Event::End(TagEnd::TableRow) | Event::End(TagEnd::TableHead) => rows.push(n),
            _ => {}
        }
    }
    rows
}

#[test]
fn table_cells_keep_links_images_and_footnotes_intact() {
    let link = Inline::Link {
        target: "http://a/b|c".into(),
        title: Some("x|y".into()),
        internal: false,
        wiki: false,
        inlines: vec![txt("L")],
    };
    let image = Inline::Image {
        target: "i|j.png".into(),
        alt: "p|q".into(),
        title: Some("t|u".into()),
    };
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![
                Cell::new(vec![txt("a")]),
                Cell::new(vec![txt("b")]),
                Cell::new(vec![txt("c")]),
            ],
            vec![
                Cell::new(vec![link]),
                Cell::new(vec![Inline::FootnoteRef { id: "a|b".into() }]),
                Cell::new(vec![image]),
            ],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    let body = after_frontmatter(&md);
    assert_eq!(cells_of_rows(body), vec![3, 3], "{body}");
    let mut link_ok = false;
    let mut image_ok = false;
    for e in Parser::new_ext(body, Options::ENABLE_TABLES) {
        match e {
            Event::Start(Tag::Link {
                dest_url, title, ..
            }) => link_ok = &*dest_url == "http://a/b%7Cc" && &*title == "x|y",
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => image_ok = &*dest_url == "i%7Cj.png" && &*title == "t|u",
            _ => {}
        }
    }
    assert!(link_ok && image_ok, "{body}");
}

#[test]
fn wide_spans_stay_small() {
    let mut rows: Vec<Vec<Cell>> = (0..400)
        .map(|r| vec![Cell::new(vec![txt(&format!("r{r}"))])])
        .collect();
    for _ in 0..5 {
        let mut wide = Cell::new(vec![txt("w")]);
        wide.col_span = 16_384;
        rows[0].push(wide);
    }
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows,
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(md.len() < 100_000, "{}", md.len());
    assert!(md.contains("| r399 |"), "{}", &md[md.len() - 300..]);
}

#[test]
fn table_grid_is_capped_in_rows_and_columns() {
    let row = |n: usize| {
        (0..n)
            .map(|i| Cell::new(vec![txt(&i.to_string())]))
            .collect()
    };
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: (0..300).map(|_| row(1000)).collect(),
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains("100 more rows not shown (see the model JSON)."),
        "tail"
    );
    assert_eq!(cells_of_rows(after_frontmatter(&md)).len(), 200);
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![row(1200), row(3)],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains("200 more columns not shown (see the model JSON)."),
        "cols"
    );
    assert_eq!(cells_of_rows(after_frontmatter(&md)), vec![1000, 1000]);
}

#[test]
fn deeply_nested_link_text_is_kept() {
    let mut inline = txt("leaf");
    for i in 0..70 {
        inline = Inline::Link {
            target: format!("u{i}"),
            title: None,
            internal: false,
            wiki: false,
            inlines: vec![txt("t"), inline],
        };
    }
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![inline],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(&format!("[{}leaf](u69)", "t".repeat(70))),
        "{md}"
    );
}

#[test]
fn dialect_line_is_escaped() {
    let mut d = doc();
    d.facets.formulas = vec![Formula {
        dialect: "# x".into(),
        ..formula("A1", "=1", &[], None)
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("\n\\# x.\n"), "{md}");
}

#[test]
fn impossible_dates_fall_back_or_are_left_out() {
    let date = |v: &str| {
        let mut d = doc();
        d.properties.modified = Some(Value::Date { value: v.into() });
        render(&d, Completeness::Complete, &opts())
    };
    assert!(
        date("2024-02-29").contains("\nsource_date: 2024-02-29\ntemporal_confidence: explicit\n")
    );
    // An impossible document date falls back to the file date.
    let file_date = "\nsource_date: 2026-01-05\ntemporal_confidence: inferred\n";
    for bad in ["2026-02-30", "2025-13-01", "2026-04-31", "2100-02-29"] {
        assert!(date(bad).contains(file_date), "{bad}");
    }
    // ... or to the created date when that one is real.
    let mut d = doc();
    d.properties.modified = Some(Value::Date {
        value: "2026-02-30".into(),
    });
    d.properties.created = Some(Value::Date {
        value: "2025-03-04".into(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2025-03-04\ntemporal_confidence: explicit\n"),
        "{md}"
    );
}

#[test]
fn only_safe_schemes_become_links() {
    let link = |target: &str| Inline::Link {
        target: target.into(),
        title: None,
        internal: false,
        wiki: false,
        inlines: vec![txt("go")],
    };
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            link("javascript:alert(1)"),
            txt(" "),
            link("java\tscript:x"),
            txt(" "),
            Inline::Image {
                target: "data:image/png;base64,AA".into(),
                alt: "pic".into(),
                title: None,
            },
            txt(" "),
            link("HTTPS://ok.example/a[[b]]"),
            txt(" "),
            link("mailto:a@b.c"),
            txt(" "),
            link("docs/x.md#y"),
            txt(" "),
            link("C:/dir/file"),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(
            "go `javascript:alert(1)` go `java\tscript:x` pic `data:image/png;base64,AA` \
[go](HTTPS://ok.example/a%5B%5Bb%5D%5D) [go](mailto:a@b.c) [go](docs/x.md#y) \
[go](C:/dir/file)\n"
        ),
        "{md}"
    );
}

#[test]
fn single_dollar_pairs_do_not_form_math() {
    let md = body_of(vec![para("costs $x$ y and $5")]);
    assert!(md.contains("costs \\$x\\$ y and \\$5\n"), "{md}");
    let body = after_frontmatter(&md);
    for e in Parser::new_ext(body, Options::ENABLE_MATH) {
        assert!(
            !matches!(e, Event::InlineMath(_) | Event::DisplayMath(_)),
            "{body}"
        );
    }
}

#[test]
fn mermaid_caps_edges() {
    let mut d = doc();
    let nodes: Vec<Node> = (0..50).map(|i| node(&format!("v{i}"), "x")).collect();
    let edges: Vec<Edge> = (0..1500)
        .map(|i| edge(&format!("v{}", i % 50), &format!("v{}", (i / 50) % 50), "e"))
        .collect();
    d.facets.graphs = vec![Graph {
        id: "g".into(),
        kind: "link".into(),
        nodes,
        edges,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(md.matches("-->").count(), 1000);
    assert!(
        md.contains("Only the first 1000 of 1500 edges are shown: 500 edges are left out."),
        "{}",
        &md[md.len() - 300..]
    );
}

#[test]
fn character_references_cannot_sneak_a_scheme_in() {
    let link = |target: &str| Inline::Link {
        target: target.into(),
        title: Some("see [[Target]]".into()),
        internal: false,
        wiki: false,
        inlines: vec![txt("go")],
    };
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            link("javascript&#58;alert(1)"),
            txt(" "),
            link("javascript&colon;alert(1)"),
            txt(" "),
            link("jav&#x61;script:alert(1)"),
            txt(" "),
            link("https://ok.example/?a=1&b=2"),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(
            "go `javascript&#58;alert(1)` go `javascript&colon;alert(1)` \
go `jav&#x61;script:alert(1)` \
[go](https://ok.example/?a=1\\&b=2 \"see \\[\\[Target\\]\\]\")\n"
        ),
        "{md}"
    );
    let body = after_frontmatter(&md);
    let mut links = Vec::new();
    for e in Parser::new_ext(body, Options::empty()) {
        if let Event::Start(Tag::Link { dest_url, .. }) = e {
            links.push(dest_url.to_string());
        }
    }
    assert_eq!(links, ["https://ok.example/?a=1&b=2"], "{body}");
}

#[test]
fn dollar_pairs_across_runs_are_escaped() {
    let md = body_of(vec![
        Block::Paragraph {
            inlines: vec![
                txt("a $x "),
                Inline::Code { text: "c$".into() },
                txt(" y$ b"),
            ],
            role: None,
            anchor: None,
        },
        Block::Paragraph {
            inlines: vec![txt("p $q "), styled("strong", false, true), txt(" r$ s")],
            role: None,
            anchor: None,
        },
        para("only $5 here"),
        Block::Paragraph {
            inlines: vec![txt("e $f"), Inline::Math { latex: "x".into() }, txt("g")],
            role: None,
            anchor: None,
        },
    ]);
    assert!(md.contains("e \\$f$`x`$g\n"), "{md}");
    assert!(md.contains("a \\$x `c$` y\\$ b\n"), "{md}");
    assert!(md.contains("p \\$q **strong** r\\$ s\n"), "{md}");
    assert!(md.contains("only $5 here\n"), "{md}");
    // The only math is the real formula; no text `$` pairs into a fake one.
    for e in Parser::new_ext(after_frontmatter(&md), Options::ENABLE_MATH) {
        match e {
            Event::InlineMath(m) => assert!(m.contains('x') && !m.contains('f'), "{m} in {md}"),
            Event::DisplayMath(m) => panic!("{m} in {md}"),
            _ => {}
        }
    }
}

#[test]
fn inline_code_keeps_tabs() {
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![Inline::Code {
            text: "a\tb".into(),
        }],
        role: None,
        anchor: None,
    }]);
    assert!(md.contains("\n`a\tb`\n"), "{md}");
}

#[test]
fn merge_note_names_the_spans_of_the_model_when_rows_are_cut() {
    // 300 rows of which 200 are shown. The note names what a
    // merged cell covers as the model has it, also past the last shown row (a line under
    // the note says how many rows are not shown). A cell over rows that starts in the last
    // shown row was named `over 1 columns`.
    let row = |n: usize| -> Vec<Cell> {
        (0..n)
            .map(|i| Cell::new(vec![txt(&i.to_string())]))
            .collect()
    };
    let mut rows: Vec<Vec<Cell>> = (0..300).map(|_| row(1000)).collect();
    rows[0][0].row_span = 300;
    rows[199][1].row_span = 50;
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows,
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    // The cell merged down stands in the header; its place in each shown row below is empty.
    assert_eq!(md.matches("\n|  | 0 |").count(), 199, "{}", &md[..300]);
    assert!(
        md.contains(
            "Merged cells: `0` (row 1 column 1) over 300 rows, `1` (row 200 column 3) over 50 \
             rows. Each has its text in its first cell, the cells it covers are empty.\n\
             100 more rows not shown (see the model JSON).\n"
        ),
        "{}",
        &md[md.len() - 300..]
    );
}

#[test]
fn anchored_merge_note_names_only_shown_rows() {
    // The anchored twin: a sheet cell merged over 300 rows, of which 200 are shown, is named
    // up to the last shown row.
    let row = |n: usize| -> Vec<Cell> {
        (0..n)
            .map(|i| Cell::new(vec![txt(&i.to_string())]))
            .collect()
    };
    let mut rows: Vec<Vec<Cell>> = (0..300).map(|_| row(1000)).collect();
    rows[0][0].row_span = 300;
    rows[0][0].anchor = Some(Anchor("Sheet1!C5".into()));
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows,
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains(
            "Merged cells: C5:C204. Each has its text in its first cell, the cells it covers \
             are empty.\n"
        ),
        "{}",
        &md[md.len() - 200..]
    );
}

#[test]
fn scheme_check_sees_references_and_ampersands() {
    let link = |target: &str| Inline::Link {
        target: target.into(),
        title: None,
        internal: false,
        wiki: false,
        inlines: vec![txt("go")],
    };
    let long = format!("javascript&#{}58;x", "0".repeat(40));
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            link("javascript&#58alert"),
            txt(" "),
            link(&long),
            txt(" "),
            link("javascript&sol;:x"),
            txt(" "),
            link("a&b;c.md"),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(&format!(
            "go `javascript&#58alert` go `{long}` go `javascript&sol;:x` [go](a\\&b;c.md)\n"
        )),
        "{md}"
    );
}

#[test]
fn overview_duplicate_names_get_no_self_arrow() {
    let mut d = doc();
    let mut first = part("Same", "1", Some(Role::Input), &[]);
    first.id = "a".into();
    let mut second = part("Same", "1", Some(Role::Result), &[]);
    second.id = "b".into();
    second.reads = vec!["a".into()];
    d.overview = Some(Overview {
        parts: vec![first, second],
        facts: vec![],
    });
    let out = render_overview(&d).unwrap();
    assert!(out.contains("p0 --> p1"), "{out}");
    assert!(!out.contains("p1 --> p1"), "{out}");
    assert!(
        out.contains("| Same | sheet | 1 | result | Same |"),
        "{out}"
    );
}

#[test]
fn overview_empty_document_has_no_heading() {
    let d = doc();
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("## Overview"), "{md}");
}

#[test]
fn output_section_names_round_trip() {
    use rezzer_render::OutputSection;
    for section in OutputSection::ALL {
        assert_eq!(section.name().parse::<OutputSection>(), Ok(section));
    }
    assert_eq!(
        " Not-Read ".parse::<OutputSection>(),
        Ok(OutputSection::NotRead)
    );
    let err = "body".parse::<OutputSection>().unwrap_err();
    assert!(
        err.contains("\"body\"") && err.contains("not_read"),
        "{err}"
    );
}

#[test]
fn format_name_is_snake_case() {
    assert_eq!(
        rezzer_render::format_name(rezzer_model::FormatId::ThreeMf),
        "three_mf"
    );
}

fn wiki_link(target: &str, text: &str) -> Inline {
    Inline::Link {
        target: target.into(),
        title: None,
        internal: true,
        wiki: true,
        inlines: vec![Inline::Text {
            text: text.into(),
            emphasis: false,
            strong: false,
            strike: false,
            mark: None,
            no_label: false,
        }],
    }
}

fn render_inline(inline: Inline) -> String {
    let doc = {
        let mut d = Document::new(source());
        d.body.push(Block::Paragraph {
            inlines: vec![inline],
            role: None,
            anchor: None,
        });
        d
    };
    let md = render(&doc, Completeness::Complete, &opts());
    let (_, body) = md.split_once("\n---\n\n").expect("frontmatter");
    body.trim().replace("# ", "").to_string()
}

/// A wikilink of the source is written as escaped text, never as a live
/// wikilink (its target's output name is unknown, so it would be broken on every import).
/// Crystalline reads `[[` also after a backslash, so every bracket is escaped.
#[test]
fn wikilinks_are_written_as_escaped_text() {
    let out = render_inline(wiki_link("graph-view", "graph-view"));
    assert!(out.ends_with(r"\[\[graph-view\]\]"), "{out}");
    let out = render_inline(wiki_link("a#sec", "label"));
    assert!(out.ends_with(r"\[\[a#sec\|label\]\]"), "{out}");
    assert_wikilink_text(&out, "[[a#sec|label]]");
}

/// Parses `md` back: no live link, no `[[` Crystalline would read as a wikilink, and the
/// text reads `shown`.
fn assert_wikilink_text(md: &str, shown: &str) {
    assert!(!md.contains("[["), "{md}");
    let mut text = String::new();
    for event in Parser::new_ext(md, Options::all()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => panic!("live link {dest_url} in {md}"),
            Event::Text(t) => text.push_str(&t),
            _ => {}
        }
    }
    assert!(text.contains(shown), "{shown} not in {text:?} from {md}");
}

/// A `$` in a wikilink is escaped like the text around it when the block has a pair.
#[test]
fn a_dollar_in_a_wikilink_is_escaped_like_text() {
    let mut d = Document::new(source());
    d.body.push(Block::Paragraph {
        inlines: vec![txt("costs $5 in "), wiki_link("cost$", "cost$")],
        role: None,
        anchor: None,
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains(r"\[\[cost\$\]\]"), "{md}");
    assert!(md.contains(r"costs \$5 in"), "{md}");
}

#[test]
fn every_wikilink_is_text_whatever_its_target() {
    for (target, text, shown) in [
        ("project_plan", "project_plan", "[[project_plan]]"),
        (
            "notes/my_plan.md",
            "notes/my_plan.md",
            "[[notes/my_plan.md]]",
        ),
        ("a", "b", "[[a|b]]"),
        ("a]]b", "a]]b", "[[a]]b]]"),
        ("a|b", "a|b", "[[a|b]]"),
        ("a\nb", "x", "[[a b|x]]"),
        ("ok", "x|y", "[[ok|x|y]]"),
        ("ok", "x]]y", "[[ok|x]]y]]"),
        ("other:Note", "other:Note", "[[other:Note]]"),
    ] {
        let out = render_inline(wiki_link(target, text));
        assert_wikilink_text(&out, shown);
    }
}
/// Parses the rendered Markdown back: no live javascript link and no raw HTML.
fn assert_inert(md: &str) {
    for event in Parser::new_ext(md, Options::all()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                let url = dest_url.to_ascii_lowercase();
                assert!(
                    !url.trim_start().starts_with("javascript:"),
                    "live link {dest_url:?} in {md:?}"
                );
            }
            Event::Html(h) | Event::InlineHtml(h) => panic!("raw html {h:?} in {md:?}"),
            _ => {}
        }
    }
}

#[test]
fn hostile_wikilinks_stay_inert() {
    let cases = [
        ("<javascript:alert(1)>", "<javascript:alert(1)>"),
        ("<script>alert(1)</script>", "x"),
        ("x", "<img src=x onerror=alert(1)>"),
        ("x", "a <b>bold</b> c"),
        ("a] [evil](javascript:x) [b", "a] [evil](javascript:x) [b"),
        ("javascript:alert(1)", "javascript:alert(1)"),
        ("a\\", "b"),
        ("x", "`code` *em* $m$ &amp; ![i](u)"),
    ];
    for (target, text) in cases {
        let out = render_inline(wiki_link(target, text));
        assert_wikilink_text(&out, "[[");
        assert_inert(&out);
    }
}

#[test]
fn wikilinks_with_formatting_in_the_text_are_text() {
    let mut link = wiki_link("x", "label");
    if let Inline::Link { inlines, .. } = &mut link {
        *inlines = vec![Inline::Text {
            text: "label".into(),
            emphasis: false,
            strong: true,
            strike: false,
            mark: None,
            no_label: false,
        }];
    }
    assert_wikilink_text(&render_inline(link), "[[x|label]]");
    let mut link = wiki_link("x", "label");
    if let Inline::Link { inlines, .. } = &mut link {
        *inlines = vec![Inline::Code {
            text: "label".into(),
        }];
    }
    assert_wikilink_text(&render_inline(link), "[[x|label]]");
}

#[test]
fn plain_wikilinks_in_any_script_are_written() {
    assert!(
        render_inline(wiki_link("Straße/日本語 note-1x.md#Sec, it's", "Straße"))
            .ends_with(r"\[\[Straße/日本語 note-1x.md#Sec, it's\|Straße\]\]")
    );
    assert_wikilink_text(
        &render_inline(wiki_link("http://x", "http://x")),
        "[[http://x]]",
    );
}

fn plain_link(target: &str, text: &str) -> Inline {
    Inline::Link {
        target: target.into(),
        title: None,
        internal: false,
        wiki: false,
        inlines: vec![txt(text)],
    }
}

#[test]
fn headings_keep_their_links() {
    let mut d = doc();
    d.properties.title = Some("H a".into());
    d.body = vec![
        Block::Heading {
            level: 1,
            inlines: vec![txt("H "), plain_link("https://b.example/x", "a")],
            anchor: Some(Anchor("h:h-a".into())),
        },
        Block::Heading {
            level: 2,
            inlines: vec![txt("Sub "), plain_link("https://b.example/y", "b")],
            anchor: None,
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("\n# H [a](https://b.example/x)\n"), "{md}");
    assert!(md.contains("\n## Sub [b](https://b.example/y)\n"), "{md}");
}

#[test]
fn wikilinks_with_underscores_are_text() {
    for name in ["_b_", "__init__", "a_b"] {
        let out = render_inline(wiki_link(name, name));
        assert_wikilink_text(&out, &format!("[[{name}]]"));
    }
}

#[test]
fn wikilinks_in_table_cells_keep_the_cell() {
    let mut d = doc();
    d.body = vec![Block::Table {
        caption: None,
        header_rows: 0,
        role: None,
        rows: vec![vec![
            Cell::new(vec![wiki_link("x", "y")]),
            Cell::new(vec![wiki_link("same", "same")]),
        ]],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    let row = md.lines().find(|l| l.contains("same")).expect("row");
    assert_eq!(row.matches(" | ").count(), 1, "{row}");
    assert!(row.contains(r"\[\[x\|y\]\]"), "{row}");
    assert!(row.contains(r"\[\[same\]\]"), "{row}");
    assert!(!md.contains("[["), "{md}");
}

#[test]
fn task_items_inside_lists_get_one_marker() {
    let task = |state, text: &str| Block::Task {
        state,
        inlines: vec![txt(text)],
        anchor: None,
    };
    let list = |ordered, items: Vec<Vec<Block>>| Block::List {
        ordered,
        start: None,
        items,
        anchor: None,
    };
    let md = body_of(vec![
        list(
            false,
            vec![
                vec![task(TaskState::Open, "a")],
                vec![task(TaskState::Done, "b")],
            ],
        ),
        list(false, vec![vec![task(TaskState::Open, "c")]]),
        para("between"),
        list(true, vec![vec![task(TaskState::Done, "d"), para("more")]]),
    ]);
    assert!(md.contains("\n- [ ] a\n- [x] b\n\n* [ ] c\n"), "{md}");
    assert!(md.contains("\n1. [x] d\n\n   more\n"), "{md}");
}

// ---------------------------------------------------------------------------------------
// Spreadsheet logic

fn workbook() -> Document {
    let mut d = doc();
    d.source.format = FormatId::Xlsx;
    d.source.name = "calc.xlsx".into();
    d.body = vec![sheet("Inputs", "Inputs"), sheet("Calc", "Calc")];
    d
}

fn sheet(title: &str, anchor: &str) -> Block {
    Block::Section {
        kind: SectionKind::Sheet,
        title: Some(title.into()),
        anchor: Some(Anchor(anchor.into())),
        blocks: vec![para("values")],
    }
}

fn num(value: f64) -> Option<Value> {
    Some(Value::Number { value, unit: None })
}

fn cell_formula(anchor: &str, expr: &str, refs: &[&str], role: Role, cached: f64) -> Formula {
    Formula {
        role: Some(role),
        cached: num(cached),
        kind: Some(FormulaKind::Cell),
        ..formula(anchor, expr, refs, None)
    }
}

fn copied(anchor: &str, expr: &str, refs: &[&str], pattern: &str, range: &str) -> Formula {
    Formula {
        role: Some(Role::Intermediate),
        cached: num(2.0),
        kind: Some(FormulaKind::Shared),
        pattern: Some(pattern.into()),
        range: Some(Anchor(range.into())),
        ..formula(anchor, expr, refs, None)
    }
}

fn parameter(anchor: &str, label: Option<&str>, value: f64, read_by: u32) -> Parameter {
    Parameter {
        anchor: Anchor(anchor.into()),
        name: None,
        label: label.map(Into::into),
        value: num(value),
        unit: None,
        unit_source: None,
        read_by,
        path: Vec::new(),
    }
}

fn logic_of(d: &Document, math: bool) -> String {
    let md = render(
        d,
        Completeness::Complete,
        &RenderOptions {
            math,
            sections: Some(vec![OutputSection::Logic]),
            ..opts()
        },
    );
    let start = md.find("## Logic").expect("a Logic section");
    md[start..].to_string()
}

#[test]
fn logic_per_sheet_with_patterns_and_counts() {
    let mut d = workbook();
    d.facets.formulas = vec![
        cell_formula("Calc!C1", "=SUM(C2:C4)", &["Calc!C2:C4"], Role::Result, 6.0),
        copied(
            "Calc!C2",
            "=Inputs!B1*B2",
            &["Inputs!B1", "Calc!B2"],
            "p1",
            "Calc!C2:C4",
        ),
        copied(
            "Calc!C3",
            "=Inputs!B1*B3",
            &["Inputs!B1", "Calc!B3"],
            "p1",
            "Calc!C2:C4",
        ),
        copied(
            "Calc!C4",
            "=Inputs!B1*B4",
            &["Inputs!B1", "Calc!B4"],
            "p1",
            "Calc!C2:C4",
        ),
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:rate", "Inputs!$B$1", &["Inputs!B1"], None)
        },
        Formula {
            role: None,
            kind: Some(FormulaKind::Lambda),
            note: Some("parameters: x".into()),
            ..formula("name:Calc!Twice", "LAMBDA(x, 2*x)", &[], None)
        },
    ];
    d.facets.parameters = vec![parameter("Inputs!B1", Some("Rate"), 2.0, 3)];
    let logic = logic_of(&d, true);
    let inputs = logic.find("\n### Inputs\n").expect("Inputs heading");
    let calc = logic.find("\n### Calc\n").expect("Calc heading");
    let names = logic.find("\n### Names\n").expect("Names heading");
    assert!(inputs < calc && calc < names, "{logic}");
    let expected = "### Calc\n\n\
#### Formulas\n\n\
A row with a count above 1 stands for one formula copied over its cells. It shows the first cell.\n\n\
| Cells | Count | Formula | Reads | Role | Value |\n\
| --- | --- | --- | --- | --- | --- |\n\
| C1 | 1 | `=SUM(C2:C4)` | C2:C4 | result | 6 |\n\
| C2:C4 | 3 | `=Inputs!B1*B2` | Inputs!B1 (Rate), B2 | intermediate | 2 |\n\
\n\
#### Results\n\n\
| Cell | Formula | Value |\n\
| --- | --- | --- |\n\
| C1 | `=SUM(C2:C4)` | 6 |\n";
    assert!(logic.contains(expected), "{logic}");
    // A read of another sheet's parameter and a name for it name its label.
    let expected_names = "### Names\n\n\
| Name | Scope | Kind | Refers to | Label | Value | Read by | Note |\n\
| --- | --- | --- | --- | --- | --- | --- | --- |\n\
| rate | workbook | name | `Inputs!$B$1` | Rate |  |  |  |\n\
| Twice | Calc | LAMBDA | `LAMBDA(x, 2*x)` |  |  |  | parameters: x |\n";
    assert!(logic.contains(expected_names), "{logic}");
    // The formulas of a copied group are one row, not one row per cell.
    assert_eq!(logic.matches("`=Inputs!B1*").count(), 1, "{logic}");
}

#[test]
fn parameters_table_shows_unit_source() {
    let mut d = workbook();
    d.facets.parameters = vec![
        Parameter {
            unit: Some("m".into()),
            unit_source: Some("unit-cell".into()),
            ..parameter("Inputs!B5", Some("Diameter"), 10.0, 2)
        },
        Parameter {
            name: Some("rate".into()),
            unit: Some("%".into()),
            unit_source: Some("number-format".into()),
            ..parameter("Inputs!B6", Some("Rate"), 0.05, 1)
        },
        Parameter {
            unit: Some("kN".into()),
            unit_source: Some("header".into()),
            ..parameter("Inputs!C9", None, 4.0, 1)
        },
    ];
    let logic = logic_of(&d, true);
    let expected = "### Inputs\n\n\
#### Parameters\n\n\
| Cell | Name | Label | Value | Unit | Unit from | Read by |\n\
| --- | --- | --- | --- | --- | --- | --- |\n\
| B5 |  | Diameter | 10 | m | cell beside | 2 |\n\
| B6 | rate | Rate | 0.05 | % | number format | 1 |\n\
| C9 |  |  | 4 | kN | column header | 1 |\n";
    assert!(logic.contains(expected), "{logic}");
    assert!(!logic.contains("### Calc"), "{logic}");
}

#[test]
fn math_column_only_when_enabled() {
    let mut d = workbook();
    d.facets.formulas = vec![
        Formula {
            latex: Some(r"\frac{\mathrm{B1}}{2}".into()),
            ..cell_formula("Calc!C1", "=B1/2", &["Calc!B1"], Role::Result, 1.0)
        },
        cell_formula("Calc!C2", "=B2", &["Calc!B2"], Role::Result, 1.0),
    ];
    let with = logic_of(&d, true);
    assert!(
        with.contains("| Cells | Count | Formula | Reads | Role | Value | Math |"),
        "{with}"
    );
    assert!(
        with.contains("| C1 | 1 | `=B1/2` | B1 | result | 1 | $`\\frac{\\mathrm{B1}}{2}`$ |"),
        "{with}"
    );
    assert!(
        with.contains("| C2 | 1 | `=B2` | B2 | result | 1 |  |"),
        "{with}"
    );
    let without = logic_of(&d, false);
    assert!(!without.contains("Math"), "{without}");
    assert!(!without.contains('$'), "{without}");
    assert!(
        without.contains("| Cells | Count | Formula | Reads | Role | Value |\n"),
        "{without}"
    );
    // A workbook without LaTeX has no Math column either.
    d.facets.formulas[0].latex = None;
    assert!(!logic_of(&d, true).contains("Math"));
}

#[test]
fn results_table_lists_cached_values() {
    let mut d = workbook();
    d.facets.formulas = vec![
        Formula {
            cached: Some(Value::Text {
                value: "SAFE".into(),
            }),
            ..cell_formula(
                "Calc!B9",
                "=IF(B8>1,\"SAFE\",\"NOT SAFE\")",
                &["Calc!B8"],
                Role::Result,
                0.0,
            )
        },
        Formula {
            cached: None,
            ..cell_formula("Calc!B10", "=B9", &["Calc!B9"], Role::Result, 0.0)
        },
        cell_formula("Calc!B8", "=B7*2", &["Calc!B7"], Role::Intermediate, 1.5),
        Formula {
            role: Some(Role::Result),
            cached: num(4.0),
            ..copied("Calc!D2", "=C2*2", &["Calc!C2"], "p1", "Calc!D2:D3")
        },
        Formula {
            role: Some(Role::Result),
            cached: num(6.0),
            ..copied("Calc!D3", "=C3*2", &["Calc!C3"], "p1", "Calc!D2:D3")
        },
    ];
    let logic = logic_of(&d, true);
    let expected = "#### Results\n\n\
For formulas copied over several cells the first cell is shown.\n\n\
| Cell | Formula | Value |\n\
| --- | --- | --- |\n\
| B9 | `=IF(B8>1,\"SAFE\",\"NOT SAFE\")` | SAFE |\n\
| B10 | `=B9` | not calculated in file |\n\
| D2:D3 | `=C2*2` | 4 |\n";
    assert!(logic.contains(expected), "{logic}");
    assert!(!logic[logic.find("#### Results").unwrap()..].contains("| B8 |"));
}

#[test]
fn hidden_logic_lists_udf_and_external() {
    let mut d = workbook();
    d.facets.formulas = vec![
        cell_formula(
            "Calc!C1",
            "=myFunc(B1)+[1]!addin_f(B2)",
            &["Calc!B1"],
            Role::Result,
            1.0,
        ),
        cell_formula("Calc!C2", "=MYFUNC(B2)", &["Calc!B2"], Role::Result, 1.0),
        cell_formula("Calc!C3", "=NOW()+\"RAND()\"", &[], Role::Constant, 1.0),
        Formula {
            kind: Some(FormulaKind::DataTable),
            range: Some(Anchor("Calc!B5:B11".into())),
            note: Some("what-if data table: column input A2".into()),
            ..cell_formula("Calc!B5", "=TABLE(,A2)", &["Calc!A2"], Role::Result, 2.0)
        },
        Formula {
            kind: Some(FormulaKind::Spill),
            range: Some(Anchor("Calc!E1:E9".into())),
            ..cell_formula("Calc!E1", "=SEQUENCE(9)", &[], Role::Constant, 1.0)
        },
        Formula {
            kind: Some(FormulaKind::Spill),
            range: Some(Anchor("Calc!F1".into())),
            ..cell_formula("Calc!F1", "=SUM(E1#)", &[], Role::Result, 45.0)
        },
    ];
    let embedded = |kind: &str, name: &str, detail: &str, target: Option<&str>| Embedded {
        text: None,
        kind: kind.into(),
        name: name.into(),
        detail: Some(detail.into()),
        target: target.map(Into::into),
    };
    d.facets.embedded = vec![
        embedded("macro", "Module1", "VBA module, never run", None),
        embedded("user-function", "myFunc", "VBA module", Some("Module1")),
        embedded(
            "external-workbook",
            "data.xlsx",
            "[2] in formulas, never opened",
            Some("data.xlsx"),
        ),
        embedded(
            "add-in",
            "Tools.xlam",
            "[1] in formulas, never opened",
            Some("C:\\Tools.xlam"),
        ),
        embedded("user-function", "[1]!addin_f", "C:\\Tools.xlam", None),
    ];
    d.properties.custom.insert(
        "calc_mode".into(),
        Value::Text {
            value: "manual".into(),
        },
    );
    d.properties
        .custom
        .insert("iterative_calculation".into(), Value::Bool { value: true });
    d.properties.custom.insert(
        "iteration_count".into(),
        Value::Number {
            value: 100.0,
            unit: None,
        },
    );
    let logic = logic_of(&d, true);
    let expected = "### Hidden logic\n\n\
| What | Where | Detail |\n\
| --- | --- | --- |\n\
| user function | `myFunc` | VBA module `Module1`, used in 2 formulas |\n\
| user function | `[1]!addin_f` | C:\\\\Tools.xlam, used in 1 formula |\n\
| add-in | Tools.xlam | \\[1\\] in formulas, never opened `C:\\Tools.xlam` |\n\
| external workbook | data.xlsx | \\[2\\] in formulas, never opened `data.xlsx` |\n\
| VBA module | Module1 | VBA module, never run |\n\
| data table | Calc!B5:B11 | `=TABLE(,A2)` what-if data table: column input A2 |\n\
| spill range | Calc!E1:E9 | `=SEQUENCE(9)` |\n\
| volatile function | NOW | in 1 formula: Calc!C3 |\n\
| calculation | workbook | manual, iterative calculation on (100 steps) |\n";
    assert!(logic.contains(expected), "{logic}");
    // A spill formula that fills only its own cell is no spill range.
    assert!(!logic.contains("| spill range | Calc!F1 |"), "{logic}");
}

#[test]
fn stale_results_warning_is_a_callout_at_the_top() {
    let mut d = workbook();
    d.facets.formulas = vec![cell_formula(
        "Calc!C1",
        "=B1",
        &["Calc!B1"],
        Role::Result,
        1.0,
    )];
    d.losses = vec![loss(
        "document",
        "stored results may be old: calculation is set to manual; 1 formula has no stored result",
        LossReason::Uncertain,
        Severity::Warning,
    )];
    let logic = logic_of(&d, true);
    assert!(
        logic.starts_with(
            "## Logic\n\n\
> [!WARNING] Stored results may be old\n\
> Calculation is set to manual; 1 formula has no stored result. Rezzer does not calculate: the values shown are the ones stored in the file.\n\n\
### Calc\n"
        ),
        "{logic}"
    );
}

/// The lines inside the first mermaid fence of `md`.
fn mermaid_lines(md: &str) -> Vec<&str> {
    let start = md.find("```mermaid\n").expect("a mermaid fence") + 11;
    let end = md[start..].find("\n```").expect("fence end") + start;
    md[start..end].lines().collect()
}

/// A node line is `    <id><open>"<label>"<close>` with an id of `[A-Za-z0-9_]` and no raw
/// quote in the label; an edge line joins two such ids.
fn assert_valid_mermaid(lines: &[&str]) {
    assert_eq!(lines[0], "flowchart LR");
    let id_ok =
        |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    for line in &lines[1..] {
        let line = line.strip_prefix("    ").expect("indented");
        if let Some((from, rest)) = line.split_once(" -->") {
            assert!(id_ok(from), "{line}");
            let to = match rest.strip_prefix("|\"") {
                Some(r) => {
                    let (label, to) = r.split_once("\"| ").expect("edge label");
                    assert!(!label.contains('"'), "{line}");
                    to
                }
                None => rest.trim_start(),
            };
            assert!(id_ok(to), "{line}");
            continue;
        }
        let open = line.find('"').expect("a quoted label");
        let close = line.rfind('"').expect("a quoted label");
        assert!(
            id_ok(line[..open].trim_end_matches(['[', '(', '{'])),
            "{line}"
        );
        assert!(!line[open + 1..close].contains('"'), "{line}");
    }
}

#[test]
fn sheet_name_with_quote_renders_valid_mermaid() {
    let mut d = workbook();
    let q = "'It''s \"x\" [1]'";
    d.body = vec![sheet("It's \"x\" [1]", q)];
    let a1 = format!("{q}!A1");
    let b1 = format!("{q}!B1");
    d.facets.formulas = vec![cell_formula(&b1, "=A1*2", &[&a1], Role::Result, 2.0)];
    d.facets.graphs = vec![Graph {
        id: "dependencies".into(),
        kind: "dependency".into(),
        nodes: vec![
            Node {
                kind: Some("parameters".into()),
                anchor: Some(Anchor(a1.clone())),
                ..node("v1", &a1)
            },
            Node {
                kind: Some("formula".into()),
                anchor: Some(Anchor(b1.clone())),
                ..node("f1", &b1)
            },
        ],
        edges: vec![edge("v1", "f1", "feeds")],
    }];
    let logic = logic_of(&d, true);
    assert!(logic.contains("### It's \"x\" \\[1\\]\n"), "{logic}");
    assert!(
        logic.contains("| B1 | 1 | `=A1*2` | A1 | result | 2 |"),
        "{logic}"
    );
    let lines = mermaid_lines(&logic);
    assert_valid_mermaid(&lines);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[1].contains("#quot;x#quot;"), "{lines:?}");
}

fn big_graph(sheets: usize, per_sheet: usize) -> Graph {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for s in 0..sheets {
        for i in 0..per_sheet {
            let a = format!("'S {s}'!A{i}");
            nodes.push(Node {
                kind: Some("formula".into()),
                anchor: Some(Anchor(a.clone())),
                ..node(&format!("f{s}_{i}"), &a)
            });
            if i > 0 {
                edges.push(edge(
                    &format!("f{s}_{}", i - 1),
                    &format!("f{s}_{i}"),
                    "feeds",
                ));
            }
        }
        if s > 0 {
            edges.push(edge(&format!("f{}_0", s - 1), &format!("f{s}_0"), "feeds"));
            edges.push(edge(&format!("f{}_1", s - 1), &format!("f{s}_1"), "feeds"));
        }
    }
    nodes.push(Node {
        kind: Some("name".into()),
        anchor: Some(Anchor("name:rate".into())),
        ..node("n1", "name:rate")
    });
    edges.push(edge("n1", "f0_0", "feeds"));
    Graph {
        id: "dependencies".into(),
        kind: "dependency".into(),
        nodes,
        edges,
    }
}

#[test]
fn big_graph_collapses_to_sheets() {
    let mut d = workbook();
    d.body = (0..3)
        .map(|s| sheet(&format!("S {s}"), &format!("'S {s}'")))
        .collect();
    d.facets.formulas = vec![cell_formula(
        "'S 0'!A1",
        "=A0",
        &["'S 0'!A0"],
        Role::Result,
        1.0,
    )];
    d.facets.graphs = vec![big_graph(3, 100)];
    let logic = logic_of(&d, true);
    assert!(
        logic.contains(
            "The graph has 301 nodes and 302 edges, more than can be drawn, so it shows one box per sheet. A number on an arrow counts the links it stands for.\n```mermaid\n"
        ),
        "{logic}"
    );
    let lines = mermaid_lines(&logic);
    assert_valid_mermaid(&lines);
    let text = lines.join("\n");
    assert!(
        text.contains("[\"S 0\"]") && text.contains("[\"S 2\"]"),
        "{text}"
    );
    assert!(text.contains("{{\"Names\"}}"), "{text}");
    // Two links from S 0 to S 1 become one arrow with their count; links inside a sheet
    // are no arrows.
    assert!(text.contains("-->|\"2\"|"), "{text}");
    assert_eq!(lines.len(), 1 + 4 + 3, "{text}");

    // Too many sheets even for the collapsed graph: a note instead of a fence.
    d.facets.graphs = vec![big_graph(250, 2)];
    let logic = logic_of(&d, true);
    let deps = &logic[logic.find("### Dependencies").expect("Dependencies")..];
    assert!(!deps.contains("```mermaid"), "{deps}");
    assert!(
        deps.contains(
            "The graph has 501 nodes and 749 edges on 250 sheets, too many to draw even with one box per sheet. The model JSON has the whole graph."
        ),
        "{deps}"
    );
}

#[test]
fn small_dependency_graph_uses_shapes_and_pattern_counts() {
    let mut d = workbook();
    d.facets.formulas = vec![
        copied("Calc!C2", "=B2", &["Calc!B2"], "p1", "Calc!C2:C3"),
        copied("Calc!C3", "=B3", &["Calc!B3"], "p1", "Calc!C2:C3"),
    ];
    let typed = |id: &str, label: &str, kind: &str| Node {
        kind: Some(kind.into()),
        anchor: Some(Anchor(label.into())),
        ..node(id, label)
    };
    d.facets.graphs = vec![Graph {
        id: "dependencies".into(),
        kind: "dependency".into(),
        nodes: vec![
            typed("v1", "Calc!B2:B3", "parameters"),
            typed("p1", "Calc!C2:C3", "group"),
            typed("n1", "name:rate", "name"),
        ],
        edges: vec![edge("v1", "p1", "feeds"), edge("n1", "p1", "feeds")],
    }];
    let logic = logic_of(&d, true);
    let expected = "### Dependencies\n\n\
Arrows point from what is read to what reads it. Double boxes are formulas copied over several cells, round boxes are parameters, hexagons are names.\n\
```mermaid\n\
flowchart LR\n    \
n0([\"Calc!B2:B3\"])\n    \
n1[[\"Calc!C2:C3, 2 formulas\"]]\n    \
n2{{\"name:rate\"}}\n    \
n0 --> n1\n    \
n2 --> n1\n\
```\n";
    assert!(logic.contains(expected), "{logic}");
}

#[test]
fn rules_table_per_sheet() {
    let mut d = workbook();
    d.facets.rules = vec![Rule {
        kind: "validation".into(),
        anchor: Anchor("Inputs!C6:C9".into()),
        detail: "whole greaterThan".into(),
        formulas: vec!["E6".into()],
        message: Some("Must be | big".into()),
    }];
    let logic = logic_of(&d, true);
    let expected = "### Inputs\n\n\
#### Rules\n\n\
| Kind | Cells | Rule | Formulas | Message |\n\
| --- | --- | --- | --- | --- |\n\
| validation | C6:C9 | whole greaterThan | `E6` | Must be \\| big |\n";
    assert!(logic.contains(expected), "{logic}");
}

#[test]
fn csv_derived_formulas_keep_the_plain_layout() {
    // A CSV document has a sheet section and sheet-like anchors, but it is no workbook.
    let mut d = doc();
    d.source.format = FormatId::Csv;
    d.body = vec![sheet("data", "data")];
    d.facets.formulas = vec![Formula {
        dialect: "derived".into(),
        ..formula("data!C:C", "Total = A + B", &["data!A:A"], None)
    }];
    let logic = logic_of(&d, true);
    assert!(
        logic.starts_with(
            "## Logic\n\nFound in the data, not written as formulas in the file.\n\n| Cells | Formula | Reads | Role | Value |\n"
        ),
        "{logic}"
    );
}

#[test]
fn parameter_runs_fold_into_one_row() {
    let mut d = workbook();
    let mut list: Vec<Parameter> = (0..5)
        .map(|i| Parameter {
            unit: Some("m".into()),
            unit_source: Some("header".into()),
            ..parameter(
                &format!("Inputs!E{}", 49 + i),
                Some("t"),
                0.1 * f64::from(i + 1),
                2,
            )
        })
        .collect();
    // A row without labels, read counts differ.
    list.extend((0..3).map(|i| {
        parameter(
            &format!("Inputs!{}35", ['F', 'G', 'H'][i]),
            None,
            f64::from(i as u32),
            1 + i as u32,
        )
    }));
    // Two cells are no run; a named cell breaks one.
    list.push(parameter("Inputs!A1", Some("x"), 1.0, 1));
    list.push(parameter("Inputs!A2", Some("x"), 2.0, 1));
    d.facets.parameters = list;
    let logic = logic_of(&d, true);
    let expected = "#### Parameters\n\n\
A row with a cell range stands for values next to each other that play one part.\n\n\
| Cell | Name | Label | Value | Unit | Unit from | Read by |\n\
| --- | --- | --- | --- | --- | --- | --- |\n\
| E49:E53 |  | t | 0.1, 0.2, 0.3 ..., 0.5 (5 values) | m | column header | 2 each |\n\
| F35:H35 |  |  | 0, 1, 2 (3 values) |  |  | 1 to 3 each |\n\
| A1 |  | x | 1 |  |  | 1 |\n\
| A2 |  | x | 2 |  |  | 1 |\n";
    assert!(logic.contains(expected), "{logic}");
}

#[test]
fn small_group_that_skips_cells_lists_them() {
    let mut d = workbook();
    d.facets.formulas = vec![
        copied("Calc!B30", "=A30", &["Calc!A30"], "p1", "Calc!B30:B33"),
        cell_formula("Calc!B31", "=1", &[], Role::Constant, 1.0),
        copied("Calc!B33", "=A33", &["Calc!A33"], "p1", "Calc!B30:B33"),
    ];
    let logic = logic_of(&d, true);
    assert!(logic.contains("| B30, B33 | 2 | `=A30` | A30 |"), "{logic}");
}

#[test]
fn results_of_a_mixed_group_are_only_its_result_cells() {
    let mut d = workbook();
    let member = |anchor: &str, expr: &str, role: Role, value: f64| Formula {
        role: Some(role),
        cached: num(value),
        ..copied(anchor, expr, &[], "p1", "Calc!C2:C4")
    };
    d.facets.formulas = vec![
        member("Calc!C2", "=B2", Role::Intermediate, 1.0),
        member("Calc!C3", "=B3", Role::Result, 2.0),
        member("Calc!C4", "=B4", Role::Result, 3.0),
    ];
    let logic = logic_of(&d, true);
    assert!(
        logic.contains("| C2:C4 | 3 | `=B2` |  | intermediate, result | 1 |"),
        "{logic}"
    );
    let results = &logic[logic.find("#### Results").expect("Results")..];
    assert!(results.contains("| C3:C4 | `=B3` | 2 |"), "{results}");
    assert!(!results.contains("C2"), "{results}");
}

#[test]
fn a_group_that_misses_cells_of_its_area_says_so() {
    let mut d = workbook();
    let mut list: Vec<Formula> = (2..=8)
        .map(|r| {
            copied(
                &format!("Calc!C{r}"),
                &format!("=B{r}"),
                &[],
                "p1",
                "Calc!C2:C9",
            )
        })
        .collect();
    list.push(cell_formula("Calc!C9", "=0", &[], Role::Constant, 0.0));
    d.facets.formulas = list;
    let logic = logic_of(&d, true);
    assert!(
        logic.contains("| C2:C9 (7 of 8 cells) | 7 | `=B2` |"),
        "{logic}"
    );
}

#[test]
fn parameter_runs_need_the_same_label_on_every_cell() {
    // A label left of B1 only: B2:B4 have none in the model, so they keep their own rows.
    let mut d = workbook();
    let mut list = vec![parameter("Inputs!B1", Some("Pressure"), 10.0, 1)];
    list.extend((2..=4).map(|r| parameter(&format!("Inputs!B{r}"), None, f64::from(r * 10), 1)));
    d.facets.parameters = list;
    let logic = logic_of(&d, true);
    let expected = "| Cell | Name | Label | Value | Unit | Unit from | Read by |\n\
| --- | --- | --- | --- | --- | --- | --- |\n\
| B1 |  | Pressure | 10 |  |  | 1 |\n\
| B2:B4 |  |  | 20, 30, 40 (3 values) |  |  | 1 each |\n";
    assert!(logic.contains(expected), "{logic}");
    assert!(!logic.contains("B1:B4"), "{logic}");
}

#[test]
fn mermaid_labels_escape_dollars() {
    let mut d = workbook();
    let q = "'a$$x^$$b'";
    d.body = vec![sheet("a$$x^$$b", q)];
    let a1 = format!("{q}!A1");
    let b1 = format!("{q}!B1");
    d.facets.formulas = vec![cell_formula(&b1, "=A1", &[&a1], Role::Result, 1.0)];
    d.facets.graphs = vec![Graph {
        id: "dependencies".into(),
        kind: "dependency".into(),
        nodes: vec![
            Node {
                kind: Some("parameters".into()),
                ..node("v1", &a1)
            },
            Node {
                kind: Some("formula".into()),
                ..node("f1", &b1)
            },
        ],
        edges: vec![edge("v1", "f1", "feeds")],
    }];
    let logic = logic_of(&d, true);
    let lines = mermaid_lines(&logic);
    assert_valid_mermaid(&lines);
    assert!(lines.iter().all(|l| !l.contains('$')), "{lines:?}");
    assert!(lines[1].contains("a#36;#36;x^#36;#36;b"), "{lines:?}");
}

#[test]
fn sheet_heading_that_clashes_with_a_section_says_sheet() {
    let mut d = workbook();
    d.body = vec![sheet("Names", "Names"), sheet("Calc", "Calc")];
    d.facets.formulas = vec![
        cell_formula("Names!B1", "=A1", &["Names!A1"], Role::Result, 1.0),
        cell_formula("Calc!B1", "=A1", &["Calc!A1"], Role::Result, 1.0),
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:rate", "Names!$A$1", &["Names!A1"], None)
        },
    ];
    let logic = logic_of(&d, true);
    assert!(logic.contains("\n### Sheet: Names\n"), "{logic}");
    assert!(logic.contains("\n### Calc\n"), "{logic}");
    assert_eq!(logic.matches("\n### Names\n").count(), 1, "{logic}");
}

#[test]
fn a_picture_not_extracted_says_why_it_needs_a_look() {
    let mut d = doc();
    d.body = vec![Block::Media {
        asset: "page-3".into(),
        alt: None,
        anchor: None,
    }];
    d.assets = vec![
        Asset {
            id: "page-3".into(),
            path: None,
            sha256: String::new(),
            mime: "image/png".into(),
            caption: None,
            alt: Some("no text layer".into()),
            needs_vision: true,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        },
        Asset {
            id: "img2".into(),
            path: None,
            sha256: String::new(),
            mime: "image/jpeg".into(),
            caption: None,
            alt: None,
            needs_vision: false,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    // The list of pictures that need vision says why each needs a look.
    assert!(
        md.contains(
            "| Picture | File | Caption | Note |\n| --- | --- | --- | --- |\n\
             | page-3 | not extracted |  | no text layer |\n"
        ),
        "{md}"
    );
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("Picture page-3 (image/png, no text layer) is not extracted."),
        "{md}"
    );
    d.body = vec![Block::Media {
        asset: "img2".into(),
        alt: None,
        anchor: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("Picture img2 (image/jpeg) is not extracted."),
        "{md}"
    );
}

#[test]
fn a_picture_at_several_places_says_each_place() {
    // One asset drawn at two places: each place says its own words, the list of pictures that
    // need vision has the asset once with its own words.
    let mut d = doc();
    let place = |alt: &str| Block::Media {
        asset: "page-1-pic-1".into(),
        alt: Some(alt.into()),
        anchor: None,
    };
    d.body = vec![
        place("small picture, box 1, 2 to 3, 4"),
        place("small picture, box 5, 6 to 7, 8"),
    ];
    let mut a = asset("page-1-pic-1", None, "image/png", true);
    a.alt = Some("small picture, pages 1, 2".into());
    d.assets = vec![a.clone()];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "Picture page-1-pic-1 (image/png, small picture, box 1, 2 to 3, 4) is not extracted."
        ),
        "{md}"
    );
    assert!(
        md.contains(
            "Picture page-1-pic-1 (image/png, small picture, box 5, 6 to 7, 8) is not extracted."
        ),
        "{md}"
    );
    assert_eq!(md.matches("| page-1-pic-1 |").count(), 1, "{md}");
    assert!(md.contains("| small picture, pages 1, 2 |"), "{md}");
    // With a file, the place's words are the alt text of the picture link.
    a.path = Some("f.pdf.assets/page-1-pic-1.png".into());
    d.assets = vec![a];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("![small picture, box 5, 6 to 7, 8](f.pdf.assets/page-1-pic-1.png)"),
        "{md}"
    );
}

/// Every link and image destination in `md`, in order, as a Markdown reader sees them.
fn destinations(md: &str) -> Vec<String> {
    Parser::new_ext(md, Options::ENABLE_TABLES)
        .filter_map(|e| match e {
            Event::Start(Tag::Link { dest_url, .. })
            | Event::Start(Tag::Image { dest_url, .. }) => Some(dest_url.to_string()),
            _ => None,
        })
        .collect()
}

fn asset(id: &str, path: Option<&str>, mime: &str, needs_vision: bool) -> Asset {
    Asset {
        id: id.into(),
        path: path.map(str::to_string),
        sha256: String::new(),
        mime: mime.into(),
        caption: None,
        alt: None,
        needs_vision,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }
}

#[test]
fn pictures_and_attachments_link_to_their_files() {
    let mut d = doc();
    d.body = vec![Block::Media {
        asset: "page-1".into(),
        alt: None,
        anchor: None,
    }];
    let mut file = asset(
        "attachment-1",
        Some("50% #2.assets/attachment-1.txt"),
        "text/plain",
        false,
    );
    file.caption = Some("notes.txt".into());
    d.assets = vec![
        asset(
            "page-1",
            Some("50% #2.assets/page-1.png"),
            "image/png",
            true,
        ),
        file,
    ];
    d.facets.embedded = vec![Embedded {
        kind: "attachment".into(),
        name: "notes.txt".into(),
        detail: Some("text/plain, 5 bytes".into()),
        target: None,
        text: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    // The picture in the body, the File column of the vision table and the attachment's row:
    // `%` and `#` of the path are encoded, so a reader that splits at `#` or decodes `%` finds
    // the file.
    assert_eq!(
        destinations(&md),
        [
            "50%25%20%232.assets/page-1.png",
            "50%25%20%232.assets/attachment-1.txt",
            "50%25%20%232.assets/page-1.png",
        ],
        "{md}"
    );
    assert!(!md.contains('`'), "{md}");
}

/// A file of no type Rezzer can tell (`.bin`) is taken by no Crystalline import, so a link to
/// it would lead to no file there: its path is named in code, in the body, the vision table and
/// the attachment row, and nothing links it.
#[test]
fn an_untyped_file_is_named_in_code_and_never_linked() {
    let mut d = doc();
    d.body = vec![Block::Media {
        asset: "mail-3-2".into(),
        alt: None,
        anchor: None,
    }];
    let mut file = asset(
        "attachment-1",
        Some("a.assets/attachment-1.bin"),
        "x/y",
        false,
    );
    file.caption = Some("data.dat".into());
    d.assets = vec![
        asset(
            "mail-3-2",
            Some("a.assets/mail-3-2.bin"),
            "image/jpeg",
            true,
        ),
        file,
    ];
    d.facets.embedded = vec![Embedded {
        kind: "attachment".into(),
        name: "data.dat".into(),
        detail: None,
        target: None,
        text: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(destinations(&md), Vec::<String>::new(), "{md}");
    assert!(
        md.contains(
            "Picture mail-3-2 (image/jpeg) is written as `a.assets/mail-3-2.bin`, not linked: \
             its bytes show no type Rezzer can tell."
        ),
        "{md}"
    );
    assert!(
        md.contains("| mail-3-2 | `a.assets/mail-3-2.bin` |"),
        "{md}"
    );
    assert!(md.contains("| `a.assets/attachment-1.bin` |"), "{md}");
}

/// A picture whose written file is no picture (the pipeline gave it the type its bytes
/// confirm, here text) is linked as a file, never shown as a picture.
#[test]
fn a_picture_whose_file_is_no_picture_is_a_link() {
    let mut d = doc();
    d.body = vec![Block::Media {
        asset: "mail-2".into(),
        alt: None,
        anchor: None,
    }];
    d.assets = vec![asset(
        "mail-2",
        Some("a.assets/mail-2.txt"),
        "text/plain",
        true,
    )];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("!["), "{md}");
    assert!(md.contains("[mail-2](a.assets/mail-2.txt)"), "{md}");
}

#[test]
fn links_keep_their_fragments_and_percent_codes() {
    let link = |target: &str| Inline::Link {
        target: target.into(),
        title: None,
        internal: target.starts_with('#'),
        wiki: false,
        inlines: vec![txt("here")],
    };
    let md = body_of(vec![Block::paragraph(vec![
        link("#numbers"),
        txt(" and "),
        link("https://example.org/a%20b?q=1#part"),
    ])]);
    assert_eq!(
        destinations(&md),
        ["#numbers", "https://example.org/a%20b?q=1#part"],
        "{md}"
    );
}

use rezzer_model::{FieldAction, FileFacts, FormField, Signature};

fn form_field(name: &str, role: Role, calc: Option<u32>, flags: &[&str]) -> FormField {
    FormField {
        anchor: Anchor(format!("field:{name}")),
        name: name.into(),
        label: None,
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: None,
        role: Some(role),
        format: None,
        calc_order: calc,
        actions: Vec::new(),
        flags: flags.iter().map(|f| f.to_string()).collect(),
        options: Vec::new(),
        pages: vec![1],
        group: None,
    }
}

fn calculate(field: &mut FormField, script: &str, words: Option<&str>) {
    field.actions.push(FieldAction {
        trigger: "calculate".into(),
        script: script.into(),
        words: words.map(str::to_string),
    });
}

fn js_formula(name: &str, script: &str, reads: &[&str], note: Option<&str>) -> Formula {
    Formula {
        anchor: Anchor(format!("field:{name}")),
        expression: script.into(),
        dialect: "pdf-js".into(),
        references: reads.iter().map(|r| Anchor(format!("field:{r}"))).collect(),
        cached: None,
        role: Some(Role::Result),
        pattern: None,
        latex: None,
        note: note.map(str::to_string),
        kind: None,
        range: None,
        original: None,
    }
}

/// A form: Source is typed in, Mirror copies it, Total sums both, Odd reads a field whose name
/// it builds.
fn form_document() -> Document {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    let mut source = form_field("Source", Role::Input, None, &[]);
    source.value = Some(Value::Text { value: "5".into() });
    source.label = Some("Your number".into());
    let mirror_js = r#"event.value = this.getField("Source").value;"#;
    let mut mirror = form_field("Mirror", Role::Result, Some(1), &["read-only"]);
    calculate(&mut mirror, mirror_js, None);
    let total_js = r#"AFSimple_Calculate("SUM", new Array("Source", "Mirror"));"#;
    let mut total = form_field("Total", Role::Result, Some(2), &[]);
    total.format = Some("number, 2 decimals".into());
    calculate(&mut total, total_js, Some("sum of Source, Mirror"));
    let odd_js = r#"event.value = this.getField("S" + n).value;"#;
    let mut odd = form_field("Odd", Role::Result, None, &[]);
    calculate(&mut odd, odd_js, None);
    d.facets.fields = vec![source, mirror, total, odd];
    d.facets.formulas = vec![
        js_formula("Mirror", mirror_js, &["Source"], None),
        js_formula("Total", total_js, &["Source", "Mirror"], None),
        js_formula("Odd", odd_js, &[], Some("reads unknown fields, see script")),
    ];
    let node = |name: &str, label: &str| Node {
        id: format!("f{name}"),
        label: label.into(),
        kind: None,
        anchor: Some(Anchor(format!("field:{name}"))),
    };
    d.facets.graphs = vec![Graph {
        id: "form".into(),
        kind: "dependency".into(),
        nodes: vec![
            node("Source", "Source (input)"),
            node("Mirror", "Mirror (result, calc 1)"),
            node("Total", "Total (result, calc 2)"),
        ],
        edges: vec![
            edge("fMirror", "fSource", "reads"),
            edge("fTotal", "fSource", "reads"),
            edge("fTotal", "fMirror", "reads"),
        ],
    }];
    d
}

#[test]
fn facts_in_frontmatter_after_losses() {
    let mut d = doc();
    d.properties.authors = vec!["Ann".into()];
    d.properties.facts = FileFacts {
        pages: Some(3),
        tagged: Some(false),
        encrypted: Some(false),
        signed: Some(true),
        signatures: Some(1),
        revisions: Some(2),
        form_fields: Some(4),
        has_javascript: Some(true),
        layers: None,
    };
    let md = render(&d, Completeness::Complete, &opts());
    let fm = frontmatter_of(&md);
    assert!(
        fm.contains(
            "losses: 0\npages: 3\ntagged: false\nencrypted: false\nsigned: true\nsignatures: 1\n\
             revisions: 2\nform_fields: 4\nhas_javascript: true\nauthors: [\"Ann\"]\n"
        ),
        "{fm}"
    );
    // A document without facts has none of these keys.
    let md = render(&doc(), Completeness::Complete, &opts());
    assert!(!frontmatter_of(&md).contains("pages:"), "{md}");
}

#[test]
fn form_logic_table_and_mermaid() {
    let md = render(&form_document(), Completeness::Complete, &opts());
    let logic = md.split("\n## Logic\n").nth(1).expect("a logic section");
    let want = "\n### Form\n\n\
        | Field | Type | Role | Value | Format | Rule | Reads | Flags |\n\
        | --- | --- | --- | --- | --- | --- | --- | --- |\n\
        | Source (Your number) | text | input | 5 |  |  |  |  |\n\
        | Mirror | text | result (calc 1) |  |  | script, see below | Source | read-only |\n\
        | Total | text | result (calc 2) |  | number, 2 decimals | sum of Source, Mirror | Source, Mirror |  |\n\
        | Odd | text | result |  |  | script, see below | unknown, see script |  |\n\n\
        ### Graph: form\n\n\
        Kind dependency, 3 nodes, 3 edges.\n```mermaid\nflowchart LR\n";
    assert!(logic.starts_with(want), "{logic}");
    assert_valid_mermaid(&mermaid_lines(logic));
    let calcs = logic
        .split("\n### Calculations\n\n")
        .nth(1)
        .expect("the calculations");
    assert!(
        calcs.starts_with(
            "Mirror, calc 1:\n```javascript\nevent.value = this.getField(\"Source\").value;\n```\n\n\
             Total, calc 2:\n```javascript\n"
        ),
        "{calcs}"
    );
    assert!(calcs.contains("\n\nOdd:\n```javascript\n"), "{calcs}");
    // The calculations are not repeated in a formula table.
    assert!(!md.contains("| Cells | Formula |"), "{md}");
    assert_eq!(md.matches("```mermaid").count(), 1, "{md}");
}

/// A page section with its marker and the given blocks.
fn page(n: u32, blocks: Vec<Block>) -> Block {
    let mut all = vec![Block::Paragraph {
        inlines: vec![Inline::Status {
            text: format!("Page {n}"),
            color: StatusColor::Grey,
        }],
        role: Some("page".into()),
        anchor: None,
    }];
    all.extend(blocks);
    Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(Anchor(format!("p{n}"))),
        blocks: all,
    }
}

fn anchored(text: &str, anchor: &str) -> Block {
    Block::Paragraph {
        inlines: vec![txt(text)],
        role: None,
        anchor: Some(Anchor(anchor.into())),
    }
}

fn note(kind: &str, anchor: &str, quoted: Option<&str>, body: &str) -> Annotation {
    Annotation {
        kind: kind.into(),
        author: Some("Ann".into()),
        date: Some("2026-01-02T10:00:00Z".into()),
        anchor: Some(Anchor(anchor.into())),
        quoted: quoted.map(str::to_string),
        body: vec![txt(body)],
        replies: Vec::new(),
        resolved: None,
    }
}

fn paged_document() -> Document {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.body = vec![
        page(
            1,
            vec![
                anchored("First words.", "p1:b1"),
                anchored("Second words.", "p1:b2"),
            ],
        ),
        page(2, vec![anchored("Third words.", "p2:b1")]),
    ];
    d
}

#[test]
fn annotation_renders_next_to_its_block() {
    let mut d = paged_document();
    let mut hl = note("highlight", "p1:b1", Some("First"), "Check this.");
    hl.replies = vec![Annotation {
        kind: "note".into(),
        author: Some("Bob".into()),
        date: None,
        anchor: None,
        quoted: None,
        body: vec![txt("Done.")],
        replies: Vec::new(),
        resolved: None,
    }];
    hl.resolved = Some(true);
    d.facets.annotations = vec![hl];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "First words.\n\n\
             > [!NOTE] Highlight by Ann, 2026-01-02T10:00:00Z\n\
             > > First\n\
             >\n\
             > :status[Resolved]{green}\n\
             >\n\
             > Check this.\n\
             >\n\
             > - **note** by Bob\n\
             >\n\
             >   Done.\n\n\
             Second words."
        ),
        "{md}"
    );
    // Shown at its passage, it is not listed again.
    assert!(!md.contains("## Annotations"), "{md}");
}

#[test]
fn page_annotation_at_end_of_page() {
    let mut d = paged_document();
    let mut sticky = note("note", "p1", None, "About the whole page.");
    sticky.author = None;
    d.facets.annotations = vec![
        sticky,
        note("note", "p9:b1", None, "On a page that is not there."),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "Second words.\n\n\
             > [!NOTE] Note, 2026-01-02T10:00:00Z\n\
             > About the whole page.\n\n\
             :status[Page 2]{grey}"
        ),
        "{md}"
    );
    // The one without a place is listed at the end.
    let listed = md.split("## Annotations").nth(1).expect("the list");
    assert!(listed.contains("On a page that is not there."), "{md}");
    assert!(!listed.contains("About the whole page."), "{md}");
    // Without the content, every annotation is listed.
    let mut o = opts();
    o.sections = Some(vec![OutputSection::Annotations]);
    let md = render(&d, Completeness::Complete, &o);
    assert!(md.contains("About the whole page."), "{md}");
    assert!(!md.contains("[!NOTE]"), "{md}");
}

#[test]
fn sheet_annotations_unchanged() {
    // Blocks inside a sheet take no inline notes, and a sheet is not a page: a comment on a
    // cell and one on the sheet stay in the list.
    let mut d = workbook();
    d.facets.annotations = vec![
        note("comment", "Inputs!A1", None, "On a cell."),
        note("comment", "Inputs", None, "On the sheet."),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("[!NOTE]"), "{md}");
    let listed = md.split("## Annotations").nth(1).expect("the list");
    assert!(
        listed.contains("On a cell.") && listed.contains("On the sheet."),
        "{md}"
    );
}

#[test]
fn sheet_blocks_take_no_inline_notes() {
    // A caption paragraph and a one-cell table anchored at a commented cell stand inside a
    // sheet: the comments stay in the list. The same paragraph in a chapter takes
    // its note, so the skip is the sheet's own.
    let caption = Block::Paragraph {
        inlines: vec![txt("Sales by region")],
        role: Some("caption".into()),
        anchor: Some(Anchor("Inputs!B3".into())),
    };
    let one_cell = Block::Table {
        caption: None,
        header_rows: 0,
        role: None,
        rows: vec![vec![Cell::new(vec![txt("42")])]],
        alignments: Vec::new(),
        anchor: Some(Anchor("Inputs!C9".into())),
        layout: None,
    };
    let mut d = workbook();
    d.body = vec![Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Inputs".into()),
        anchor: Some(Anchor("Inputs".into())),
        blocks: vec![caption.clone(), one_cell],
    }];
    d.facets.annotations = vec![
        note("comment", "Inputs!B3", None, "On the caption cell."),
        note("comment", "Inputs!C9", None, "On the one cell."),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("[!NOTE]"), "{md}");
    let listed = md.split("## Annotations").nth(1).expect("the list");
    assert!(
        listed.contains("On the caption cell.") && listed.contains("On the one cell."),
        "{md}"
    );
    d.body = vec![Block::Section {
        kind: SectionKind::Chapter,
        title: Some("Inputs".into()),
        anchor: None,
        blocks: vec![caption.clone()],
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("Sales by region\n\n> [!NOTE] Comment by Ann"),
        "{md}"
    );
    // A chapter after a sheet in the same document takes its notes again: leaving the
    // sheet ends the skip.
    let sheet = Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Inputs".into()),
        anchor: Some(Anchor("Inputs".into())),
        blocks: vec![caption.clone()],
    };
    let chapter = Block::Section {
        kind: SectionKind::Chapter,
        title: Some("Notes".into()),
        anchor: None,
        blocks: vec![Block::Paragraph {
            inlines: vec![txt("Read me")],
            role: None,
            anchor: Some(Anchor("Inputs!C9".into())),
        }],
    };
    d.body = vec![sheet, chapter];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("Read me\n\n> [!NOTE] Comment by Ann"), "{md}");
    assert_eq!(md.matches("[!NOTE]").count(), 1, "{md}");
}

#[test]
fn script_with_fence_stays_fenced() {
    let mut d = doc();
    let text = "let a = 1;\n```\n# not a heading\n````\n> nor a quote";
    d.facets.embedded = vec![
        Embedded {
            kind: "script".into(),
            name: "document".into(),
            detail: Some("javascript, callback".into()),
            target: None,
            text: Some(text.into()),
        },
        Embedded {
            kind: "launch-action".into(),
            name: "calc.exe".into(),
            detail: None,
            target: Some("calc.exe".into()),
            text: None,
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    let scripts = md.split("\n### Scripts\n\n").nth(1).expect("scripts");
    assert!(
        scripts.starts_with(
            "document (javascript, callback), listed, not run.\n`````javascript\nlet a = 1;\n"
        ),
        "{scripts}"
    );
    let headings = Parser::new_ext(after_frontmatter(&md), Options::ENABLE_TABLES)
        .filter(|e| matches!(e, Event::Start(Tag::Heading { .. })))
        .count();
    // The title, Embedded and Scripts: the script adds no heading.
    assert_eq!(headings, 3, "{md}");
    let blocks: Vec<String> = Parser::new(&md)
        .scan(false, |inside, e| {
            Some(match e {
                Event::Start(Tag::CodeBlock(_)) => {
                    *inside = true;
                    None
                }
                Event::End(TagEnd::CodeBlock) => {
                    *inside = false;
                    None
                }
                Event::Text(t) if *inside => Some(t.to_string()),
                _ => None,
            })
        })
        .flatten()
        .collect();
    assert_eq!(blocks.concat(), format!("{text}\n"));
}

#[test]
fn signatures_table_in_changes() {
    let mut d = doc();
    d.facets.timeline = vec![TimelineEvent {
        time: Some("2026-01-02T10:00:00Z".into()),
        actor: None,
        kind: "revision".into(),
        anchor: None,
        text: Some("first save".into()),
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("## Changes\n\n| When | Who | What | Where | Text |"),
        "{md}"
    );
    assert!(!md.contains("### Revisions"), "{md}");
    d.facets.signatures = vec![
        Signature {
            anchor: Some(Anchor("field:Sig|1".into())),
            kind: "field".into(),
            signer: Some("Ann".into()),
            date: Some("2026-01-02T10:00:00Z".into()),
            reason: Some("I agree".into()),
            location: None,
            sub_filter: Some("adbe.pkcs7.detached".into()),
            covers_whole_file: false,
            later_revisions: 1,
        },
        Signature {
            anchor: None,
            kind: "usage-rights".into(),
            signer: None,
            date: None,
            reason: None,
            location: None,
            sub_filter: None,
            covers_whole_file: true,
            later_revisions: 0,
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "## Changes\n\n### Signatures\n\n\
             | Signature | Kind | Signer | Date | Reason | Whole file | Saves after | Verified |\n\
             | --- | --- | --- | --- | --- | --- | --- | --- |\n\
             | Sig\\|1 | field | Ann | 2026-01-02T10:00:00Z | I agree | no | 1 | no |\n\
             | no field | usage-rights |  |  |  | yes | 0 | no |\n\n\
             ### Revisions\n\n| When | Who | What | Where | Text |"
        ),
        "{md}"
    );
    // Signatures without a timeline still get the section.
    d.facets.timeline.clear();
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("## Changes\n\n### Signatures\n"), "{md}");
    assert!(!md.contains("### Revisions"), "{md}");
}

#[test]
fn field_names_render_valid_table_and_mermaid() {
    let mut d = form_document();
    let hostile = "a|b]c\"d`e\nf";
    let mut field = form_field(hostile, Role::Result, Some(3), &["read-only"]);
    calculate(&mut field, "x", None);
    field.value = Some(Value::Text {
        value: "v|w\nx".into(),
    });
    d.facets.fields.push(field);
    d.facets
        .formulas
        .push(js_formula(hostile, "x", &[hostile, "Source"], None));
    let graph = &mut d.facets.graphs[0];
    graph.nodes.push(Node {
        id: "fhostile".into(),
        label: format!("{hostile} (result, calc 3)"),
        kind: None,
        anchor: Some(Anchor(format!("field:{hostile}"))),
    });
    graph.edges.push(edge("fhostile", "fSource", "reads"));
    let md = render(&d, Completeness::Complete, &opts());
    let form = md.split("### Form\n\n").nth(1).unwrap();
    let table = form.split("\n\n").next().unwrap();
    let cells = cells_of_rows(table);
    assert_eq!(cells.len(), 6, "{table}");
    assert!(cells.iter().all(|&n| n == 8), "{cells:?}\n{table}");
    assert_valid_mermaid(&mermaid_lines(&md));
    // The calculation line names the field on one line.
    assert!(
        md.contains("a\\|b\\]c\"d\\`e f, calc 3:\n```javascript\nx\n```"),
        "{md}"
    );
}

#[test]
fn a_note_too_deep_for_its_passage_stays_in_the_list() {
    let mut inner = anchored("Deep words.", "deep");
    for _ in 0..62 {
        inner = Block::Quote {
            blocks: vec![inner],
            cite: None,
            kind: None,
            anchor: None,
        };
    }
    let mut d = doc();
    d.body = vec![inner];
    d.facets.annotations = vec![note("note", "deep", None, "Deep body.")];
    let md = render(&d, Completeness::Complete, &opts());
    let listed = md.split("## Annotations").nth(1).expect("the list");
    assert!(listed.contains("Deep body."), "{md}");
}

#[test]
fn merged_cells_are_said_once_and_an_arrow_of_the_file_stays() {
    // A block of two by two cells: its text once, the cells it covers empty, and the note
    // under the table names it. A cell whose own text is an arrow or a ditto mark keeps it
    // as it is: Rezzer writes no such mark itself.
    let mut block = Cell::new(vec![txt("both")]);
    block.col_span = 2;
    block.row_span = 2;
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![
                Cell::new(vec![txt("A")]),
                Cell::new(vec![txt("B")]),
                Cell::new(vec![txt("C")]),
            ],
            vec![block, Cell::new(vec![txt("\u{3003}")])],
            vec![Cell::new(vec![txt("\u{2190}")])],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains(
            "| A | B | C |\n| --- | --- | --- |\n\
             | both |  | \u{3003} |\n\
             |  |  | \u{2190} |\n\n\
             Merged cells: `both` (row 2 column 1) over 2 rows and 2 columns. Each has its \
             text in its first cell, the cells it covers are empty.\n"
        ),
        "{md}"
    );
    // Without a merged cell, no note, and a lone mark is written as it is.
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![Cell::new(vec![txt("A")])],
            vec![Cell::new(vec![txt("\u{3003}")])],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(md.contains("\n| \u{3003} |\n"), "{md}");
    assert!(!md.contains("Merged cells"), "{md}");
}

#[test]
fn header_rows_join_into_one_header_line() {
    // Two header rows: a title over two rows stands once, a title over two columns heads
    // each of them; no merge note, as no mark is left.
    let mut date = Cell::new(vec![txt("ISSUING DATE")]);
    date.row_span = 2;
    let mut vat = Cell::new(vec![txt("VAT")]);
    vat.col_span = 2;
    let md = body_of(vec![Block::Table {
        caption: None,
        header_rows: 2,
        role: None,
        rows: vec![
            vec![date, vat],
            vec![Cell::new(vec![txt("RATE")]), Cell::new(vec![txt("AMOUNT")])],
            vec![
                Cell::new(vec![txt("2030-01-02")]),
                Cell::new(vec![txt("0.00")]),
                Cell::new(vec![txt("1.00")]),
            ],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    assert!(
        md.contains(
            "| ISSUING DATE | VAT RATE | VAT AMOUNT |\n| --- | --- | --- |\n\
             | 2030-01-02 | 0.00 | 1.00 |\n"
        ),
        "{md}"
    );
    assert!(!md.contains("Merged cells"), "{md}");
}

// ---------------------------------------------------------------------------------------
// Barcodes and QR codes

/// A document with one picture holding codes of `texts`, drawn at `places` places.
fn coded(texts: &[&str], places: usize) -> String {
    let mut d = doc();
    d.assets = vec![Asset {
        id: "page-1-pic-1".into(),
        path: Some("assets/page-1-pic-1.png".into()),
        sha256: "ff".into(),
        mime: "image/png".into(),
        caption: None,
        alt: Some("QR Code".into()),
        needs_vision: false,
        codes: texts
            .iter()
            .map(|t| rezzer_model::Barcode {
                symbology: "QR Code".into(),
                text: Some((*t).to_string()),
                base64: None,
                bytes: t.len() as u64,
                bounds: None,
                place: None,
            })
            .collect(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }];
    d.body = (0..places)
        .map(|k| Block::Media {
            asset: "page-1-pic-1".into(),
            alt: Some(format!("QR Code, box {k}, 0 to 10, 10")),
            anchor: None,
        })
        .collect();
    render(&d, Completeness::Complete, &opts())
}

#[test]
fn code_place_in_words() {
    // A code read from a page that needs vision says where it lies in words; the box stays
    // in the JSON only.
    let mut d = doc();
    d.assets = vec![Asset {
        id: "page-1".into(),
        path: Some("assets/page-1.png".into()),
        sha256: "ff".into(),
        mime: "image/png".into(),
        caption: None,
        alt: Some("1 picture".into()),
        needs_vision: true,
        codes: vec![rezzer_model::Barcode {
            symbology: "Code 128".into(),
            text: Some("0000000001".into()),
            base64: None,
            bytes: 10,
            bounds: Some([40.0, 760.0, 200.0, 780.0]),
            place: Some("top left of the page".into()),
        }],
        code_unread: false,
        shows: None,
        vision_note: None,
    }];
    d.body = vec![Block::Media {
        asset: "page-1".into(),
        alt: Some("1 picture".into()),
        anchor: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("Code 128, top left of the page: 0000000001"),
        "{md}"
    );
    assert!(!md.contains("box 40"), "{md}");
    // Without a place the head is the kind alone, never the numbers.
    d.assets[0].codes[0].place = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("Code 128: 0000000001"), "{md}");
    assert!(!md.contains("box 40"), "{md}");
}

#[test]
fn only_web_and_mail_addresses_become_links() {
    // One rule for addresses from a file, in links and in code payloads alike.
    let md = coded(
        &[
            "file:///etc/passwd",
            "data:text/html,x",
            "ftp://example.org/a",
            "https://example.org/b",
            "mailto:desk@example.org",
            "mailto:",
        ],
        1,
    );
    assert!(md.contains("QR Code: file:///etc/passwd"), "{md}");
    assert!(!md.contains("](file:"), "{md}");
    assert!(!md.contains("](data:"), "{md}");
    assert!(!md.contains("](ftp:"), "{md}");
    assert!(md.contains("](https://example.org/b)"), "{md}");
    assert!(
        md.contains("[mailto:desk@example.org](mailto:desk@example.org)"),
        "{md}"
    );
    assert!(md.contains("QR Code: mailto:\n"), "{md}");
}

#[test]
fn file_ftp_and_data_targets_stay_text() {
    let link = |target: &str| Inline::Link {
        target: target.into(),
        title: None,
        internal: false,
        wiki: false,
        inlines: vec![txt("go")],
    };
    let md = body_of(vec![Block::Paragraph {
        inlines: vec![
            link("file:///etc/passwd"),
            txt(" "),
            link("FTP://example.org/a"),
            txt(" "),
            link("data:text/html,x"),
            txt(" "),
            Inline::Image {
                target: "file:///tmp/a.png".into(),
                alt: "pic".into(),
                title: None,
            },
            txt(" "),
            link("http://example.org/"),
        ],
        role: None,
        anchor: None,
    }]);
    assert!(
        md.contains(
            "go `file:///etc/passwd` go `FTP://example.org/a` go `data:text/html,x` \
pic `file:///tmp/a.png` [go](http://example.org/)\n"
        ),
        "{md}"
    );
}

#[test]
fn control_and_format_characters_in_codes_show() {
    let md = coded(
        &[
            "(01)0950\u{1d}(10)ABC",
            "https://example.org/\u{202e}gpj.exe",
            "pay\u{200b}pal.com",
        ],
        1,
    );
    // GS as its symbol, format characters by their code point, and no link with one.
    assert!(md.contains("(01)0950\u{241d}(10)ABC"), "{md}");
    assert!(md.contains("&lt;U+202E>gpj.exe"), "{md}");
    assert!(!md.contains("\u{202e}"), "{md}");
    assert!(!md.contains("](https://example.org/"), "{md}");
    assert!(md.contains("pay&lt;U+200B>pal.com"), "{md}");
}

#[test]
fn codes_are_written_once_at_the_first_place() {
    let md = coded(&["https://example.org/once"], 5);
    assert_eq!(
        md.matches("QR Code: [https://example.org/once]").count(),
        1,
        "{md}"
    );
    let first = md.find("box 0, 0").expect("first place");
    let code = md.find("QR Code: [").expect("code");
    assert!(
        code > first && code < md.find("box 1, 0").expect("second place"),
        "{md}"
    );
}

// ---------------------------------------------------------------------------------------
// Sheet layout tables

use rezzer_model::{Certainty, Evidence, LayoutKind, RowKind, RowNote, TableLayout};

/// A cell of sheet `S` at an A1 address.
fn at(text: &str, a1: &str) -> Cell {
    let mut c = Cell::new(if text.is_empty() {
        Vec::new()
    } else {
        vec![txt(text)]
    });
    c.anchor = Some(Anchor(format!("S!{a1}")));
    c
}

fn spans(mut c: Cell, rows: u32, cols: u32) -> Cell {
    c.row_span = rows;
    c.col_span = cols;
    c
}

fn rule(id: &str, detail: &str) -> Evidence {
    Evidence::Rule {
        id: id.into(),
        detail: detail.into(),
    }
}

fn lay(kind: LayoutKind, range: &str, data: Option<&str>) -> TableLayout {
    TableLayout {
        kind,
        key: format!("S!{}", range.split(':').next().unwrap_or(range)),
        range: range.into(),
        data: data.map(Into::into),
        header_rows: Vec::new(),
        header_paths: Vec::new(),
        label_cols: 0,
        total_columns: Vec::new(),
        certainty: Certainty::Rule,
        found_by: vec![rule("G", "empty-row gaps")],
        unsure: Vec::new(),
        rows: Vec::new(),
        hidden_header: false,
    }
}

/// A layout table; its `caption` is set so a test sees that it is not printed.
fn ltable(rows: Vec<Vec<Cell>>, header_rows: usize, layout: TableLayout) -> Block {
    Block::Table {
        caption: Some("Joined caption text".into()),
        header_rows,
        role: None,
        rows,
        alignments: Vec::new(),
        anchor: Some(Anchor(format!("S!{}", layout.range))),
        layout: Some(Box::new(layout)),
    }
}

fn row_note(row: u32, kind: RowKind, parent: Option<u32>, why: &str) -> RowNote {
    RowNote {
        row,
        kind,
        level: parent.map(|_| 2),
        parent,
        why: why.into(),
    }
}

fn heading(level: u8, text: &str, anchor: Option<&str>) -> Block {
    Block::Heading {
        level,
        inlines: vec![txt(text)],
        anchor: anchor.map(|a| Anchor(a.into())),
    }
}

fn role_para(role: &str, text: &str, anchor: &str) -> Block {
    Block::Paragraph {
        inlines: vec![txt(text)],
        role: Some(role.into()),
        anchor: Some(Anchor(anchor.into())),
    }
}

fn sheet_doc(blocks: Vec<Block>) -> String {
    let mut d = doc();
    d.source.format = FormatId::Xlsx;
    d.source.name = "book.xlsx".into();
    d.body = vec![Block::Section {
        kind: SectionKind::Sheet,
        title: Some("S".into()),
        anchor: Some(Anchor("S".into())),
        blocks,
    }];
    render(&d, Completeness::Complete, &opts())
}

/// The rendered content of sheet `S`, without its `## S` line.
fn sheet_md(blocks: Vec<Block>) -> String {
    let md = sheet_doc(blocks);
    let start = md.find("## S\n\n").expect("the sheet") + 6;
    let rest = &md[start..];
    rest[..rest.find("\n## ").unwrap_or(rest.len())]
        .trim_end()
        .to_string()
}

#[test]
fn markdown_and_pdf_tables_unchanged() {
    // A table without sheet anchors (Markdown, PDF): bold caption, several header rows
    // joined with a space, and the merged cell named by its row and column in the table, as
    // it has no sheet address.
    let md = body_of(vec![Block::Table {
        caption: Some("Costs".into()),
        header_rows: 2,
        role: None,
        rows: vec![
            vec![
                Cell::new(vec![txt("Name")]),
                spans(Cell::new(vec![txt("Sales")]), 1, 2),
            ],
            vec![
                Cell::new(Vec::new()),
                Cell::new(vec![txt("2024")]),
                Cell::new(vec![txt("2025")]),
            ],
            vec![
                Cell::new(vec![txt("x")]),
                spans(Cell::new(vec![txt("1")]), 2, 1),
                Cell::new(vec![txt("2")]),
            ],
            vec![Cell::new(vec![txt("y")]), Cell::new(vec![txt("3")])],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }]);
    let expected = "**Costs**\n\n\
| Name | Sales 2024 | Sales 2025 |\n\
| --- | --- | --- |\n\
| x | 1 | 2 |\n\
| y |  | 3 |\n\
\n\
Merged cells: `1` (row 2 column 2) over 2 rows. Each has its text in its first cell, the cells \
it covers are empty.\n";
    assert!(md.contains(expected), "{md}");
}

#[test]
fn layout_merge_note_uses_sheet_addresses_beside_a_parent_column() {
    // A layout table at B2 with a merge B3:C3 and a Parent column: the range comes from the
    // anchor, not from the place in the table, so the extra column does not shift it.
    let mut l = lay(LayoutKind::Table, "B2:D4", Some("B3:D4"));
    l.header_rows = vec![2];
    l.header_paths = vec!["Region".into(), "Q1".into(), "Q2".into()];
    l.label_cols = 1;
    l.rows = vec![row_note(4, RowKind::Data, Some(3), "indent 1")];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Region", "B2"), at("Q1", "C2"), at("Q2", "D2")],
            vec![spans(at("North", "B3"), 1, 2), at("5", "D3")],
            vec![at("Oslo", "B4"), at("1", "C4"), at("2", "D4")],
        ],
        1,
        l,
    )]);
    assert!(
        md.contains(
            "| Parent | Region | Q1 | Q2 |\n| --- | --- | --- | --- |\n\
             |  | North |  | 5 |\n| North | Oslo | 1 | 2 |\n\n\
             Merged cells: B3:C3. Each has"
        ),
        "{md}"
    );
}

#[test]
fn multi_row_header_renders_paths() {
    let mut l = lay(LayoutKind::Table, "A1:C3", Some("A3:C3"));
    l.header_rows = vec![1, 2];
    l.header_paths = vec![
        "Region".into(),
        "Sales / 2024".into(),
        "Sales / 2025".into(),
    ];
    let md = sheet_md(vec![ltable(
        vec![
            vec![
                spans(at("Region", "A1"), 2, 1),
                spans(at("Sales", "B1"), 1, 2),
            ],
            vec![at("2024", "B2"), at("2025", "C2")],
            vec![at("North", "A3"), at("1", "B3"), at("2", "C3")],
        ],
        2,
        l,
    )]);
    assert!(
        md.ends_with(
            "| Region | Sales / 2024 | Sales / 2025 |\n| --- | --- | --- |\n| North | 1 | 2 |"
        ),
        "{md}"
    );
    // The band rows are the header, not body rows; there is no Parent column.
    assert!(!md.contains("| 2024 |"), "{md}");
    assert!(!md.contains("Parent"), "{md}");
    // Its merges lie only in the header band, which the paths already spread: no note.
    assert!(!md.contains("Merged cells"), "{md}");
}

#[test]
fn header_path_with_pipe_stays_one_cell() {
    let mut l = lay(LayoutKind::Table, "A1:C2", Some("A2:C2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["a | b".into(), "c\nd".into(), "[[e]] / - f".into()];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("a | b", "A1"), at("c", "B1"), at("e", "C1")],
            vec![at("1", "A2"), at("2", "B2"), at("3", "C2")],
        ],
        1,
        l,
    )]);
    assert_eq!(cells_of_rows(&md), [3, 3], "{md}");
    assert!(
        md.contains("| a \\| b | c d | \\[\\[e\\]\\] / - f |"),
        "{md}"
    );
}

#[test]
fn group_row_text_written_once() {
    let mut l = lay(LayoutKind::Table, "A1:C3", Some("A2:C3"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Source".into(), "Q1".into(), "Q2".into()];
    l.rows = vec![row_note(
        2,
        RowKind::Group,
        None,
        "one merged area across the table",
    )];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Source", "A1"), at("Q1", "B1"), at("Q2", "C1")],
            vec![spans(at("Year 2024", "A2"), 1, 3)],
            vec![at("Coal", "A3"), at("1", "B3"), at("2", "C3")],
        ],
        1,
        l,
    )]);
    assert_eq!(md.matches("Year 2024").count(), 1, "{md}");
    assert!(md.contains("| Year 2024 |  |  |"), "{md}");
    assert!(
        md.contains("Group row: 2 (one merged area across the table)."),
        "{md}"
    );
}

#[test]
fn parent_column_when_hierarchy() {
    let mut l = lay(LayoutKind::Table, "A1:B4", Some("A2:B4"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Area".into(), "Pop".into()];
    l.label_cols = 1;
    l.rows = vec![
        row_note(3, RowKind::Data, Some(2), "indent 1"),
        row_note(4, RowKind::Data, Some(2), "indent 1"),
    ];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Area", "A1"), at("Pop", "B1")],
            vec![at("West", "A2"), at("10", "B2")],
            vec![at("Oregon", "A3"), at("4", "B3")],
            vec![at("Utah", "A4"), at("3", "B4")],
        ],
        1,
        l,
    )]);
    assert!(
        md.contains(
            "| Parent | Area | Pop |\n| --- | --- | --- |\n|  | West | 10 |\n\
             | West | Oregon | 4 |\n| West | Utah | 3 |"
        ),
        "{md}"
    );
}

#[test]
fn unsure_region_is_grid_with_letters() {
    let mut l = lay(LayoutKind::Grid, "B5:C6", None);
    l.certainty = Certainty::Unsure;
    l.unsure = vec!["H1 and H2 disagree".into()];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("a", "B5"), at("b", "C5")],
            vec![at("c", "B6"), at("d", "C6")],
        ],
        0,
        l,
    )]);
    assert_eq!(
        md,
        "Grid B5:C6, header unsure: H1 and H2 disagree, found by rules: empty-row gaps.\n\n\
         |  | B | C |\n| --- | --- | --- |\n| 5 | a | b |\n| 6 | c | d |"
    );
}

#[test]
fn headerless_table_has_letter_header_and_no_row_numbers() {
    let rows = || {
        vec![
            vec![at("1", "B2"), at("2", "C2")],
            vec![at("3", "B3"), at("4", "C3")],
        ]
    };
    let mut l = lay(LayoutKind::Table, "B2:C3", Some("B2:C3"));
    l.header_paths = vec!["B".into(), "C".into()];
    l.found_by.push(rule("H0", "no header found"));
    let md = sheet_md(vec![ltable(rows(), 0, l.clone())]);
    assert_eq!(
        md,
        "Table B2:C3, found by rules: empty-row gaps, no header found.\n\n\
         | B | C |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |"
    );
    // Without the rule's words the line still says so.
    l.found_by.pop();
    let md = sheet_md(vec![ltable(rows(), 0, l)]);
    assert!(
        md.starts_with("Table B2:C3, no header found, found by rules: empty-row gaps.\n"),
        "{md}"
    );
}

#[test]
fn unnamed_header_column_is_a_letter_in_sheets_and_a_number_in_csv() {
    let mut l = lay(LayoutKind::Table, "A1:D2", Some("A2:D2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["id".into(), "qty".into(), "price".into(), String::new()];
    let block = ltable(
        vec![
            vec![
                at("id", "A1"),
                at("qty", "B1"),
                at("price", "C1"),
                at("", "D1"),
            ],
            vec![at("1", "A2"), at("2", "B2"), at("3", "C2"), at("9", "D2")],
        ],
        1,
        l,
    );
    let render_as = |format: FormatId, style: TableStyle| {
        let mut d = doc();
        d.source.format = format;
        d.body = vec![Block::Section {
            kind: SectionKind::Sheet,
            title: Some("S".into()),
            anchor: Some(Anchor("S".into())),
            blocks: vec![block.clone()],
        }];
        render(
            &d,
            Completeness::Complete,
            &RenderOptions {
                table_style: style,
                ..opts()
            },
        )
    };
    // The layout line names the column without a header as the header does; ranges stay
    // in letters.
    let md = render_as(FormatId::Xlsx, TableStyle::Table);
    assert!(md.contains("| id | qty | price | Column D |"), "{md}");
    assert!(
        md.contains("Table A1:D2 (data A2:D2), header row 1, 1 column without a header: D,"),
        "{md}"
    );
    let md = render_as(FormatId::Csv, TableStyle::Table);
    assert!(md.contains("| id | qty | price | Column 4 |"), "{md}");
    assert!(
        md.contains("Table A1:D2 (data A2:D2), header row 1, 1 column without a header: 4,"),
        "{md}"
    );
    assert!(
        !md.contains("Column D") && !md.contains("header: D"),
        "{md}"
    );
    let md = render_as(FormatId::Tsv, TableStyle::Records);
    assert!(md.contains("  - Column 4: 9"), "{md}");
    assert!(md.contains("1 column without a header: 4,"), "{md}");
    let md = render_as(FormatId::Xlsx, TableStyle::Records);
    assert!(md.contains("  - Column D: 9"), "{md}");
    assert!(md.contains("1 column without a header: D,"), "{md}");
}

#[test]
fn layout_line_names_range_header_and_evidence() {
    let mut l = lay(LayoutKind::Table, "A1:F68", Some("A5:F62"));
    l.header_rows = vec![3, 4];
    l.header_paths = vec!["Area".into(), String::new(), "Pop".into()];
    l.label_cols = 1;
    l.found_by = vec![
        Evidence::DefinedName {
            name: "_NST01".into(),
        },
        Evidence::ListObject {
            name: "Sales".into(),
        },
        rule("G", "empty-row gaps"),
        rule("H1", "type change at row 5"),
    ];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Area", "A3"), at("", "B3"), at("Pop", "C3")],
            vec![at("", "A4"), at("", "B4"), at("", "C4")],
            vec![at("West", "A5"), at("x", "B5"), at("1", "C5")],
        ],
        2,
        l,
    )]);
    assert!(
        md.starts_with(
            "Table A1:F68 (data A5:F62), header rows 3 to 4, row labels in A, \
             1 column without a header: B, found by: defined name \\_NST01, Excel table Sales; \
             rules: empty-row gaps, type change at row 5.\n\n\
             | Area | Column B | Pop |\n"
        ),
        "{md}"
    );
    // Every fact word, no rules, one header row, a hidden header and several label columns.
    let mut l = lay(LayoutKind::Table, "A2:E3", Some("A2:E3"));
    l.header_rows = vec![2];
    l.hidden_header = true;
    l.label_cols = 3;
    l.header_paths = vec![
        "a".into(),
        "b".into(),
        "c".into(),
        " ".into(),
        String::new(),
    ];
    l.found_by = vec![
        Evidence::DatabaseRange { name: "D".into() },
        Evidence::Pivot { name: "P".into() },
        Evidence::Autofilter,
        Evidence::PrintTitles,
        Evidence::FrozenPanes,
    ];
    let md = sheet_md(vec![ltable(
        vec![vec![
            at("1", "A3"),
            at("2", "B3"),
            at("3", "C3"),
            at("4", "D3"),
            at("5", "E3"),
        ]],
        0,
        l,
    )]);
    assert!(
        md.starts_with(
            "Table A2:E3, header row 2, header row hidden in the file, row labels in A to C, \
             2 columns without a header: D, E, found by: database range D, pivot table P, \
             filter range, print titles, frozen panes.\n"
        ),
        "{md}"
    );
}

#[test]
fn row_kinds_note_under_table() {
    let mut l = lay(LayoutKind::Table, "A1:B6", Some("A2:B6"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Item".into(), "Sum".into()];
    l.rows = vec![
        row_note(2, RowKind::Group, None, "one text in the first column"),
        row_note(3, RowKind::Subtotal, None, "SUBTOTAL formula in B3"),
        row_note(4, RowKind::Group, None, "one text in the first column"),
        row_note(5, RowKind::Subtotal, None, "SUBTOTAL formula in B5"),
        row_note(6, RowKind::Total, None, "Excel table totals row"),
    ];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Item", "A1"), at("Sum", "B1")],
            vec![at("North", "A2"), at("", "B2")],
            vec![at("x", "A3"), at("1", "B3")],
            vec![at("South", "A4"), at("", "B4")],
            vec![at("y", "A5"), at("2", "B5")],
            vec![at("All", "A6"), at("3", "B6")],
        ],
        1,
        l,
    )]);
    assert!(
        md.ends_with(
            "| All | 3 |\n\nSubtotal rows: 3 (SUBTOTAL formula in B3), 5 (SUBTOTAL formula in B5). \
             Total row: 6 (Excel table totals row). \
             Group rows: 2, 4 (one text in the first column)."
        ),
        "{md}"
    );
}

#[test]
fn caption_and_note_blocks_keep_anchors() {
    let mut l = lay(LayoutKind::Table, "A1:B9", Some("A5:B8"));
    l.header_rows = vec![4];
    l.header_paths = vec!["a".into(), "b".into()];
    let md = sheet_md(vec![
        heading(3, "Sales", Some("S!A1")),
        role_para("caption", "In thousands", "S!A2"),
        role_para("caption", "Sum of Size", "S!A3"),
        role_para("caption", "Column Labels", "S!B3"),
        ltable(
            vec![
                vec![at("a", "A4"), at("b", "B4")],
                vec![at("1", "A5"), at("2", "B5")],
            ],
            1,
            l,
        ),
        role_para("note", "Source: survey", "S!A9"),
        role_para("caption", "Other sheet", "'A!B'!C2"),
    ]);
    assert!(md.starts_with("### Sales\n\nIn thousands (A2)\n\n"), "{md}");
    assert!(
        md.contains("\n\nSum of Size (A3) | Column Labels (B3)\n\nTable A1:B9"),
        "{md}"
    );
    assert!(md.contains("\n\nSource: survey (A9)\n\n"), "{md}");
    // A sheet name with a `!`: the address is what follows the last one.
    assert!(md.ends_with("\n\nOther sheet (C2)"), "{md}");
    // Outside a sheet nothing is added.
    let md = body_of(vec![role_para("caption", "Plain", "S!A2")]);
    assert!(md.contains("\nPlain\n"), "{md}");
    assert!(!md.contains("(A2)"), "{md}");
}

#[test]
fn title_region_renders_heading() {
    let md = sheet_md(vec![
        heading(3, "Overview", Some("S!A1")),
        Block::Table {
            caption: None,
            header_rows: 0,
            role: None,
            rows: Vec::new(),
            alignments: Vec::new(),
            anchor: Some(Anchor("S!A1".into())),
            layout: Some(Box::new(lay(LayoutKind::Title, "A1", None))),
        },
    ]);
    assert_eq!(md, "### Overview");
    // Its caption, should a reader set one, is not printed either.
    let md = sheet_doc(vec![ltable(
        Vec::new(),
        0,
        lay(LayoutKind::Title, "A1", None),
    )]);
    assert!(md.ends_with("## S\n"), "{md}");
    assert!(!md.contains("Joined caption text"), "{md}");
}

#[test]
fn single_table_sheet_has_no_region_heading() {
    let mut l = lay(LayoutKind::Table, "A1:B2", Some("A2:B2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["a".into(), "b".into()];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("a", "A1"), at("b", "B1")],
            vec![at("1", "A2"), at("2", "B2")],
        ],
        1,
        l,
    )]);
    assert!(!md.contains('#'), "{md}");
    assert!(!md.contains("Joined caption text"), "{md}");
    assert!(
        md.starts_with(
            "Table A1:B2 (data A2:B2), header row 1, found by rules: empty-row gaps.\n\n| a | b |"
        ),
        "{md}"
    );
}

#[test]
fn key_value_and_text_render_as_lists() {
    let kv = ltable(
        vec![
            vec![
                at("Excavated diameter", "A5"),
                at("10", "B5"),
                at("m", "C5"),
            ],
            vec![at("Prepared by", "A6"), at("Alok", "B6"), at("", "C6")],
            vec![at("Note", "A7"), at("", "B7"), at("", "C7")],
        ],
        0,
        lay(LayoutKind::KeyValue, "A4:C7", Some("A5:C7")),
    );
    let mut two_lines = at("Two", "A20");
    two_lines.inlines.extend([Inline::LineBreak, txt("lines")]);
    let text = ltable(
        vec![
            vec![at("Line one", "A19")],
            vec![two_lines],
            vec![at("", "A21")],
        ],
        0,
        lay(LayoutKind::Text, "A18:C21", Some("A19:A21")),
    );
    let md = sheet_md(vec![kv, text]);
    assert_eq!(
        md,
        "Label and value pairs A5:C7:\n\n\
         - Excavated diameter: 10 m (B5)\n\
         - Prepared by: Alok (B6)\n\
         - Note (A7)\n\n\
         Text A19:A21:\n\n\
         - Line one (A19)\n\
         - Two\\\n  lines (A20)"
    );
}

#[test]
fn leading_dash_in_key_value_is_escaped() {
    let kv = ltable(
        vec![
            vec![at("- Prepared by", "A5"), at("- 5", "B5")],
            vec![at("# Tools", "A6"), at("1. CAD", "B6")],
        ],
        0,
        lay(LayoutKind::KeyValue, "A5:B6", None),
    );
    let text = ltable(
        vec![vec![at("- IS 4880", "A19")], vec![at("> quote", "A20")]],
        0,
        lay(LayoutKind::Text, "A19:A20", None),
    );
    let md = sheet_md(vec![kv, text]);
    assert!(md.contains("- \\- Prepared by: - 5 (B5)\n"), "{md}");
    assert!(md.contains("- \\# Tools: 1. CAD (B6)"), "{md}");
    assert!(
        md.contains("- \\- IS 4880 (A19)\n- \\> quote (A20)"),
        "{md}"
    );
    // Two flat lists of two items each: nothing nests, nothing turns into a heading.
    let mut lists = 0;
    let mut items = 0;
    for e in Parser::new_ext(&md, Options::empty()) {
        match e {
            Event::Start(Tag::List(_)) => lists += 1,
            Event::Start(Tag::Item) => items += 1,
            Event::Start(Tag::Heading { .. } | Tag::BlockQuote(_)) => panic!("{md}"),
            _ => {}
        }
    }
    assert_eq!((lists, items), (2, 4), "{md}");
}

#[test]
fn row_under_merge_from_above_renders() {
    // Row 4 holds no cell of its own: A2 and B3 cover it from above.
    let rows = || {
        vec![
            vec![at("a", "A1"), at("b", "B1")],
            vec![spans(at("x", "A2"), 3, 1), at("1", "B2")],
            vec![spans(at("2", "B3"), 2, 1)],
            Vec::new(),
        ]
    };
    let mut l = lay(LayoutKind::Table, "A1:B4", Some("A2:B4"));
    l.header_rows = vec![1];
    l.header_paths = vec!["a".into(), "b".into()];
    let md = sheet_md(vec![ltable(rows(), 1, l)]);
    assert!(md.contains("| x | 1 |\n|  | 2 |\n|  |  |\n\n"), "{md}");
    assert!(md.contains("Merged cells: A2:A4, B3:B4. Each has"), "{md}");
    let mut g = lay(LayoutKind::Grid, "A1:B4", None);
    g.certainty = Certainty::Unsure;
    let md = sheet_md(vec![ltable(rows(), 0, g)]);
    assert!(md.contains("| 3 |  | 2 |\n| 4 |  |  |"), "{md}");
}

#[test]
fn long_caption_heading_is_cut_and_kept_in_full() {
    let long = format!("{} end", "word ".repeat(30));
    let md = sheet_md(vec![heading(3, &long, Some("S!A1"))]);
    let cut: String = long.chars().take(120).collect();
    assert_eq!(md, format!("### {}...\n\n{long} (A1)", cut.trim_end()));
    // A short heading stays as it is, with no line under it.
    let md = sheet_md(vec![heading(3, "Short", Some("S!A1"))]);
    assert_eq!(md, "### Short");
}

#[test]
fn layout_line_kept_with_table() {
    let filler = "word ".repeat(30);
    let mut blocks = Vec::new();
    for (n, top) in [1u32, 20, 40, 60].into_iter().enumerate() {
        let a = |col: &str, row: u32| format!("{col}{row}");
        let mut l = lay(
            LayoutKind::Table,
            &format!("A{top}:B{}", top + 3),
            Some(&format!("A{}:B{}", top + 1, top + 3)),
        );
        l.header_rows = vec![top];
        l.header_paths = vec!["a".into(), "b".into()];
        l.rows = vec![row_note(top + 3, RowKind::Total, None, "SUM over B in B")];
        blocks.push(heading(
            3,
            &format!("Region {n}"),
            Some(&format!("S!A{}", top)),
        ));
        blocks.push(role_para("caption", &filler, &format!("S!C{top}")));
        // Half the tables have a merge, so the row kinds stand also right under a table.
        let (x, second) = if n % 2 == 0 {
            (
                spans(at("x", &a("A", top + 1)), 2, 1),
                vec![at("2", &a("B", top + 2))],
            )
        } else {
            (
                at("x", &a("A", top + 1)),
                vec![at("y", &a("A", top + 2)), at("2", &a("B", top + 2))],
            )
        };
        blocks.push(ltable(
            vec![
                vec![at("a", &a("A", top)), at("b", &a("B", top))],
                vec![x, at("1", &a("B", top + 1))],
                second,
                vec![at("t", &a("A", top + 3)), at("3", &a("B", top + 3))],
            ],
            1,
            l,
        ));
        blocks.push(role_para("note", &filler, &format!("S!A{}", top + 4)));
        blocks.push(ltable(
            vec![vec![at("k", &a("D", top)), at("v", &a("E", top))]],
            0,
            lay(LayoutKind::KeyValue, &format!("D{top}:E{top}"), None),
        ));
    }
    let md = sheet_doc(blocks);
    for size in [10, 30, 60, 120] {
        let pages = paginate(&md, size);
        assert!(pages.len() > 1, "{size}");
        assert_eq!(pages.concat(), md);
        for page in &pages[1..] {
            for start in [
                "|",
                "Merged cells:",
                "Total row",
                "Subtotal row",
                "Group row",
                "Table ",
                "Grid ",
                "Label and value pairs ",
                "Text ",
                "- ",
            ] {
                assert!(!page.starts_with(start), "{size}: {page:?}");
            }
        }
    }
}

#[test]
fn key_value_parts_follow_sheet_columns() {
    // B5:B6 is merged: row 6 has no value cell of its own, so its unit is not a value.
    let kv = ltable(
        vec![
            vec![
                at("Diameter", "A5"),
                spans(at("10", "B5"), 2, 1),
                at("m", "C5"),
            ],
            vec![at("Radius", "A6"), at("m", "C6")],
        ],
        0,
        lay(LayoutKind::KeyValue, "A5:C6", None),
    );
    let md = sheet_md(vec![kv]);
    assert!(
        md.ends_with("- Diameter: 10 m (B5)\n- Radius m (A6)"),
        "{md}"
    );
}

#[test]
fn name_caption_heading_shows_no_address() {
    // A defined name's anchor names no cell: a long name caption is cut, with no address.
    let long = format!("{}end", "n".repeat(130));
    let md = sheet_md(vec![heading(3, &long, Some("name:'My sheet'!Local"))]);
    assert!(
        md.starts_with(&format!("### {}...\n\n", "n".repeat(120))),
        "{md}"
    );
    assert!(md.ends_with(&format!("\n\n{long}")), "{md}");
    assert!(!md.contains('('), "{md}");
}

#[test]
fn notes_range_renders_without_a_table() {
    // When the notes do not fit with the table, split_rows gives them a range of
    // their own with table None; it renders as the lead and the notes, no header band.
    let mut l = lay(LayoutKind::Table, "A1:B9", Some("A2:B3"));
    l.header_rows = vec![1];
    l.header_paths = vec!["a".into(), "b".into()];
    let table = ltable(
        vec![
            vec![at("a", "A1"), at("b", "B1")],
            vec![at("1", "A2"), at("2", "B2")],
            vec![at("3", "A3"), at("4", "B3")],
        ],
        1,
        l,
    );
    let lead = [heading(3, "Sales", Some("S!A1"))];
    let tail = [role_para("note", &"word ".repeat(400), "S!A9")];
    let ranges = rezzer_model::split_rows(&lead, &table, &tail, 100);
    assert_eq!(ranges.len(), 2);
    let notes = ranges.last().unwrap();
    assert_eq!(notes.table, None);
    let md = sheet_md(notes.blocks.clone());
    assert!(md.starts_with("### Sales\n\nword word"), "{md}");
    assert!(md.ends_with(" (A9)"), "{md}");
    assert!(
        !md.lines()
            .any(|l| l.starts_with('|') || l.starts_with("Table ")),
        "{md}"
    );
}

#[test]
fn generated_heading_drops_the_same_lead_line() {
    // A generated heading (no anchor) that says the lead's kind and range stands for
    // the lead line.
    let text = |range: &str, data: Option<&str>| {
        ltable(
            vec![vec![at("x", "F3")], vec![at("y", "F4")]],
            0,
            lay(LayoutKind::Text, range, data),
        )
    };
    let md = sheet_md(vec![heading(3, "Text F3:F4", None), text("F3:F4", None)]);
    assert_eq!(md, "### Text F3:F4\n\n- x (F3)\n- y (F4)");
    let kv = |range: &str, data: Option<&str>| {
        ltable(
            vec![
                vec![at("gg", "K3"), at("0.75", "L3")],
                vec![at("zcor", "K4"), at("2", "L4")],
            ],
            0,
            lay(LayoutKind::KeyValue, range, data),
        )
    };
    let md = sheet_md(vec![
        heading(3, "Label and value pairs K3:L4", None),
        kv("K3:L4", None),
    ]);
    assert_eq!(
        md,
        "### Label and value pairs K3:L4\n\n- gg: 0.75 (L3)\n- zcor: 2 (L4)"
    );
    // An author heading with the same text keeps the lead.
    let md = sheet_md(vec![
        heading(3, "Text F3:F4", Some("S!F3")),
        text("F3:F4", None),
    ]);
    assert!(md.contains("\n\nText F3:F4:\n\n- x (F3)"), "{md}");
    // A generated heading with another range keeps it.
    let md = sheet_md(vec![heading(3, "Text F3:F5", None), text("F3:F4", None)]);
    assert!(md.contains("\n\nText F3:F4:\n\n"), "{md}");
    // The lead names the data range, the heading the region: they differ, the lead stays.
    let md = sheet_md(vec![
        heading(3, "Label and value pairs K2:L4", None),
        kv("K2:L4", Some("K3:L4")),
    ]);
    assert!(md.contains("\n\nLabel and value pairs K3:L4:\n\n"), "{md}");
    // Table and grid layout lines always stay.
    let mut t = lay(LayoutKind::Table, "A1:B2", Some("A2:B2"));
    t.header_rows = vec![1];
    t.header_paths = vec!["a".into(), "b".into()];
    let md = sheet_md(vec![
        heading(3, "Table A1:B2", None),
        ltable(
            vec![
                vec![at("a", "A1"), at("b", "B1")],
                vec![at("1", "A2"), at("2", "B2")],
            ],
            1,
            t,
        ),
    ]);
    assert!(
        md.contains("\n\nTable A1:B2 (data A2:B2), header row 1"),
        "{md}"
    );
    let mut g = lay(LayoutKind::Grid, "A1:B1", None);
    g.certainty = Certainty::Unsure;
    let md = sheet_md(vec![
        heading(3, "Grid A1:B1", None),
        ltable(vec![vec![at("a", "A1"), at("b", "B1")]], 0, g),
    ]);
    assert!(md.contains("\n\nGrid A1:B1, header unsure"), "{md}");
}

#[test]
fn layout_line_details_do_not_repeat_the_line() {
    // Header rows and row labels stand once; a detail keeps what it adds.
    let mut l = lay(LayoutKind::Table, "A3:C5", Some("A5:C5"));
    l.header_rows = vec![3, 4];
    l.header_paths = vec!["a".into(), "b".into(), "c".into()];
    l.label_cols = 1;
    l.found_by = vec![
        rule("G", "empty-row gaps"),
        rule("H1", "header rows 3 to 4 by type change"),
        rule("H2", "bold header rows 3 to 4"),
        rule("H3", "header row 9 by type change"),
        rule("L", "label column A"),
    ];
    let rows = || {
        vec![
            vec![at("a", "A3"), at("b", "B3"), at("c", "C3")],
            vec![at("", "A4"), at("", "B4"), at("", "C4")],
            vec![at("x", "A5"), at("1", "B5"), at("2", "C5")],
        ]
    };
    let md = sheet_md(vec![ltable(rows(), 2, l.clone())]);
    assert!(
        md.starts_with(
            "Table A3:C5 (data A5:C5), header rows 3 to 4, row labels in A, found by rules: \
             empty-row gaps, header by type change, bold header, header row 9 by type change.\n"
        ),
        "{md}"
    );
    // Several label columns; a label detail that says other columns stays.
    l.label_cols = 3;
    l.found_by = vec![
        rule("L", "label columns A to C"),
        rule("L", "label column B"),
    ];
    let md = sheet_md(vec![ltable(rows(), 2, l)]);
    assert!(
        md.starts_with(
            "Table A3:C5 (data A5:C5), header rows 3 to 4, row labels in A to C, \
             found by rules: label column B.\n"
        ),
        "{md}"
    );
}

#[test]
fn merge_note_only_for_merges_in_the_body() {
    // A header merge B1:C1 and a body merge A3:A4: only the body merge is named.
    let mut l = lay(LayoutKind::Table, "A1:C4", Some("A3:C4"));
    l.header_rows = vec![1, 2];
    l.header_paths = vec![
        "Region".into(),
        "Sales / 2024".into(),
        "Sales / 2025".into(),
    ];
    let md = sheet_md(vec![ltable(
        vec![
            vec![at("Region", "A1"), spans(at("Sales", "B1"), 1, 2)],
            vec![at("", "A2"), at("2024", "B2"), at("2025", "C2")],
            vec![spans(at("North", "A3"), 2, 1), at("1", "B3"), at("2", "C3")],
            vec![at("3", "B4"), at("4", "C4")],
        ],
        2,
        l,
    )]);
    assert!(
        md.ends_with(
            "|  | 3 | 4 |\n\n\
             Merged cells: A3:A4. Each has its text in its first cell, the cells it covers \
             are empty."
        ),
        "{md}"
    );
}

#[test]
fn one_cell_text_region_is_a_plain_line() {
    // Spec 7.4: one cell of text is its own line, under any heading.
    let one = |a1: &str| {
        ltable(
            vec![vec![at("Method: Terzaghi", a1)]],
            0,
            lay(LayoutKind::Text, "A1:A2", Some("A2")),
        )
    };
    let md = sheet_md(vec![heading(3, "STABILITY CHECK", Some("S!A1")), one("A2")]);
    assert_eq!(md, "### STABILITY CHECK\n\nMethod: Terzaghi (A2)");
    let md = sheet_md(vec![heading(3, "Text A2", None), one("A2")]);
    assert_eq!(md, "### Text A2\n\nMethod: Terzaghi (A2)");
    // A leading dash stays text.
    let md = sheet_md(vec![ltable(
        vec![vec![at("- IS 4880", "A19")], vec![at("", "A20")]],
        0,
        lay(LayoutKind::Text, "A19:A20", None),
    )]);
    assert_eq!(md, "\\- IS 4880 (A19)");
}

// ---------------------------------------------------------------------------------------
// Records, the table style and sheet selection

use rezzer_model::{split_rows, table_key};
use rezzer_render::{TableStyle, resolve_sheets};

fn records() -> RenderOptions {
    RenderOptions {
        table_style: TableStyle::Records,
        ..opts()
    }
}

/// A cell at an A1 address of the sheet that anchors write as `sheet_q`.
fn on(sheet_q: &str, text: &str, a1: &str) -> Cell {
    let mut c = at(text, a1);
    c.anchor = Some(Anchor(format!("{sheet_q}!{a1}")));
    c
}

fn named_sheet(title: &str, anchor: &str, blocks: Vec<Block>) -> Block {
    Block::Section {
        kind: SectionKind::Sheet,
        title: Some(title.into()),
        anchor: Some(Anchor(anchor.into())),
        blocks,
    }
}

fn book(sheets: Vec<Block>) -> Document {
    let mut d = doc();
    d.source.format = FormatId::Xlsx;
    d.source.name = "book.xlsx".into();
    d.body = sheets;
    d
}

/// The whole output for a book with sheet `S`, with these options.
fn sheet_doc_as(blocks: Vec<Block>, o: &RenderOptions) -> String {
    render(
        &book(vec![named_sheet("S", "S", blocks)]),
        Completeness::Complete,
        o,
    )
}

/// The rendered content of sheet `S` with these options, without its `## S` line.
fn sheet_md_as(blocks: Vec<Block>, o: &RenderOptions) -> String {
    let md = sheet_doc_as(blocks, o);
    let start = md.find("## S\n\n").expect("the sheet") + 6;
    let rest = &md[start..];
    rest[..rest.find("\n## ").unwrap_or(rest.len())]
        .trim_end()
        .to_string()
}

/// The text a Markdown reader sees: text runs, with a new line at each item, paragraph end
/// and line break.
fn seen_text(md: &str) -> String {
    let mut out = String::new();
    for e in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS) {
        match e {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::Start(Tag::Item)
            | Event::End(TagEnd::Paragraph)
            | Event::HardBreak
            | Event::SoftBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// The number of list items at each nesting depth, and whether any task marker or link
/// was read.
fn list_shape(md: &str) -> (Vec<usize>, bool) {
    let mut depth = 0usize;
    let mut items: Vec<usize> = Vec::new();
    let mut structure = false;
    for e in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS) {
        match e {
            Event::Start(Tag::List(_)) => depth += 1,
            Event::End(TagEnd::List(_)) => depth -= 1,
            Event::Start(Tag::Item) => {
                if items.len() < depth {
                    items.resize(depth, 0);
                }
                items[depth - 1] += 1;
            }
            Event::TaskListMarker(_) | Event::Start(Tag::Link { .. }) => structure = true,
            _ => {}
        }
    }
    (items, structure)
}

/// The EIA shape: a two-row header band over 14 columns, a group row and a data row with
/// empty cells.
fn eia_table() -> Block {
    let q = "Table_1_01";
    let mut l = lay(LayoutKind::Table, "A15:N18", Some("A17:N18"));
    l.key = format!("{q}!A15");
    l.header_rows = vec![15, 16];
    let mut paths = vec![
        "Period".to_string(),
        "Generation at Utility Scale Facilities / Coal".to_string(),
        "Generation at Utility Scale Facilities / Petroleum Liquids".to_string(),
    ];
    for c in 3..14 {
        paths.push(format!(
            "Generation at Utility Scale Facilities / Source {c}"
        ));
    }
    l.header_paths = paths;
    l.label_cols = 1;
    l.rows = vec![row_note(
        17,
        RowKind::Group,
        None,
        "one text in the first column",
    )];
    let letters = "ABCDEFGHIJKLMN";
    let mut band2 = vec![on(q, "Coal", "B16"), on(q, "Petroleum Liquids", "C16")];
    let mut data = vec![
        on(q, "February", "A18"),
        on(q, "44,137", "B18"),
        on(q, "740", "C18"),
    ];
    for (c, letter) in letters.chars().enumerate().skip(3) {
        band2.push(on(q, &format!("Source {c}"), &format!("{letter}16")));
        data.push(on(q, "", &format!("{letter}18")));
    }
    ltable(
        vec![
            vec![
                spans(on(q, "Period", "A15"), 2, 1),
                spans(
                    on(q, "Generation at Utility Scale Facilities", "B15"),
                    1,
                    13,
                ),
            ],
            band2,
            vec![spans(on(q, "Year 2024", "A17"), 1, 14)],
            data,
        ],
        2,
        l,
    )
}

#[test]
fn records_repeat_header_paths() {
    let d = book(vec![named_sheet(
        "Table_1_01",
        "Table_1_01",
        vec![eia_table()],
    )]);
    let md = render(&d, Completeness::Complete, &records());
    assert!(
        md.contains(
            "Table A15:N18 (data A17:N18), header rows 15 to 16, row labels in A, \
             empty cells are left out of records, found by rules: empty-row gaps.\n\n\
             - Row 18 (Table_1_01!A18:N18), group: Year 2024\n\
             \x20 - Period: February\n\
             \x20 - Generation at Utility Scale Facilities / Coal: 44,137\n\
             \x20 - Generation at Utility Scale Facilities / Petroleum Liquids: 740\n"
        ),
        "{md}"
    );
    // A reader sees the record line of the spec; the group row is no record of its own.
    let seen = seen_text(&md);
    assert!(
        seen.contains("Row 18 (Table_1_01!A18:N18), group: Year 2024\n"),
        "{seen}"
    );
    assert!(!md.contains("Row 17"), "{md}");
    assert!(!md.contains("Source 5:"), "{md}");
    // The table style changes only the table.
    let table = render(&d, Completeness::Complete, &opts());
    assert!(!table.contains("- Row 18"), "{table}");
    assert!(!table.contains("left out of records"), "{table}");
    assert!(table.contains("| Year 2024 |"), "{table}");
}

#[test]
fn records_skip_empty_cells() {
    let mut l = lay(LayoutKind::Table, "A1:C4", Some("A2:C4"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Name".into(), "Qty".into(), "Note".into()];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Name", "A1"), at("Qty", "B1"), at("Note", "C1")],
                vec![at("a", "A2"), at("", "B2"), at("fine", "C2")],
                vec![at("b", "A3"), at("2", "B3"), at("", "C3")],
                vec![at("", "A4"), at("", "B4"), at("", "C4")],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert_eq!(
        md,
        "Table A1:C4 (data A2:C4), header row 1, empty cells are left out of records, \
         found by rules: empty-row gaps.\n\n\
         - Row 2 (S!A2:C2)\n  - Name: a\n  - Note: fine\n\
         - Row 3 (S!A3:C3)\n  - Name: b\n  - Qty: 2"
    );
}

#[test]
fn records_keep_the_line_of_a_value() {
    // A value on the second line of its row (a platform on the arrival's
    // line) keeps its line in the records style, as `<br>4` does in a table.
    let mut l = lay(LayoutKind::Table, "A1:B2", Some("A2:B2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Halt".into(), "Gleis".into()];
    let mut stops = at("", "A2");
    stops.inlines = vec![
        Inline::plain("Musterstadt Hbf"),
        Inline::LineBreak,
        Inline::plain("Beispielheim"),
    ];
    let mut platform = at("", "B2");
    platform.inlines = vec![Inline::LineBreak, Inline::plain("4")];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Halt", "A1"), at("Gleis", "B1")],
                vec![stops, platform],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with(
            "- Row 2 (S!A2:B2)\n  - Halt: Musterstadt Hbf\\\n    Beispielheim\n  - Gleis:\\\n    4"
        ),
        "{md}"
    );
}

#[test]
fn headerless_table_stays_a_table_in_records() {
    // No header in the file: records would name each field by a column letter, so the rows
    // stay a table and the layout line says why.
    let mut l = lay(LayoutKind::Table, "A1:C2", None);
    l.header_paths = vec!["A".into(), "B".into(), "C".into()];
    let rows = vec![
        vec![at("Radius", "A1"), at("5.00", "B1"), at("m", "C1")],
        vec![at("Width", "A2"), at("7.89", "B2"), at("m", "C2")],
    ];
    let md = sheet_md_as(vec![ltable(rows.clone(), 0, l.clone())], &records());
    assert_eq!(
        md,
        "Table A1:C2, no header found, found by rules: empty-row gaps; shown as a table, not as records: \
         there is no header to name the fields.\n\n\
         | A | B | C |\n| --- | --- | --- |\n| Radius | 5.00 | m |\n| Width | 7.89 | m |"
    );
    // The table style is unchanged.
    let table = sheet_md_as(vec![ltable(rows, 0, l)], &opts());
    assert!(!table.contains("not as records"), "{table}");
}

#[test]
fn records_mark_subtotals() {
    let mut l = lay(LayoutKind::Table, "A1:B5", Some("A2:B5"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Region".into(), "Sales".into()];
    l.label_cols = 1;
    l.rows = vec![
        row_note(3, RowKind::Data, Some(2), "indent 1"),
        row_note(4, RowKind::Subtotal, None, "SUBTOTAL formula in B4"),
        row_note(5, RowKind::Total, None, "SUM over the rows above in B5"),
    ];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Region", "A1"), at("Sales", "B1")],
                vec![at("Oslo", "A2"), at("5", "B2")],
                vec![at("Bergen", "A3"), at("3", "B3")],
                vec![at("Subtotal", "A4"), at("8", "B4")],
                vec![at("Total", "A5"), at("8", "B5")],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with(
            "- Row 2 (S!A2:B2)\n  - Region: Oslo\n  - Sales: 5\n\
             - Row 3 (S!A3:B3), parent: Oslo\n  - Region: Bergen\n  - Sales: 3\n\
             - Row 4 (S!A4:B4), kind: subtotal\n  - Region: Subtotal\n  - Sales: 8\n\
             - Row 5 (S!A5:B5), kind: total\n  - Region: Total\n  - Sales: 8"
        ),
        "{md}"
    );
    // The records say the kinds; there is no row-kind line and no Parent column.
    assert!(!md.contains("Subtotal row"), "{md}");
    assert!(!md.contains("Parent"), "{md}");

    // A parent row whose first cell is empty: no label, as in table mode's Parent column.
    let mut l = lay(LayoutKind::Table, "A1:B3", Some("A2:B3"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Region".into(), "Sales".into()];
    l.rows = vec![row_note(3, RowKind::Data, Some(2), "indent 1")];
    let rows = vec![
        vec![at("Region", "A1"), at("Sales", "B1")],
        vec![at("", "A2"), at("7", "B2")],
        vec![at("Bergen", "A3"), at("3", "B3")],
    ];
    let md = sheet_md_as(vec![ltable(rows.clone(), 1, l.clone())], &records());
    assert!(md.contains("- Row 3 (S!A3:B3)\n"), "{md}");
    assert!(!md.contains("parent"), "{md}");
    let table = sheet_md_as(vec![ltable(rows, 1, l)], &opts());
    assert!(table.contains("|  | Bergen | 3 |"), "{table}");

    // Nested group rows name both groups; a total row belongs to no group.
    let mut l = lay(LayoutKind::Table, "A1:B5", Some("A2:B5"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Region".into(), "Sales".into()];
    l.rows = vec![
        row_note(2, RowKind::Group, None, "one text in the first column"),
        row_note(3, RowKind::Group, None, "one text in the first column"),
        row_note(5, RowKind::Total, None, "Excel table totals row"),
    ];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Region", "A1"), at("Sales", "B1")],
                vec![at("2024", "A2")],
                vec![at("Q1", "A3")],
                vec![at("Oslo", "A4"), at("5", "B4")],
                vec![at("Total", "A5"), at("5", "B5")],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with(
            "- Row 4 (S!A4:B4), group: 2024 / Q1\n  - Region: Oslo\n  - Sales: 5\n\
             - Row 5 (S!A5:B5), kind: total\n  - Region: Total\n  - Sales: 5"
        ),
        "{md}"
    );

    // A blank row between group rows keeps the nesting.
    let mut l = lay(LayoutKind::Table, "A1:B5", Some("A2:B5"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Region".into(), "Sales".into()];
    l.rows = vec![
        row_note(2, RowKind::Group, None, "one text in the first column"),
        row_note(3, RowKind::Blank, None, ""),
        row_note(4, RowKind::Group, None, "one text in the first column"),
    ];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Region", "A1"), at("Sales", "B1")],
                vec![at("2024", "A2")],
                vec![at("", "A3"), at("", "B3")],
                vec![at("Q1", "A4")],
                vec![at("Oslo", "A5"), at("5", "B5")],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with("- Row 5 (S!A5:B5), group: 2024 / Q1\n  - Region: Oslo\n  - Sales: 5"),
        "{md}"
    );
}

#[test]
fn records_keep_vertical_merges_in_each_row() {
    let mut l = lay(LayoutKind::Table, "A1:B4", Some("A2:B4"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Region".into(), "City".into()];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Region", "A1"), at("City", "B1")],
                vec![spans(at("North", "A2"), 2, 1), at("Oslo", "B2")],
                vec![at("Bergen", "B3")],
                vec![at("South", "A4"), at("Kristiansand", "B4")],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with(
            "- Row 2 (S!A2:B2)\n  - Region: North (merged A2:A3)\n  - City: Oslo\n\
             - Row 3 (S!A3:B3)\n  - Region: North (merged A2:A3)\n  - City: Bergen\n\
             - Row 4 (S!A4:B4)\n  - Region: South\n  - City: Kristiansand"
        ),
        "{md}"
    );
    assert!(!md.contains("Merged cells"), "{md}");
}

#[test]
fn records_escape_brackets() {
    let mut l = lay(LayoutKind::Table, "A1:C2", Some("A2:C2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["[a] b".into(), "Note".into(), "# c".into()];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("[a] b", "A1"), at("Note", "B1"), at("# c", "C1")],
                vec![
                    at("[x] done", "A2"),
                    at("[[Wiki]] link", "B2"),
                    at("- d", "C2"),
                ],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with(
            "- Row 2 (S!A2:C2)\n  - \\[a\\] b: \\[x\\] done\n  - Note: \\[\\[Wiki\\]\\] link\n  - \\# c: - d"
        ),
        "{md}"
    );
    let (items, structure) = list_shape(&md);
    assert_eq!(items, [1, 3], "{md}");
    assert!(!structure, "{md}");
}

#[test]
fn records_keep_line_breaks_in_item() {
    let mut l = lay(LayoutKind::Table, "A1:B2", Some("A2:B2"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Name".into(), "Note".into()];
    let mut note = at("", "B2");
    note.inlines = vec![txt("first"), Inline::LineBreak, txt("- second")];
    let md = sheet_md_as(
        vec![ltable(
            vec![
                vec![at("Name", "A1"), at("Note", "B1")],
                vec![at("a", "A2"), note],
            ],
            1,
            l,
        )],
        &records(),
    );
    assert!(
        md.ends_with("- Row 2 (S!A2:B2)\n  - Name: a\n  - Note: first\\\n    \\- second"),
        "{md}"
    );
    let (items, structure) = list_shape(&md);
    assert_eq!(items, [1, 2], "{md}");
    assert!(!structure, "{md}");
    assert!(seen_text(&md).contains("Note: first\n- second"), "{md}");
}

#[test]
fn records_blocks_of_fifty() {
    let mut l = lay(LayoutKind::Table, "A1:A121", Some("A2:A121"));
    l.header_rows = vec![1];
    l.header_paths = vec!["N".into()];
    let mut rows = vec![vec![at("N", "A1")]];
    for r in 2..=121 {
        rows.push(vec![at(&format!("v{r}"), &format!("A{r}"))]);
    }
    let md = sheet_md_as(vec![ltable(rows, 1, l)], &records());
    let blocks: Vec<&str> = md.split("\n\n").skip(1).collect();
    let sizes: Vec<usize> = blocks
        .iter()
        .map(|b| b.lines().filter(|l| l.starts_with("- Row ")).count())
        .collect();
    assert_eq!(sizes, [50, 50, 20], "{md}");
    assert!(
        blocks[1].starts_with("- Row 52 (S!A52:A52)\n  - N: v52"),
        "{md}"
    );
    assert!(!md.lines().any(|l| l.starts_with("* ")), "{md}");
    // Every record is one item; the blank lines between blocks are page borders.
    assert_eq!(list_shape(&md).0, [120, 120], "{md}");
    let whole = sheet_doc_as(
        {
            let mut l = lay(LayoutKind::Table, "A1:A121", Some("A2:A121"));
            l.header_rows = vec![1];
            l.header_paths = vec!["N".into()];
            let mut rows = vec![vec![at("N", "A1")]];
            for r in 2..=121 {
                rows.push(vec![at(&format!("v{r}"), &format!("A{r}"))]);
            }
            vec![ltable(rows, 1, l)]
        },
        &records(),
    );
    let pages = paginate(&whole, 400);
    assert!(pages.len() > 2, "{}", pages.len());
    assert_eq!(pages.concat(), whole);
    for page in &pages[1..] {
        let first = page.trim_start_matches('\n');
        assert!(
            !first.starts_with("  ") && !first.starts_with("- N:"),
            "a page starts inside a record: {page}"
        );
    }
}

#[test]
fn quoted_sheet_name_in_key_and_record_anchor() {
    let q = "'Q1 ''24'";
    assert_eq!(table_key(q, &[], "A1"), "'Q1 ''24'!A1");
    let mut l = lay(LayoutKind::Table, "A1:C2", Some("A2:C2"));
    l.key = table_key(q, &[], "A1");
    l.header_rows = vec![1];
    l.header_paths = vec!["a".into(), "b".into(), "c".into()];
    let d = book(vec![named_sheet(
        "Q1 '24",
        q,
        vec![ltable(
            vec![
                vec![on(q, "a", "A1"), on(q, "b", "B1"), on(q, "c", "C1")],
                vec![on(q, "1", "A2"), on(q, "2", "B2"), on(q, "3", "C2")],
            ],
            1,
            l,
        )],
    )]);
    let md = render(&d, Completeness::Complete, &records());
    assert!(
        md.contains("- Row 2 ('Q1 ''24'!A2:C2)\n  - a: 1\n  - b: 2\n  - c: 3\n"),
        "{md}"
    );
    let body = md.split("## Q1 '24\n\n").nth(1).expect("the sheet");
    assert_eq!(list_shape(body), (vec![1, 3], false), "{md}");
}

#[test]
fn grid_stays_grid_in_records() {
    let mut grid = lay(LayoutKind::Grid, "A1:B2", None);
    grid.certainty = Certainty::Unsure;
    grid.unsure = vec!["header rules disagree".into()];
    let mut unsure = lay(LayoutKind::Table, "D1:E2", Some("D2:E2"));
    unsure.certainty = Certainty::Unsure;
    unsure.header_rows = vec![1];
    unsure.header_paths = vec!["x".into(), "y".into()];
    let blocks = vec![
        heading(3, "Grid A1:B2", None),
        ltable(
            vec![
                vec![at("a", "A1"), at("b", "B1")],
                vec![at("1", "A2"), at("2", "B2")],
            ],
            0,
            grid,
        ),
        heading(3, "Table D1:E2", None),
        ltable(
            vec![
                vec![at("x", "D1"), at("y", "E1")],
                vec![at("1", "D2"), at("2", "E2")],
            ],
            1,
            unsure,
        ),
        heading(3, "Label and value pairs G1:H2", None),
        ltable(
            vec![
                vec![at("Width", "G1"), at("3", "H1")],
                vec![at("Depth", "G2"), at("4", "H2")],
            ],
            0,
            lay(LayoutKind::KeyValue, "G1:H2", None),
        ),
        heading(3, "Text J1:J2", None),
        ltable(
            vec![vec![at("one", "J1")], vec![at("two", "J2")]],
            0,
            lay(LayoutKind::Text, "J1:J2", None),
        ),
    ];
    let table = sheet_md_as(blocks.clone(), &opts());
    let rec = sheet_md_as(blocks, &records());
    assert_eq!(rec, table);
    assert!(rec.contains("|  | A | B |"), "{rec}");
    assert!(!rec.contains("- Row"), "{rec}");
}

/// Sheets 1 to 6: `Alpha`, `Beta`, `#2`, `Hidden` (hidden), `Data`, `data`.
fn six_sheets() -> Document {
    let mut hidden = named_sheet("Hidden", "Hidden", vec![para("h")]);
    if let Block::Section { blocks, .. } = &mut hidden {
        blocks.insert(
            0,
            Block::Paragraph {
                inlines: vec![Inline::Status {
                    text: "hidden".into(),
                    color: StatusColor::Grey,
                }],
                role: Some("status".into()),
                anchor: None,
            },
        );
    }
    book(vec![
        named_sheet("Alpha", "Alpha", vec![para("a")]),
        named_sheet("Beta", "Beta", vec![para("b")]),
        named_sheet("#2", "'#2'", vec![para("c")]),
        hidden,
        named_sheet("Data", "Data", vec![para("d")]),
        named_sheet("data", "data", vec![para("e")]),
    ])
}

fn sel(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn sheet_named_like_position_wins() {
    let d = six_sheets();
    // A name before a position: `#2` is the third sheet, not the second.
    assert_eq!(resolve_sheets(&d, &sel(&["#2"])), Ok(sel(&["#2"])));
    assert_eq!(resolve_sheets(&d, &sel(&["#1"])), Ok(sel(&["Alpha"])));
    // A hidden sheet by name and by position.
    assert_eq!(resolve_sheets(&d, &sel(&["Hidden"])), Ok(sel(&["Hidden"])));
    assert_eq!(resolve_sheets(&d, &sel(&["#4"])), Ok(sel(&["Hidden"])));
    // Exact case before any case.
    assert_eq!(resolve_sheets(&d, &sel(&["data"])), Ok(sel(&["data"])));
    assert_eq!(resolve_sheets(&d, &sel(&["Data"])), Ok(sel(&["Data"])));
    assert_eq!(resolve_sheets(&d, &sel(&["BETA"])), Ok(sel(&["Beta"])));
    // Workbook order, no duplicates.
    assert_eq!(
        resolve_sheets(&d, &sel(&["data", "#1", "alpha", "Alpha"])),
        Ok(sel(&["Alpha", "data"]))
    );
    // Two sheets that differ only by case: no guess.
    assert_eq!(
        resolve_sheets(&d, &sel(&["DATA"])),
        Err("sheet \"DATA\" matches more than one sheet: \"Data\", \"data\"".to_string())
    );
    let names = "\"Alpha\", \"Beta\", \"#2\", \"Hidden\", \"Data\", \"data\"";
    for wrong in ["Gamma", "#0", "#7", "#", " Alpha"] {
        assert_eq!(
            resolve_sheets(&d, &sel(&[wrong])),
            Err(format!(
                "unknown sheet {wrong:?}; the workbook has these sheets: {names}"
            ))
        );
    }
    // At most 50 names.
    let many = book(
        (1..=60)
            .map(|i| named_sheet(&format!("S{i}"), &format!("S{i}"), vec![para("x")]))
            .collect(),
    );
    let message = resolve_sheets(&many, &sel(&["x"])).unwrap_err();
    assert!(
        message.ends_with("\"S49\", \"S50\" and 10 more"),
        "{message}"
    );
    assert!(!message.contains("\"S51\""), "{message}");
    // Names with combining marks stay as they are in messages.
    let marks = book(vec![
        named_sheet("ข้อมูล", "ข้อมูล", vec![para("x")]),
        named_sheet("Cafe\u{301}", "Cafe\u{301}", vec![para("y")]),
    ]);
    assert_eq!(resolve_sheets(&marks, &sel(&["ข้อมูล"])), Ok(sel(&["ข้อมูล"])));
    assert_eq!(
        resolve_sheets(&marks, &sel(&["कार्य"])),
        Err(
            "unknown sheet \"कार्य\"; the workbook has these sheets: \"ข้อมูล\", \"Cafe\u{301}\""
                .to_string()
        )
    );
    // A file without sheets.
    let mut text = doc();
    text.body = vec![para("words")];
    assert_eq!(
        resolve_sheets(&text, &sel(&["a"])),
        Err("this file has no sheets to select".to_string())
    );
}

/// Two sheets, `Inputs` and `Calc` (which reads Inputs), with logic, a graph, notes, a loss
/// and an overview.
fn two_sheet_book() -> Document {
    let mut d = book(vec![
        named_sheet("Inputs", "Inputs", vec![para("input values")]),
        named_sheet("Calc", "Calc", vec![para("calc values")]),
    ]);
    d.facets.formulas = vec![
        cell_formula("Calc!B1", "=Inputs!A1*2", &["Inputs!A1"], Role::Result, 4.0),
        cell_formula("Inputs!A2", "=A1+1", &["Inputs!A1"], Role::Result, 3.0),
    ];
    d.facets.parameters = vec![parameter("Inputs!A1", Some("Rate"), 2.0, 2)];
    let mut n1 = node("n1", "Inputs!A1");
    n1.anchor = Some(Anchor("Inputs!A1".into()));
    let mut n2 = node("n2", "Calc!B1");
    n2.anchor = Some(Anchor("Calc!B1".into()));
    let mut n3 = node("n3", "Inputs!A2");
    n3.anchor = Some(Anchor("Inputs!A2".into()));
    d.facets.graphs = vec![Graph {
        id: "dependency".into(),
        kind: "dependency".into(),
        nodes: vec![n1, n2, n3],
        edges: vec![edge("n1", "n2", "feeds"), edge("n1", "n3", "feeds")],
    }];
    d.facets.annotations = vec![
        note("comment", "Inputs!A1", None, "On the input."),
        note("comment", "Calc!B1", None, "On the result."),
    ];
    d.losses = vec![loss(
        "Inputs",
        "a chart",
        LossReason::Unsupported,
        Severity::Info,
    )];
    d.overview = Some(Overview {
        parts: vec![
            part("Inputs", "2 rows x 1 column", Some(Role::Input), &[]),
            part("Calc", "1 row x 2 columns", Some(Role::Result), &["Inputs"]),
        ],
        facts: vec![("Sheets".into(), "2".into())],
    });
    d
}

#[test]
fn selection_filters_content_logic_and_overview() {
    let d = two_sheet_book();
    let all = render(&d, Completeness::Complete, &opts());
    assert!(!all.contains("not selected"), "{all}");
    assert!(!all.contains("sheets_selected"), "{all}");
    assert!(all.contains("Inputs!A2"), "{all}");

    let o = RenderOptions {
        sheets: Some(sel(&["Calc"])),
        ..opts()
    };
    let md = render(&d, Completeness::Complete, &o);
    // Content.
    assert!(md.contains("## Calc\n\ncalc values"), "{md}");
    assert!(!md.contains("## Inputs"), "{md}");
    assert!(!md.contains("input values"), "{md}");
    // Logic: only Calc, its read of the other sheet as written, with the label of the
    // parameter it reads.
    let logic = md.split("## Logic").nth(1).expect("logic");
    assert!(logic.contains("### Calc"), "{md}");
    assert!(!logic.contains("### Inputs"), "{md}");
    assert!(logic.contains("`=Inputs!A1*2`"), "{md}");
    assert!(logic.contains("| Inputs!A1 (Rate) |"), "{md}");
    // The graph keeps the edges that touch Calc.
    assert!(logic.contains("Calc!B1"), "{md}");
    assert!(!logic.contains("Inputs!A2"), "{md}");
    // The overview lists both sheets and marks the other one.
    assert!(
        md.contains("| Inputs | sheet | 2 rows x 1 column, not selected | input |  |"),
        "{md}"
    );
    assert!(
        md.contains("| Calc | sheet | 1 row x 2 columns | result | Inputs |"),
        "{md}"
    );
    // Annotations of other sheets are left out; losses stay all.
    let notes = md.split("## Annotations").nth(1).expect("annotations");
    assert!(notes.contains("On the result."), "{md}");
    assert!(!md.contains("On the input."), "{md}");
    assert!(md.contains("## Not read"), "{md}");
    assert!(md.contains("a chart"), "{md}");
    // The frontmatter says what was chosen, after the file facts and before the authors.
    let mut d = d;
    d.properties.authors = vec!["Ann".into()];
    d.properties.facts.pages = Some(2);
    let o = RenderOptions {
        sheets: Some(sel(&["Inputs", "Calc"])),
        table_style: TableStyle::Records,
        ..opts()
    };
    let md = render(&d, Completeness::Complete, &o);
    assert!(
        frontmatter_of(&md).contains(
            "losses: 1\npages: 2\ntable_style: \"records\"\nsheets_selected: [\"Inputs\", \"Calc\"]\nauthors: [\"Ann\"]\n"
        ),
        "{md}"
    );
}

#[test]
fn table_style_names() {
    for (text, style) in [
        ("table", TableStyle::Table),
        ("records", TableStyle::Records),
        (" Records ", TableStyle::Records),
        ("TABLE", TableStyle::Table),
    ] {
        assert_eq!(text.parse::<TableStyle>(), Ok(style), "{text}");
    }
    assert_eq!(TableStyle::Records.name(), "records");
    assert_eq!(TableStyle::default(), TableStyle::Table);
    assert_eq!(
        "rows".parse::<TableStyle>(),
        Err("unknown table style \"rows\", expected table or records".to_string())
    );
    assert_eq!(
        "ข้อมูล".parse::<TableStyle>(),
        Err("unknown table style \"ข้อมูล\", expected table or records".to_string())
    );
}

#[test]
fn row_ranges_same_in_both_styles() {
    let mut l = lay(LayoutKind::Table, "A1:B41", Some("A2:B41"));
    l.header_rows = vec![1];
    l.header_paths = vec!["Id".into(), "Text".into()];
    let mut rows = vec![vec![at("Id", "A1"), at("Text", "B1")]];
    for r in 2..=41 {
        rows.push(vec![
            at(&format!("r{r}"), &format!("A{r}")),
            at(&"x".repeat(40), &format!("B{r}")),
        ]);
    }
    let table = ltable(rows, 1, l);
    let ranges = split_rows(&[], &table, &[], 120);
    assert!(ranges.len() > 2, "{}", ranges.len());
    let mut next = 2;
    for range in &ranges {
        let expected: Vec<u32> = (range.first..=range.last).collect();
        assert_eq!(range.first, next);
        next = range.last + 1;
        // The rows of the table rendering, by their first cell.
        let as_table = sheet_md_as(range.blocks.clone(), &opts());
        let table_rows: Vec<u32> = as_table
            .lines()
            .filter_map(|l| l.strip_prefix("| r"))
            .map(|l| l.split(' ').next().unwrap().parse().unwrap())
            .collect();
        // The rows of the records rendering, by their record line.
        let as_records = sheet_md_as(range.blocks.clone(), &records());
        let record_rows: Vec<u32> = as_records
            .lines()
            .filter_map(|l| l.strip_prefix("- Row "))
            .map(|l| l.split(' ').next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(table_rows, expected, "{as_table}");
        assert_eq!(record_rows, expected, "{as_records}");
        assert_ne!(as_table, as_records);
    }
    assert_eq!(next, 42);
}

#[test]
fn overview_marks_only_sheets_that_are_not_chosen() {
    let mut d = two_sheet_book();
    d.body.push(Block::Section {
        kind: SectionKind::Chapter,
        title: Some("Notes".into()),
        anchor: Some(Anchor("notes".into())),
        blocks: vec![para("words")],
    });
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Loose".into()),
        anchor: None,
        blocks: vec![para("loose")],
    });
    let mut notes = part("Notes", "1 paragraph", None, &[]);
    notes.id = "notes".into();
    notes.kind = "chapter".into();
    let mut loose = part("Loose", "1 row x 1 column", None, &[]);
    loose.id = "part:4".into();
    if let Some(o) = d.overview.as_mut() {
        o.parts.push(notes);
        o.parts.push(loose);
    }
    let o = RenderOptions {
        sheets: Some(sel(&["Calc"])),
        ..opts()
    };
    let md = render(&d, Completeness::Complete, &o);
    assert!(
        md.contains("| Inputs | sheet | 2 rows x 1 column, not selected |"),
        "{md}"
    );
    assert!(
        md.contains("| Notes | chapter | 1 paragraph |  |  |"),
        "{md}"
    );
    assert!(
        md.contains("| Loose | sheet | 1 row x 1 column |  |  |"),
        "{md}"
    );
    assert_eq!(md.matches("not selected").count(), 1, "{md}");
}

#[test]
fn empty_sheet_list_writes_every_sheet() {
    let d = two_sheet_book();
    let none = render(&d, Completeness::Complete, &opts());
    let empty = render(
        &d,
        Completeness::Complete,
        &RenderOptions {
            sheets: Some(Vec::new()),
            ..opts()
        },
    );
    assert_eq!(empty, none);
}

/// A workbook whose `Inputs` sheet holds a layout table over each range, each under its
/// anchored heading when it has one.
fn regions_book(regions: &[(Option<&str>, &str)]) -> Document {
    let mut d = workbook();
    let mut blocks = Vec::new();
    for (k, (title, range)) in regions.iter().enumerate() {
        if let Some(t) = title {
            blocks.push(heading(3, t, Some(&format!("Inputs!A{}", k + 1))));
        }
        blocks.push(ltable(Vec::new(), 0, lay(LayoutKind::Table, range, None)));
    }
    d.body[0] = Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Inputs".into()),
        anchor: Some(Anchor("Inputs".into())),
        blocks,
    };
    d
}

/// A parameter with a path; its label is the path joined.
fn path_param(anchor: &str, path: &[&str], value: f64) -> Parameter {
    Parameter {
        path: path.iter().map(|p| (*p).to_string()).collect(),
        ..parameter(anchor, Some(&path.join(" / ")), value, 1)
    }
}

/// The Markdown of the `#### Parameters` part of a sheet's Logic, up to the next `####`.
fn parameters_part(logic: &str, sheet: &str) -> String {
    let head = format!("### {sheet}\n\n#### Parameters\n");
    let start = logic
        .find(&head)
        .unwrap_or_else(|| panic!("no parameters of {sheet}: {logic}"))
        + head.len();
    let rest = &logic[start..];
    let end = rest.find("\n#").map_or(rest.len(), |e| e + 1);
    rest[..end].to_string()
}

/// The Label column of every row of the pipe tables in `md`, in order.
fn label_cells(md: &str) -> Vec<String> {
    md.lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| Cell") && !l.starts_with("| ---"))
        .map(|l| l.split(" | ").nth(2).unwrap_or("").to_string())
        .collect()
}

#[test]
fn param_label_is_shortest_unique_suffix() {
    let mut d = regions_book(&[(Some("Lining"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["Lining", "Loads", "Dead"], 1.0),
        path_param("Inputs!B6", &["Lining", "Loads", "Live"], 2.0),
        path_param("Inputs!B7", &["Lining", "Geometry", "Dead"], 3.0),
    ];
    let logic = logic_of(&d, false);
    let part = parameters_part(&logic, "Inputs");
    assert_eq!(part.matches("Parameters in Lining:").count(), 1, "{part}");
    assert_eq!(
        label_cells(&part),
        ["Loads / Dead", "Live", "Geometry / Dead"],
        "{part}"
    );
    // The model keeps the full path.
    assert_eq!(
        d.facets.parameters[0].label.as_deref(),
        Some("Lining / Loads / Dead")
    );
}

#[test]
fn parameter_title_leaves_every_label_a_part() {
    // One member: the title is its start, the label its last part.
    let mut d = regions_book(&[(Some("INPUTS"), "A1:C20")]);
    d.facets.parameters = vec![path_param("Inputs!B5", &["INPUTS", "Span"], 1.0)];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in INPUTS:"), "{part}");
    assert_eq!(label_cells(&part), ["Span"], "{part}");
    // A one-part path has no title.
    d.facets.parameters = vec![path_param("Inputs!B5", &["Span"], 1.0)];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(!part.contains("Parameters in"), "{part}");
    assert_eq!(label_cells(&part), ["Span"], "{part}");
    // A path that is the start of another: the title stops before the shorter one's end.
    let mut d = regions_book(&[(Some("A"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["A", "B"], 1.0),
        path_param("Inputs!B7", &["A", "B", "C"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in A:"), "{part}");
    assert_eq!(label_cells(&part), ["B", "C"], "{part}");
    // Equal paths show the parts after the title, never the title again; their cells tell
    // them apart.
    let mut d = regions_book(&[(Some("INPUTS"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["INPUTS", "t"], 1.0),
        path_param("Inputs!B9", &["INPUTS", "t"], 2.0),
        path_param("Inputs!B11", &["INPUTS", "Span"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in INPUTS:"), "{part}");
    assert_eq!(label_cells(&part), ["t", "t", "Span"], "{part}");
}

#[test]
fn parameter_without_label_keeps_the_group_title() {
    let mut d = regions_book(&[(Some("INPUTS"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["INPUTS", "Span"], 1.0),
        parameter("Inputs!B6", None, 2.0, 1),
        path_param("Inputs!B7", &["INPUTS", "Rise"], 3.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in INPUTS:"), "{part}");
    assert_eq!(label_cells(&part), ["Span", "", "Rise"], "{part}");
}

#[test]
fn equal_paths_of_a_run_fold_and_take_one_label() {
    // A run of cells with one path is one row: its label is the path's end, not the full path.
    let mut d = regions_book(&[(Some("Sensitivity"), "E48:F72")]);
    let mut list: Vec<Parameter> = (0..4)
        .map(|i| path_param(&format!("Inputs!E{}", 49 + i), &["Sensitivity", "t"], 0.1))
        .collect();
    list.push(path_param("Inputs!F49", &["Sensitivity", "FoS"], 1.5));
    d.facets.parameters = list;
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in Sensitivity:"), "{part}");
    assert_eq!(label_cells(&part), ["t", "FoS"], "{part}");
    assert!(part.contains("| E49:E52 |"), "{part}");
}

#[test]
fn parameters_group_by_region_in_reading_order() {
    let mut d = workbook();
    d.body = vec![
        Block::Section {
            kind: SectionKind::Sheet,
            title: Some("Inputs".into()),
            anchor: Some(Anchor("Inputs".into())),
            blocks: vec![
                heading(3, "INPUTS", Some("Inputs!A1")),
                ltable(
                    Vec::new(),
                    0,
                    lay(LayoutKind::KeyValue, "A1:B3", Some("A2:B3")),
                ),
                heading(3, "Loads", Some("Inputs!D1")),
                ltable(
                    Vec::new(),
                    1,
                    lay(LayoutKind::Table, "D1:E3", Some("D2:E3")),
                ),
            ],
        },
        sheet("Calc", "Calc"),
    ];
    // Row-major order mixes the regions; the groups follow the regions.
    d.facets.parameters = vec![
        path_param("Inputs!B2", &["INPUTS", "Span"], 1.0),
        path_param("Inputs!E2", &["Loads", "Dead"], 2.0),
        path_param("Inputs!B3", &["INPUTS", "Rise"], 3.0),
        path_param("Inputs!E3", &["Loads", "Live"], 4.0),
        path_param("Inputs!H9", &["Other"], 5.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    let first = part.find("Parameters in INPUTS:").expect("first group");
    let second = part.find("Parameters in Loads:").expect("second group");
    assert!(first < second, "{part}");
    assert_eq!(
        label_cells(&part),
        ["Span", "Rise", "Dead", "Live", "Other"],
        "{part}"
    );
    // Each group is its own table, the cell outside every region last.
    assert_eq!(part.matches("| Cell |").count(), 3, "{part}");
    assert!(part.find("| H9 |").unwrap() > second, "{part}");
}

#[test]
fn group_title_text_is_escaped() {
    let mut d = regions_book(&[(Some("*Loads* [kN]"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["*Loads* [kN]", "Dead"], 1.0),
        path_param("Inputs!B6", &["*Loads* [kN]", "Live"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(
        part.contains("Parameters in \\*Loads\\* \\[kN\\]:"),
        "{part}"
    );
}

#[test]
fn cross_sheet_reference_uses_full_path() {
    let mut d = regions_book(&[(Some("Lining"), "A1:C20")]);
    d.facets.formulas = vec![
        cell_formula("Calc!C1", "=Inputs!B5*2", &["Inputs!B5"], Role::Result, 2.0),
        cell_formula(
            "Inputs!C5",
            "=B5+B6",
            &["Inputs!B5", "Inputs!B6"],
            Role::Result,
            3.0,
        ),
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:dead", "Inputs!$B$5", &["Inputs!B5"], None)
        },
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:span", "Inputs!$B$9", &["Inputs!B9"], None)
        },
    ];
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["Lining", "Loads", "Dead"], 1.0),
        path_param("Inputs!B6", &["Lining", "Loads", "Live"], 2.0),
    ];
    let logic = logic_of(&d, false);
    // The read from another sheet names the full path; the read on its own sheet does not.
    assert!(
        logic.contains("| C1 | 1 | `=Inputs!B5*2` | Inputs!B5 (Lining / Loads / Dead) |"),
        "{logic}"
    );
    assert!(logic.contains("| C5 | 1 | `=B5+B6` | B5, B6 |"), "{logic}");
    // `### Names` names the full path of the cell a name stands for.
    let names = &logic[logic.find("### Names").unwrap()..];
    assert!(
        names.contains("| Name | Scope | Kind | Refers to | Label | Value | Read by | Note |"),
        "{names}"
    );
    assert!(
        names.contains("| dead | workbook | name | `Inputs!$B$5` | Lining / Loads / Dead |"),
        "{names}"
    );
    assert!(
        names.contains("| span | workbook | name | `Inputs!$B$9` |  |"),
        "{names}"
    );
    // In the sheet's own part the label is short, under its title.
    let part = parameters_part(&logic, "Inputs");
    assert!(part.contains("Parameters in Lining / Loads:"), "{part}");
    assert_eq!(label_cells(&part), ["Dead", "Live"], "{part}");

    // A selected sheet that reads a parameter of a sheet not selected keeps the full path.
    let md = render(
        &d,
        Completeness::Complete,
        &RenderOptions {
            sheets: Some(sel(&["Calc"])),
            sections: Some(vec![OutputSection::Logic]),
            ..opts()
        },
    );
    assert!(!md.contains("### Inputs"), "{md}");
    assert!(md.contains("Inputs!B5 (Lining / Loads / Dead)"), "{md}");
    assert!(
        md.contains("| dead | workbook | name | `Inputs!$B$5` | Lining / Loads / Dead |"),
        "{md}"
    );
}

#[test]
fn names_table_without_labelled_cells_keeps_its_columns() {
    let mut d = workbook();
    d.facets.formulas = vec![Formula {
        role: None,
        kind: Some(FormulaKind::Name),
        ..formula("name:rate", "Inputs!$B$1", &["Inputs!B1"], None)
    }];
    let logic = logic_of(&d, false);
    assert!(
        logic.contains("| Name | Scope | Kind | Refers to | Value | Read by | Note |"),
        "{logic}"
    );
}

#[test]
fn column_header_alone_is_no_group_title() {
    // `Parameter | Value | Unit` with no heading above: every path starts with the header
    // `Value`, which is no title.
    let mut d = regions_book(&[(None, "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["Value", "Diameter"], 1.0),
        path_param("Inputs!B6", &["Value", "Length"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(!part.contains("Parameters in"), "{part}");
    assert_eq!(label_cells(&part), ["Diameter", "Length"], "{part}");
    // Equal paths without a title keep the header part: it is written nowhere else.
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["Value", "kg"], 1.0),
        path_param("Inputs!B7", &["Value", "kg"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert_eq!(label_cells(&part), ["Value / kg", "Value / kg"], "{part}");
    // Under a heading the title stays, written whole.
    let mut d = regions_book(&[(Some("INPUTS"), "A1:C20")]);
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["INPUTS", "Value", "Diameter"], 1.0),
        path_param("Inputs!B6", &["INPUTS", "Value", "Length"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(part.contains("Parameters in INPUTS / Value:"), "{part}");
    assert_eq!(label_cells(&part), ["Diameter", "Length"], "{part}");
    // Parameters in no region have no title.
    let mut d = workbook();
    d.facets.parameters = vec![
        path_param("Inputs!B5", &["Lining", "Dead"], 1.0),
        path_param("Inputs!B6", &["Lining", "Live"], 2.0),
    ];
    let part = parameters_part(&logic_of(&d, false), "Inputs");
    assert!(!part.contains("Parameters in"), "{part}");
    assert_eq!(label_cells(&part), ["Dead", "Live"], "{part}");
}

#[test]
fn names_label_that_repeats_the_name_is_left_out() {
    let mut d = workbook();
    d.facets.formulas = vec![
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:gg", "Inputs!$B$1", &["Inputs!B1"], None)
        },
        Formula {
            role: None,
            kind: Some(FormulaKind::Name),
            ..formula("name:span", "Inputs!$B$2", &["Inputs!B2"], None)
        },
    ];
    d.facets.parameters = vec![
        path_param("Inputs!B1", &["gg"], 1.0),
        path_param("Inputs!B2", &["Lining", "Span"], 2.0),
    ];
    let logic = logic_of(&d, false);
    assert!(
        logic.contains("| gg | workbook | name | `Inputs!$B$1` |  |"),
        "{logic}"
    );
    assert!(
        logic.contains("| span | workbook | name | `Inputs!$B$2` | Lining / Span |"),
        "{logic}"
    );
}

/// PivotSheet2 of pivots.xlsx in small: column D is the pivot's grand total column, row 5
/// its grand total row.
fn pivot_with_total_column() -> Block {
    let mut l = lay(LayoutKind::Table, "A1:D5", Some("A2:D5"));
    l.header_rows = vec![1];
    l.header_paths = vec![
        "Row Labels".into(),
        "blue".into(),
        "yellow".into(),
        "Grand Total".into(),
    ];
    l.label_cols = 1;
    l.total_columns = vec![4];
    l.found_by = vec![Evidence::Pivot { name: "P".into() }];
    l.certainty = Certainty::Exact;
    l.rows = vec![row_note(5, RowKind::Total, None, "pivot total row")];
    ltable(
        vec![
            vec![
                at("Row Labels", "A1"),
                at("blue", "B1"),
                at("yellow", "C1"),
                at("Grand Total", "D1"),
            ],
            vec![at("a", "A2"), at("1", "B2"), at("2", "C2"), at("3", "D2")],
            vec![at("b", "A3"), at("4", "B3"), at("", "C3"), at("4", "D3")],
            vec![at("c", "A4"), at("", "B4"), at("5", "C4"), at("5", "D4")],
            vec![
                at("Grand Total", "A5"),
                at("5", "B5"),
                at("7", "C5"),
                at("12", "D5"),
            ],
        ],
        1,
        l,
    )
}

#[test]
fn pivot_total_column_is_named_under_the_table() {
    let md = sheet_md(vec![pivot_with_total_column()]);
    assert!(
        md.ends_with(
            "| Grand Total | 5 | 7 | 12 |\n\n\
             Total row: 5 (pivot total row). Total column: D (pivot table grand total)."
        ),
        "{md}"
    );
    // A pivot without a total row: the line starts with the column.
    let Block::Table {
        layout: Some(mut l),
        rows,
        ..
    } = pivot_with_total_column()
    else {
        panic!()
    };
    l.rows.clear();
    l.total_columns = vec![3, 4];
    let md = sheet_md(vec![ltable(rows, 1, *l)]);
    assert!(
        md.ends_with("\n\nTotal columns: C, D (pivot table grand total)."),
        "{md}"
    );
}

#[test]
fn records_mark_the_total_column() {
    let md = sheet_md_as(vec![pivot_with_total_column()], &records());
    assert!(
        md.contains(
            "- Row 2 (S!A2:D2)\n  - Row Labels: a\n  - blue: 1\n  - yellow: 2\n  \
             - Grand Total: 3 (total)\n"
        ),
        "{md}"
    );
    assert!(
        md.ends_with(
            "- Row 5 (S!A5:D5), kind: total\n  - Row Labels: Grand Total\n  - blue: 5\n  \
             - yellow: 7\n  - Grand Total: 12 (total)"
        ),
        "{md}"
    );
    assert!(!md.contains("Total column"), "{md}");
}

#[test]
fn total_column_line_stays_with_its_table_on_a_page() {
    let Block::Table {
        layout: Some(mut l),
        rows,
        ..
    } = pivot_with_total_column()
    else {
        panic!()
    };
    l.rows.clear();
    let mut blocks = Vec::new();
    for _ in 0..40 {
        blocks.push(ltable(rows.clone(), 1, (*l).clone()));
    }
    let md = sheet_doc(blocks);
    for size in [10, 30, 60, 120] {
        let pages = paginate(&md, size);
        assert!(pages.len() > 1, "{size}");
        for page in &pages[1..] {
            assert!(!page.starts_with("Total column"), "{size}: {page:?}");
        }
    }
}

#[test]
fn csv_layout_line_names_label_columns_by_number() {
    let mut l = lay(LayoutKind::Table, "A1:C2", None);
    l.label_cols = 2;
    l.found_by = vec![rule("L", "label columns A to B")];
    let table = ltable(
        vec![
            vec![at("a", "A1"), at("x", "B1"), at("1", "C1")],
            vec![at("b", "A2"), at("y", "B2"), at("2", "C2")],
        ],
        0,
        l.clone(),
    );
    let mut d = doc();
    d.source.format = FormatId::Csv;
    d.source.name = "data.csv".into();
    d.body = vec![Block::Section {
        kind: SectionKind::Sheet,
        title: Some("S".into()),
        anchor: Some(Anchor("S".into())),
        blocks: vec![table],
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("Table A1:C2, no header found, row labels in columns 1 to 2.\n"),
        "{md}"
    );
    // One label column; sheets keep the letters.
    l.label_cols = 1;
    l.found_by = vec![rule("L", "label column A")];
    let rows = vec![vec![at("a", "A1"), at("1", "B1")]];
    let Block::Section { blocks, .. } = &mut d.body[0] else {
        panic!()
    };
    *blocks = vec![ltable(rows.clone(), 0, l.clone())];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains(", row labels in column 1.\n"), "{md}");
    let md = sheet_md(vec![ltable(rows, 0, l)]);
    assert!(md.contains(", row labels in A.\n"), "{md}");
}

#[test]
fn trailing_spaces_stay_out_of_the_address() {
    let md = sheet_md(vec![role_para(
        "note",
        "Source: survey (CBDRB-FY24-0085).   ",
        "S!A63",
    )]);
    assert_eq!(md, "Source: survey (CBDRB-FY24-0085). (A63)");
}

// ---------------------------------------------------------------------------------------
// Frontmatter for import into Crystalline

/// The top-level keys of the frontmatter, in order.
fn frontmatter_keys(md: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut depth = 0usize;
    let mut want_key = false;
    for item in saphyr_parser::Parser::new_from_str(frontmatter_of(md)) {
        let (event, _) = item.expect("valid yaml");
        match event {
            saphyr_parser::Event::MappingStart(..) => {
                depth += 1;
                want_key = depth == 1;
            }
            saphyr_parser::Event::SequenceStart(..) => depth += 1,
            saphyr_parser::Event::MappingEnd | saphyr_parser::Event::SequenceEnd => {
                depth -= 1;
                want_key = depth == 1;
            }
            saphyr_parser::Event::Scalar(value, ..) if depth == 1 => {
                if want_key {
                    keys.push(value.into_owned());
                }
                want_key = !want_key;
            }
            _ => {}
        }
    }
    keys
}

/// The value line of `key` in the frontmatter, without the key.
fn fm_line<'a>(md: &'a str, key: &str) -> Option<&'a str> {
    frontmatter_of(md)
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
}

/// Crystalline's Q001 count: non-blank body lines outside fenced code, the fence lines
/// themselves counted as inside.
fn content_lines(md: &str) -> usize {
    let mut open: Option<(char, usize)> = None;
    let mut n = 0;
    for line in after_frontmatter(md).split('\n') {
        let trimmed = line.trim_start_matches(' ');
        let marker = (line.len() - trimmed.len() <= 3)
            .then(|| trimmed.chars().next())
            .flatten()
            .filter(|c| *c == '`' || *c == '~')
            .map(|c| (c, trimmed.chars().take_while(|x| *x == c).count()))
            .filter(|(_, run)| *run >= 3);
        match open {
            None => {
                if let Some(m) = marker {
                    open = Some(m);
                } else if !line.trim().is_empty() {
                    n += 1;
                }
            }
            Some((c, run)) => {
                if let Some((mc, mr)) = marker
                    && mc == c
                    && mr >= run
                    && trimmed[mr..].trim().is_empty()
                {
                    open = None;
                }
            }
        }
    }
    n
}

fn vision_asset(id: &str) -> Asset {
    Asset {
        id: id.into(),
        path: None,
        sha256: "00".into(),
        mime: "image/png".into(),
        caption: None,
        alt: None,
        needs_vision: true,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }
}

fn plain_table() -> Block {
    Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![Cell::new(vec![txt("a")])],
            vec![Cell::new(vec![txt("1")])],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }
}

#[test]
fn type_source_and_status_stable() {
    let mut o = opts();
    o.archive_ref = Some("rezzer://sha256/abc123/report.md".into());
    let md = render(&doc(), Completeness::Complete, &o);
    assert!(md.starts_with("---\ntype: source\n"), "{md}");
    let keys = frontmatter_keys(&md);
    let at = |k: &str| keys.iter().position(|x| x == k).expect(k);
    assert_eq!(at("status"), at("sources") + 1, "{keys:?}");
    assert_eq!(at("source_sha256"), at("status") + 1, "{keys:?}");
    assert_eq!(fm_line(&md, "status"), Some("stable"));
    // Without the archive it follows the date.
    let md = render(&doc(), Completeness::Complete, &opts());
    assert!(
        md.contains("\ntemporal_confidence: inferred\nstatus: stable\nsource_sha256: "),
        "{md}"
    );
}

#[test]
fn tags_closed_set_and_folded_keywords() {
    let mut d = doc();
    d.source.format = FormatId::ThreeMf;
    d.properties.keywords = vec![
        "Security Controls".into(),
        "NIST_800".into(),
        "Größe".into(),
        "nist-800".into(),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"three-mf\", \"security-controls\", \"nist-800\"]")
    );
    assert_eq!(
        fm_line(&md, "keywords"),
        Some("[\"Security Controls\", \"NIST_800\", \"Größe\", \"nist-800\"]")
    );
}

#[test]
fn tags_without_keywords_are_the_closed_set() {
    let md = render(&doc(), Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "tags"), Some("[\"rezzer\", \"markdown\"]"));
    assert_eq!(fm_line(&md, "keywords"), None);
    // File system tags fold in after the keywords; their raw form stays in file_tags.
    let mut d = doc();
    d.properties.keywords = vec!["Plan".into()];
    d.source.file_tags = vec!["Work  Items".into(), "plan".into(), "日本".into()];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"markdown\", \"plan\", \"work-items\"]")
    );
    assert_eq!(
        fm_line(&md, "file_tags"),
        Some("[\"Work  Items\", \"plan\", \"日本\"]")
    );
}

#[test]
fn form_and_signed_kind_words() {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.facets.fields = vec![form_field("Name", Role::Input, None, &[])];
    d.facets.signatures = vec![Signature {
        anchor: None,
        kind: "field".into(),
        signer: None,
        date: None,
        reason: None,
        location: None,
        sub_filter: None,
        covers_whole_file: true,
        later_revisions: 0,
    }];
    d.properties.facts.signed = Some(true);
    d.properties.keywords = vec!["Form".into()];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"pdf\", \"form\", \"signed\"]")
    );
    // A usage rights signature alone does not sign the file.
    d.facets.signatures[0].kind = "usage-rights".into();
    d.properties.facts.signed = Some(false);
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"pdf\", \"form\"]")
    );
    // Nor when the reader could not say whether the file is signed.
    d.properties.facts.signed = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"pdf\", \"form\"]")
    );
    // A signing signature in the list then signs it.
    d.facets.signatures[0].kind = "field".into();
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "tags"),
        Some("[\"rezzer\", \"pdf\", \"form\", \"signed\"]")
    );
}

#[test]
fn confidence_explicit_for_document_date() {
    let mut d = doc();
    d.properties.created = Some(Value::DateTime {
        value: "2020-09-23T10:00:00Z".into(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2020-09-23\ntemporal_confidence: explicit\n"),
        "{md}"
    );
}

#[test]
fn confidence_inferred_for_file_date() {
    let md = render(&doc(), Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2026-01-05\ntemporal_confidence: inferred\n"),
        "{md}"
    );
    // The birth time serves when there is no modification time.
    let mut d = doc();
    d.source.modified = None;
    d.source.created = Some("2025-07-08T09:00:00Z".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2025-07-08\ntemporal_confidence: inferred\n"),
        "{md}"
    );
}

#[test]
fn no_date_no_confidence() {
    let mut d = doc();
    d.source.modified = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "source_date"), None, "{md}");
    assert_eq!(fm_line(&md, "temporal_confidence"), None, "{md}");
    assert_eq!(fm_line(&md, "file_modified"), None, "{md}");
}

#[test]
fn unreal_source_date_is_left_out() {
    let mut d = doc();
    d.source.modified = Some("2026-02-30T00:00:00Z".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "source_date"), None, "{md}");
    assert_eq!(fm_line(&md, "temporal_confidence"), None, "{md}");
    // The file date itself is still written as the file system gave it.
    assert_eq!(fm_line(&md, "file_modified"), Some("2026-02-30T00:00:00Z"));
}

#[test]
fn file_keys_in_order_and_left_out_when_empty() {
    let mut d = doc();
    d.source.created = Some("2025-11-29T07:00:00Z".into());
    d.source.downloaded_from = Some("https://example.org/a b.md".into());
    d.source.file_tags = vec!["Red".into()];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "\nsource_size: 42\n\
             file_created: 2025-11-29T07:00:00Z\n\
             file_modified: 2026-01-05T10:00:00Z\n\
             downloaded_from: \"https://example.org/a b.md\"\n\
             file_tags: [\"Red\"]\n\
             format: markdown\n"
        ),
        "{md}"
    );
    let mut d = doc();
    d.source.modified = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("\nsource_size: 42\nformat: markdown\n"), "{md}");
    for key in [
        "file_created",
        "file_modified",
        "downloaded_from",
        "file_tags",
    ] {
        assert_eq!(fm_line(&md, key), None, "{key}");
    }
}

#[test]
fn part_keys_in_order() {
    let mut d = doc();
    d.properties.title = Some("Big Report".into());
    d.properties.facts.pages = Some(9);
    let mut o = opts();
    o.parts = Some(5);
    o.part = Some(rezzer_render::PartMeta {
        index: 3,
        count: 5,
        location: "pages 12 to 20".into(),
        title: "Big Report: Results".into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    assert!(
        md.contains("\nlosses: 0\nparts: 5\npart: 3\nlocation: \"pages 12 to 20\"\npages: 9\n"),
        "{md}"
    );
    assert_eq!(fm_line(&md, "title"), Some("\"Big Report: Results\""));
    assert_eq!(
        fm_line(&md, "description"),
        Some("\"Part 3 of 5 of \\\"Big Report\\\": pages 12 to 20.\"")
    );
    assert!(
        after_frontmatter(&md).starts_with("\n# Big Report: Results\n"),
        "{md}"
    );
    // The main document has only the part count.
    let mut o = opts();
    o.parts = Some(5);
    let md = render(&d, Completeness::Complete, &o);
    assert!(md.contains("\nlosses: 0\nparts: 5\npages: 9\n"), "{md}");
    let keys = frontmatter_keys(&md);
    assert!(
        !keys.iter().any(|k| k == "part" || k == "location"),
        "{keys:?}"
    );
}

#[test]
fn never_permalink_recorded_at_or_verified() {
    let mut d = rich_document();
    d.source.created = Some("2025-11-29T07:00:00Z".into());
    d.source.downloaded_from = Some("https://example.org/x".into());
    d.source.file_tags = vec!["Red".into()];
    d.properties.title = Some("T".into());
    d.properties.description = Some("D".into());
    d.properties.authors = vec!["Ann".into()];
    d.properties.language = Some("en".into());
    d.properties.keywords = vec!["k".into()];
    d.properties.created = Some(Value::Date {
        value: "2025-01-01".into(),
    });
    d.properties.modified = Some(Value::Date {
        value: "2025-01-02".into(),
    });
    d.properties.facts = FileFacts {
        pages: Some(1),
        tagged: Some(true),
        encrypted: Some(false),
        signed: Some(true),
        signatures: Some(1),
        revisions: Some(1),
        form_fields: Some(1),
        has_javascript: Some(false),
        layers: Some(1),
    };
    let mut o = opts();
    o.archive_ref = Some("rezzer://sha256/abc123/report.md".into());
    o.table_style = rezzer_render::TableStyle::Records;
    o.parts = Some(2);
    o.part = Some(rezzer_render::PartMeta {
        index: 1,
        count: 2,
        location: "page 1".into(),
        title: "T: one".into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    let keys = frontmatter_keys(&md);
    assert!(keys.len() > 30, "{keys:?}");
    for banned in ["permalink", "recorded_at", "verified"] {
        assert!(!keys.iter().any(|k| k == banned), "{banned} in {keys:?}");
    }
}

#[test]
fn own_description_wins() {
    let mut d = doc();
    d.properties.description = Some("  The yearly report.  ".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "description"), Some("\"The yearly report.\""));
    // A blank one gives way to the template.
    d.properties.description = Some(" \n ".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "description"), Some("\"Markdown, 42 bytes.\""));
}

#[test]
fn description_template_pdf() {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.source.size = 1_234_567;
    d.properties.title = Some("SP 800-53 Rev. 5".into());
    d.properties.modified = Some(Value::DateTime {
        value: "2020-09-23T12:00:00Z".into(),
    });
    d.properties.facts.pages = Some(48);
    d.body = (0..26).map(|_| plain_table()).collect();
    d.body.push(Block::Section {
        kind: SectionKind::Other,
        title: Some("Outline".into()),
        anchor: None,
        blocks: vec![para("Intro, page 1"), para("Scope, page 2")],
    });
    // The outline counts once, however many entries it has.
    d.facets.outline = ["Intro", "Scope"]
        .into_iter()
        .zip(1..)
        .map(|(title, page)| OutlineEntry {
            level: 1,
            title: title.into(),
            page: Some(page),
        })
        .collect();
    d.assets = (0..12).map(|i| vision_asset(&format!("img{i}"))).collect();
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "description"),
        Some(
            "\"PDF, 48 pages, \\\"SP 800-53 Rev. 5\\\", 2020-09-23. 26 tables, 1 outline, 12 pictures that need vision.\""
        )
    );
}

#[test]
fn description_template_counts_in_order_and_singular() {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.properties.facts.pages = Some(1);
    d.body = vec![plain_table()];
    d.facets.formulas = vec![formula("A1", "=1", &[], None)];
    d.facets.fields = vec![form_field("Name", Role::Input, None, &[])];
    d.facets.signatures = vec![Signature {
        anchor: None,
        kind: "field".into(),
        signer: None,
        date: None,
        reason: None,
        location: None,
        sub_filter: None,
        covers_whole_file: true,
        later_revisions: 0,
    }];
    d.facets.annotations = vec![Annotation {
        kind: "note".into(),
        author: None,
        date: None,
        anchor: Some(Anchor("p1".into())),
        quoted: None,
        body: vec![txt("x")],
        replies: Vec::new(),
        resolved: None,
    }];
    d.assets = vec![vision_asset("a")];
    d.losses = vec![
        loss("p1", "a font", LossReason::Unsupported, Severity::Info),
        loss("p1", "a region", LossReason::Uncertain, Severity::Info),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "description"),
        Some(
            "\"PDF, 1 page. 1 table, 1 formula, 1 form field, 1 signature, 1 annotation, 1 picture that needs vision, 1 part not read.\""
        )
    );
    // A picture that shows a block of the text (a region kept as
    // laid out) is no picture of the file. It is counted apart, in words of its own.
    let region = |id: &str| Asset {
        shows: Some(Anchor("p1:b1".into())),
        ..vision_asset(id)
    };
    for (regions, want) in [
        (
            1,
            "1 picture that needs vision, 1 region to look at, 1 part not read.",
        ),
        (
            2,
            "1 picture that needs vision, 2 regions to look at, 1 part not read.",
        ),
    ] {
        d.assets = vec![vision_asset("a")];
        d.assets
            .extend((0..regions).map(|k| region(&format!("r{k}"))));
        let md = render(&d, Completeness::Complete, &opts());
        let line = fm_line(&md, "description").expect("a description");
        assert!(line.ends_with(&format!("1 annotation, {want}\"")), "{line}");
    }
    d.assets = vec![region("r")];
    let md = render(&d, Completeness::Complete, &opts());
    let line = fm_line(&md, "description").expect("a description");
    assert!(
        line.ends_with("1 annotation, 1 region to look at, 1 part not read.\""),
        "{line}"
    );
}

#[test]
fn description_template_workbook_and_text() {
    let sheet = |name: &str| Block::Section {
        kind: SectionKind::Sheet,
        title: Some(name.into()),
        anchor: Some(Anchor(name.into())),
        blocks: vec![plain_table()],
    };
    let mut d = doc();
    d.source.format = FormatId::Xlsx;
    d.properties.title = Some("Budget".into());
    d.body = vec![sheet("Costs"), sheet("Income")];
    let mut name = formula("name:Rate", "=0.2", &[], None);
    name.kind = Some(FormulaKind::Name);
    d.facets.formulas = vec![
        formula("Costs!B2", "=1", &[], None),
        formula("Costs!B3", "=2", &[], None),
        name,
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "description"),
        Some("\"XLSX, 2 sheets, \\\"Budget\\\". 2 tables, 2 formulas.\"")
    );
    // A CSV file: the size of its one part.
    let mut d = doc();
    d.source.format = FormatId::Csv;
    d.body = vec![sheet("data")];
    d.overview = Some(Overview {
        parts: vec![part("data", "12 rows x 4 columns", None, &[])],
        facts: Vec::new(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        fm_line(&md, "description"),
        Some("\"CSV, 12 rows x 4 columns. 1 table.\"")
    );
    // Plain text: the byte count. The file date never goes into the template.
    let mut d = doc();
    d.source.format = FormatId::Text;
    d.source.size = 1;
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "description"), Some("\"Text, 1 byte.\""));
    // Any other format: its name in upper case.
    d.source.format = FormatId::Docx;
    d.source.size = 900;
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(fm_line(&md, "description"), Some("\"DOCX, 900 bytes.\""));
}

#[test]
fn empty_file_gets_three_lines() {
    let mut s = source();
    s.format = FormatId::Empty;
    s.size = 0;
    s.name = "empty.txt".into();
    let mut d = Document::new(s);
    d.body = vec![para("The file is empty.")];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        after_frontmatter(&md),
        "\n# empty.txt\n\nEmpty file, 0 bytes.\n\nThe file is empty.\n"
    );
    assert_eq!(content_lines(&md), 3);
}

#[test]
fn short_body_gets_description() {
    let mut d = doc();
    d.properties.description = Some("# Not a heading\n- part_of [x](y.md)".into());
    d.body = vec![para("Only line.")];
    let md = render(&d, Completeness::Complete, &opts());
    let body = after_frontmatter(&md);
    assert_eq!(
        body,
        "\n# report.md\n\n\\# Not a heading\n\\- part_of \\[x\\](y.md)\n\nOnly line.\n"
    );
    assert_eq!(content_lines(&md), 4);
    // Lines inside a fence do not count.
    let mut d = doc();
    d.body = vec![
        para("Before."),
        Block::Code {
            lang: None,
            text: "a\nb\nc".into(),
            anchor: None,
        },
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        after_frontmatter(&md).starts_with("\n# report.md\n\nMarkdown, 42 bytes.\n\nBefore.\n"),
        "{md}"
    );
    assert_eq!(content_lines(&md), 3);
}

#[test]
fn long_body_unchanged() {
    let mut d = doc();
    d.body = vec![para("One."), para("Two.")];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(after_frontmatter(&md), "\n# report.md\n\nOne.\n\nTwo.\n");
    assert_eq!(content_lines(&md), 3);
}

#[test]
fn part_heading_equal_to_its_title_is_written_once() {
    let mut d = doc();
    d.properties.title = Some("Big Report".into());
    d.body = vec![
        Block::Heading {
            level: 1,
            inlines: vec![txt("Big Report: Results")],
            anchor: None,
        },
        para("One."),
        para("Two."),
    ];
    let mut o = opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 2,
        count: 3,
        location: "Results".into(),
        title: "Big Report: Results".into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    assert_eq!(md.matches("Big Report: Results\n").count(), 1, "{md}");
    assert!(
        after_frontmatter(&md).starts_with("\n# Big Report: Results\n\nOne.\n"),
        "{md}"
    );
    // A part that opens with the document's own heading keeps it, one level down.
    d.body[0] = Block::Heading {
        level: 1,
        inlines: vec![txt("Big Report")],
        anchor: None,
    };
    let md = render(&d, Completeness::Complete, &o);
    assert!(
        after_frontmatter(&md).starts_with("\n# Big Report: Results\n\n## Big Report\n"),
        "{md}"
    );
}

#[test]
fn chosen_sections_without_content_say_so() {
    let mut d = doc();
    d.body = vec![para("One."), para("Two.")];
    let mut o = opts();
    o.sections = Some(vec![OutputSection::Logic]);
    let md = render(&d, Completeness::Complete, &o);
    assert_eq!(
        after_frontmatter(&md),
        "\n# report.md\n\nMarkdown, 42 bytes.\n\nThe chosen sections have no content.\n"
    );
    assert_eq!(content_lines(&md), 3);
}

#[test]
fn long_own_description_stays_one_scalar() {
    let long = format!("{}\n{}", "word ".repeat(600), "x\"y".repeat(200));
    let mut d = doc();
    d.properties.description = Some(long.clone());
    let md = render(&d, Completeness::Complete, &opts());
    let line = fm_line(&md, "description").expect("description");
    assert!(line.starts_with('"') && line.ends_with('"'), "{line}");
    let mut scalars = Vec::new();
    for item in saphyr_parser::Parser::new_from_str(frontmatter_of(&md)) {
        if let (saphyr_parser::Event::Scalar(v, ..), _) = item.expect("valid yaml") {
            scalars.push(v.into_owned());
        }
    }
    let at = scalars.iter().position(|s| s == "description").unwrap();
    assert_eq!(scalars[at + 1], long.trim());
}

#[test]
fn found_title_and_date_keys() {
    let mut d = doc();
    d.properties.title = Some("Rechnung".into());
    d.properties.title_from = Some("largest heading in the top third of page 1".into());
    d.properties.document_date = Some(rezzer_model::FoundDate {
        date: "2026-02-01".into(),
        from: "date label \"Datum\" on page 1".into(),
    });
    d.properties.language = Some("de".into());
    let md = render(&d, Completeness::Complete, &opts());
    // The page's date is the source date, as explicit as a date of the file's own.
    assert!(
        md.contains("\nsource_date: 2026-02-01\ntemporal_confidence: explicit\n"),
        "{md}"
    );
    assert!(
        md.contains(
            "\nlanguage: \"de\"\n\
             title_from: \"largest heading in the top third of page 1\"\n\
             document_date: \"2026-02-01\"\n\
             document_date_from: \"date label \\\"Datum\\\" on page 1\"\n---\n"
        ),
        "{md}"
    );
    assert_eq!(fm_line(&md, "title"), Some("\"Rechnung\""));
    let keys = frontmatter_keys(&md);
    let at = |k: &str| keys.iter().position(|x| x == k).unwrap_or(usize::MAX);
    assert!(at("language") < at("title_from"), "{keys:?}");
    assert!(at("title_from") < at("document_date"), "{keys:?}");
    assert!(at("document_date") < at("document_date_from"), "{keys:?}");
    assert_eq!(at("document_date_from"), keys.len() - 1, "{keys:?}");
}

#[test]
fn file_date_wins_over_the_found_date() {
    let mut d = doc();
    d.properties.document_date = Some(rezzer_model::FoundDate {
        date: "2026-02-01".into(),
        from: "date label \"Datum\" on page 1".into(),
    });
    d.properties.modified = Some(Value::DateTime {
        value: "2020-09-23T10:00:00Z".into(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2020-09-23\ntemporal_confidence: explicit\n"),
        "{md}"
    );
    // The found date is still said.
    assert_eq!(fm_line(&md, "document_date"), Some("\"2026-02-01\""));
    // A found date that is no calendar date is neither the source date nor said.
    let mut d = doc();
    d.properties.document_date = Some(rezzer_model::FoundDate {
        date: "2026-02-30".into(),
        from: "date label \"Datum\" on page 1".into(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2026-01-05\ntemporal_confidence: inferred\n"),
        "{md}"
    );
    assert_eq!(fm_line(&md, "document_date"), None, "{md}");
    assert_eq!(fm_line(&md, "document_date_from"), None, "{md}");
}

#[test]
fn title_from_is_only_for_the_document_title() {
    let mut d = doc();
    d.properties.title = Some("Rechnung".into());
    d.properties.title_from = Some("largest heading in the top third of page 1".into());
    let mut o = opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 2,
        count: 3,
        location: "pages 3 to 4".into(),
        title: "Rechnung: Positionen".into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    assert_eq!(fm_line(&md, "title"), Some("\"Rechnung: Positionen\""));
    assert_eq!(fm_line(&md, "title_from"), None, "{md}");
}

#[test]
fn geometry_does_not_change_markdown() {
    for plain in [rich_document(), paged_document()] {
        let mut with = plain.clone();
        let mut g = rezzer_model::Geometry::default();
        assert!(g.add_page(1, [612.0, 792.0]));
        assert!(g.push(
            1,
            rezzer_model::PlacedBox {
                kind: rezzer_model::BoxKind::Text,
                bounds: [10.0, 10.0, 100.0, 40.0],
                anchor: None,
            }
        ));
        with.geometry = Some(Box::new(g));
        for completeness in [Completeness::Complete, Completeness::Partial] {
            assert_eq!(
                render(&plain, completeness, &opts()),
                render(&with, completeness, &opts())
            );
        }
    }
}

fn spatial(lines: &[&[(u32, &str)]]) -> Block {
    Block::Spatial {
        lines: lines
            .iter()
            .map(|l| rezzer_model::SpatialLine {
                pieces: l
                    .iter()
                    .map(|(col, text)| rezzer_model::SpatialPiece {
                        col: *col,
                        text: (*text).into(),
                        spans: Vec::new(),
                    })
                    .collect(),
            })
            .collect(),
        links: Vec::new(),
        grid: None,
        anchor: None,
    }
}

/// `block` (kept as laid out) at the column `col` of its page's grid, as a further row of
/// the block before it or not.
fn on_grid(mut block: Block, col: u32, joins: bool) -> Block {
    if let Block::Spatial { grid, .. } = &mut block {
        *grid = Some(rezzer_model::SpatialGrid { col, joins });
    }
    block
}

#[test]
fn spatial_renders_as_plain_lines_without_a_fence() {
    // Each line of the layout is a line of its own; nothing is aligned in columns.
    let md = body_of(vec![spatial(&[
        &[(0, "Name"), (12, "Betrag")],
        &[(0, "Muster GmbH"), (12, "1.234,56")],
    ])]);
    assert!(
        md.contains("\nName   Betrag\\\nMuster GmbH 1.234,56\n"),
        "{md}"
    );
    assert!(!md.contains("```"), "{md}");
}

#[test]
fn spatial_pieces_apart_get_the_same_gap_at_any_distance() {
    // A piece that stands apart from the one before it gets the gap, however far: the gap
    // says where a piece ends, not where its column is. A piece that touches gets one space.
    for (col, want) in [(5, "\nabcd x\n"), (6, "\nabcd   x\n"), (40, "\nabcd   x\n")] {
        let md = body_of(vec![spatial(&[&[(0, "abcd"), (col, "x")]])]);
        assert!(md.contains(want), "{col}: {md}");
    }
    // The first piece of a line starts the line, whatever the column the lines start at.
    let md = body_of(vec![spatial(&[&[(30, "abcd")], &[(30, "x")]])]);
    assert!(md.contains("\nabcd\\\nx\n"), "{md}");
}

#[test]
fn spatial_lines_keep_their_indent_against_the_leftmost_line() {
    // In a listing the indent carries meaning. A line that
    // starts right of the leftmost line of its block is written with its indent, counted
    // from that line, as no-break spaces: they stay in a paragraph where spaces would not.
    let md = body_of(vec![spatial(&[
        &[(6, "def scale(x):")],
        &[(10, "y = x * 2")],
        &[(10, "return y"), (30, "# twice")],
        &[(6, "print(scale(4))")],
    ])]);
    let nb = "\u{a0}".repeat(4);
    assert!(
        md.contains(&format!(
            "\ndef scale(x):\\\n{nb}y = x \\* 2\\\n{nb}return y   # twice\\\nprint(scale(4))\n"
        )),
        "{md}"
    );
    // Also on the first line, and a marker after an indent opens no block.
    let md = body_of(vec![spatial(&[&[(3, "- a")], &[(1, "b")]])]);
    assert!(md.contains("\n\u{a0}\u{a0}- a\\\nb\n"), "{md}");
    let mut read = String::new();
    let text = "\u{a0}\u{a0}- a\\\nb";
    for event in Parser::new_ext(text, Options::empty()) {
        match event {
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => {}
            Event::Text(t) => read.push_str(&t),
            Event::HardBreak => read.push('\n'),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(read, "\u{a0}\u{a0}- a\nb");
    // Other white space at the start of a paragraph still goes, as before.
    let md = body_of(vec![Block::paragraph(vec![txt("\u{3000} \tfirst")])]);
    assert!(md.contains("\n\nfirst\n"), "{md}");
    // An indent too far to pad is not written; the text stays.
    let md = body_of(vec![spatial(&[&[(0, "a")], &[(u32::MAX, "late")]])]);
    assert!(md.contains("\na\\\nlate\n"), "{md}");
}

#[test]
fn spatial_indents_of_a_wide_block_are_scaled_down() {
    // The indent of a line shows that it is indented and how far against the other lines
    // of its block. On a wide page a line may start hundreds of columns in: written out, the
    // no-break spaces would be most of the Markdown. A block whose widest indent is over 32
    // columns has its indents scaled so that the widest is 32; their order stays.
    let nb = |n: usize| "\u{a0}".repeat(n);
    let md = body_of(vec![spatial(&[
        &[(0, "left")],
        &[(100, "middle")],
        &[(400, "right")],
        &[(1, "near")],
    ])]);
    assert!(
        md.contains(&format!(
            "\nleft\\\n{}middle\\\n{}right\\\n{}near\n",
            nb(8),
            nb(32),
            nb(1)
        )),
        "{md}"
    );
    // The bound from both sides: a widest indent of 32 is written as it is, one of 33 is
    // scaled (the line at 3 of 33 columns stands at 3 of 32).
    let md = body_of(vec![spatial(&[&[(0, "a")], &[(16, "b")], &[(32, "c")]])]);
    assert!(
        md.contains(&format!("\na\\\n{}b\\\n{}c\n", nb(16), nb(32))),
        "{md}"
    );
    let md = body_of(vec![spatial(&[&[(0, "a")], &[(11, "b")], &[(33, "c")]])]);
    assert!(
        md.contains(&format!("\na\\\n{}b\\\n{}c\n", nb(11), nb(32))),
        "{md}"
    );
    let md = body_of(vec![spatial(&[&[(0, "a")], &[(11, "b")], &[(66, "c")]])]);
    assert!(
        md.contains(&format!("\na\\\n{}b\\\n{}c\n", nb(6), nb(32))),
        "{md}"
    );
    // Many lines far in: the indents are a small share of the text, not most of it.
    let texts: Vec<String> = (0..2000).map(|k| format!("line {k}")).collect();
    let rows: Vec<Vec<(u32, &str)>> = texts
        .iter()
        .enumerate()
        .map(|(k, t)| vec![((k % 1000) as u32, t.as_str())])
        .collect();
    let rows: Vec<&[(u32, &str)]> = rows.iter().map(Vec::as_slice).collect();
    let md = body_of(vec![spatial(&rows)]);
    let pad = md.chars().filter(|c| *c == '\u{a0}').count();
    assert!(pad <= 32 * 2000, "{pad}");
    assert!(md.contains("line 1999"));
}

#[test]
fn spatial_links_references_and_marks_are_written_in_the_lines() {
    let span = |start, end, link: Option<u32>, note: Option<&str>| rezzer_model::SpatialSpan {
        start,
        end,
        link,
        footnote: note.map(str::to_string),
        ..rezzer_model::SpatialSpan::default()
    };
    let piece = |col, text: &str, spans| rezzer_model::SpatialPiece {
        col,
        text: text.into(),
        spans,
    };
    let line = |pieces| rezzer_model::SpatialLine { pieces };
    let strong = rezzer_model::SpatialSpan {
        start: 0,
        end: 5,
        strong: true,
        ..rezzer_model::SpatialSpan::default()
    };
    let emphasis = rezzer_model::SpatialSpan {
        start: 6,
        end: 10,
        emphasis: true,
        ..rezzer_model::SpatialSpan::default()
    };
    let block = Block::Spatial {
        lines: vec![
            line(vec![piece(
                0,
                "Name1",
                vec![span(4, 5, None, Some("p1-1"))],
            )]),
            line(vec![piece(0, "www.x.de", vec![span(0, 8, Some(0), None)])]),
            line(vec![piece(
                0,
                "see y here",
                vec![span(4, 5, Some(1), None)],
            )]),
            line(vec![piece(0, "Total gross now", vec![strong, emphasis])]),
            // A span that points to no link of the block keeps its text.
            line(vec![piece(0, "lost", vec![span(0, 4, Some(9), None)])]),
            // A span past the end of the text is cut; one before the last is plain text.
            line(vec![piece(
                0,
                "abcdef",
                vec![span(2, 40, Some(1), None), span(1, 3, Some(0), None)],
            )]),
            // Two spans of one link that follow one another are one link (a bold bracket
            // alone cannot be marked, so the renderer marks the word with it); the same
            // link after other text is a link of its own.
            line(vec![piece(
                0,
                "see x.de) or x.de",
                vec![
                    span(4, 8, Some(0), None),
                    rezzer_model::SpatialSpan {
                        start: 8,
                        end: 9,
                        link: Some(0),
                        strong: true,
                        ..rezzer_model::SpatialSpan::default()
                    },
                    span(13, 17, Some(0), None),
                ],
            )]),
            // The white space around a piece is not written, inside a span or not.
            line(vec![
                piece(0, "  left ", Vec::new()),
                piece(20, " right  ", vec![span(0, 8, Some(1), None)]),
            ]),
        ],
        links: vec!["http://www.x.de/".into(), "https://y.org/".into()],
        grid: None,
        anchor: None,
    };
    let md = body_of(vec![block]);
    assert!(
        md.contains(
            "\nName[^p1-1]\\\n[www.x.de](http://www.x.de/)\\\nsee [y](https://y.org/) here\\\n\
             **Total** *gros*s now\\\nlost\\\nab[cdef](https://y.org/)\\\n\
             see [**x.de)**](http://www.x.de/) or [x.de](http://www.x.de/)\\\n\
             left   [right](https://y.org/)\n"
        ),
        "{md}"
    );
    assert!(!md.contains("Links:"), "{md}");
}

#[test]
fn spatial_text_is_escaped() {
    // The text is the file's own: what would be Markdown is escaped, also at a line start.
    let md = body_of(vec![spatial(&[
        &[(0, "*a* [b](c)"), (20, "")],
        &[],
        &[(0, "# no heading")],
        &[(0, "1. no list"), (14, "a ``` b")],
    ])]);
    assert!(
        md.contains("\n\\*a\\* \\[b\\](c)\\\n\\# no heading\\\n1\\. no list   a \\`\\`\\` b\n"),
        "{md}"
    );
}

#[test]
fn spatial_huge_column_keeps_text_and_stays_short() {
    for line in [
        &[(u32::MAX, "late"), (0, "x")][..],
        &[(0, "a"), (u32::MAX, "late"), (u32::MAX, "end")][..],
    ] {
        let md = body_of(vec![spatial(&[line])]);
        let at = md.find("late").unwrap();
        assert!(md[at..].len() < 200, "{md}");
    }
    let md = body_of(vec![spatial(&[&[(0, "a"), (u32::MAX, "late")]])]);
    assert!(md.contains("\na   late\n"), "{md}");
}

#[test]
fn spatial_line_break_in_a_piece_is_a_space() {
    let md = body_of(vec![spatial(&[&[(0, "a\nb\r\nc"), (10, "d")]])]);
    assert!(md.contains("\na b  c   d\n"), "{md}");
}

#[test]
fn spatial_empty_lines_and_nesting() {
    // A line without text is no line of the Markdown: a blank line would end the paragraph.
    let md = body_of(vec![spatial(&[&[(0, "a")], &[], &[(4, " ")], &[(0, "b")]])]);
    assert!(md.contains("\na\\\nb\n"), "{md}");
    let md = body_of(vec![Block::Quote {
        blocks: vec![spatial(&[&[(0, "a"), (3, "b")], &[(0, "c")]])],
        cite: None,
        kind: None,
        anchor: None,
    }]);
    assert!(md.contains("> a   b\\\n> c"), "{md}");
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![spatial(&[&[(0, "a"), (3, "b")], &[(0, "c")]])]],
        anchor: None,
    }]);
    assert!(md.contains("- a   b\\\n  c"), "{md}");
}

#[test]
fn a_merged_cell_is_named_by_its_text_and_its_row_as_the_table_shows_it() {
    // The note names a merged cell by its text and its place, the rows
    // counted as the pipe table shows them: the header line is row 1, also when it is empty
    // (no header row) or holds several header rows.
    let cell = |t: &str| Cell::new(vec![txt(t)]);
    let wide = |t: &str| {
        let mut c = cell(t);
        c.col_span = 2;
        c
    };
    let table = |header_rows: usize, rows: Vec<Vec<Cell>>| {
        body_of(vec![Block::Table {
            caption: None,
            header_rows,
            role: None,
            rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        }])
    };
    // No header row: the empty header line is row 1, the first row of the model row 2.
    let md = table(
        0,
        vec![
            vec![cell("Net"), cell("19%"), cell("84,00")],
            vec![wide("Tax total:"), cell("15,96")],
        ],
    );
    assert!(
        md.contains(
            "|  |  |  |\n| --- | --- | --- |\n| Net | 19% | 84,00 |\n| Tax total: |  | 15,96 |\n\n\
             Merged cells: `Tax total:` (row 3 column 1) over 2 columns. Each has"
        ),
        "{md}"
    );
    // One header row: it is row 1 as before.
    let md = table(
        1,
        vec![
            vec![cell("a"), cell("b")],
            vec![cell("c"), cell("d")],
            vec![wide("both")],
        ],
    );
    assert!(
        md.contains("Merged cells: `both` (row 3 column 1) over 2 columns. Each has"),
        "{md}"
    );
    // Two header rows are one header line: the first body row is row 2.
    let md = table(
        2,
        vec![
            vec![cell("a"), cell("b")],
            vec![cell("c"), cell("d")],
            vec![cell("e"), cell("f")],
            vec![wide("both")],
        ],
    );
    assert!(
        md.contains(
            "| a c | b d |\n| --- | --- |\n| e | f |\n| both |  |\n\n\
             Merged cells: `both` (row 3 column 1) over 2 columns. Each has"
        ),
        "{md}"
    );
    // A merged cell without text is named by its place alone; a long text by its start,
    // 40 characters at most; markup and a backtick of the text are kept out of the name.
    let long = "a ` b ".repeat(10);
    let mut strong = Cell::new(vec![Inline::Text {
        text: "Sum".into(),
        emphasis: false,
        strong: true,
        strike: false,
        mark: None,
        no_label: false,
    }]);
    strong.col_span = 2;
    let md = table(
        1,
        vec![
            vec![cell("a"), cell("b")],
            vec![wide("")],
            vec![wide(&long)],
            vec![wide(&"x".repeat(40))],
            vec![wide(&"x".repeat(41))],
            vec![strong],
        ],
    );
    assert!(
        md.contains(&format!(
            "Merged cells: an empty cell (row 2 column 1) over 2 columns, \
             ``a ` b a ` b a ` b a ` b a ` b a ` b a `...`` (row 3 column 1) over 2 columns, \
             `{}` (row 4 column 1) over 2 columns, `{}...` (row 5 column 1) over 2 columns, \
             `Sum` (row 6 column 1) over 2 columns. Each has",
            "x".repeat(40),
            "x".repeat(40)
        )),
        "{md}"
    );
}

#[test]
fn text_is_escaped_only_where_it_would_open_a_block_or_emphasis() {
    // A marker at a line start is escaped only when it opens a
    // block (a list marker needs a space or the line end after it), and an underscore
    // between letters or digits never makes emphasis. What needs no escape is written as
    // it is: an agent reads the raw Markdown.
    let lines = [
        // As they are.
        ("3.1 Text backends", "3.1 Text backends"),
        ("03.04.2026", "03.04.2026"),
        ("12)x", "12)x"),
        ("-414", "-414"),
        ("+49 30 1234", "+49 30 1234"),
        ("convert_single and a_1_b", "convert_single and a_1_b"),
        // Escaped: these would open a list, a heading, a rule or emphasis.
        ("1. item", "1\\. item"),
        ("2) item", "2\\) item"),
        ("7.", "7\\."),
        ("- item", "\\- item"),
        ("-", "\\-"),
        ("---", "\\---"),
        ("- - -", "\\- - -"),
        ("+ item", "\\+ item"),
        ("+", "\\+"),
        ("# title", "\\# title"),
        ("=", "\\="),
        ("> quote", "\\> quote"),
        ("_a_ and a_ b and a__b", "\\_a\\_ and a\\_ b and a\\_\\_b"),
        ("_start and end_", "\\_start and end\\_"),
    ];
    // Each line is a paragraph of its own: a marker stands at a line start and at its end.
    let md = body_of(
        lines
            .iter()
            .map(|(text, _)| Block::paragraph(vec![txt(text)]))
            .collect(),
    );
    let want: Vec<&str> = lines.iter().map(|(_, want)| *want).collect();
    let want = want.join("\n\n");
    assert!(md.contains(&format!("\n\n{want}\n")), "{md}");
    // Read back, each is a paragraph of the same text and nothing else.
    let mut read = Vec::new();
    // Every extension but the one that rewrites the text's own hyphens and quotes.
    let all = Options::all() - Options::ENABLE_SMART_PUNCTUATION;
    for event in Parser::new_ext(&want, all) {
        match event {
            Event::Start(Tag::Paragraph) => read.push(String::new()),
            Event::End(TagEnd::Paragraph) => {}
            Event::Text(t) => read.last_mut().expect("a paragraph").push_str(&t),
            other => panic!("{other:?} in {want}"),
        }
    }
    let plain: Vec<&str> = lines.iter().map(|(text, _)| *text).collect();
    assert_eq!(read, plain);
    // Before a line break of the paragraph a marker opens nothing: the break follows it.
    let md = body_of(vec![Block::paragraph(vec![
        txt("7."),
        Inline::LineBreak,
        txt("-"),
        Inline::LineBreak,
        txt("end"),
    ])]);
    assert!(md.contains("\n\n7.\\\n-\\\nend\n"), "{md}");
}

/// The paragraphs `md` reads as (their text, a soft or hard break as a line feed); any other
/// block (a rule, a heading, a list) fails.
fn read_paragraphs(md: &str) -> Vec<String> {
    let all = Options::all() - Options::ENABLE_SMART_PUNCTUATION;
    let mut read = Vec::new();
    for event in Parser::new_ext(md, all) {
        match event {
            Event::Start(Tag::Paragraph) => read.push(String::new()),
            Event::End(TagEnd::Paragraph) => {}
            Event::Text(t) => read.last_mut().expect("a paragraph").push_str(&t),
            Event::SoftBreak | Event::HardBreak => {
                read.last_mut().expect("a paragraph").push('\n');
            }
            other => panic!("{other:?} in {md}"),
        }
    }
    read
}

/// Renders `text` as a paragraph of its own and as the last line of a paragraph under a
/// line of words, and checks the Markdown line it is written as and that both read back as
/// paragraphs of the same text.
fn stays_text(text: &str, want: &str) {
    let alone = body_of(vec![Block::paragraph(vec![txt(text)])]);
    assert!(alone.contains(&format!("\n\n{want}\n")), "{alone}");
    let under = body_of(vec![Block::paragraph(vec![
        txt("Sum of the month"),
        Inline::LineBreak,
        txt(text),
    ])]);
    assert!(
        under.contains(&format!("\n\nSum of the month\\\n{want}\n")),
        "{under}"
    );
    let md = format!("{want}\n\nSum of the month\\\n{want}\n");
    assert_eq!(
        read_paragraphs(&md),
        [text.to_string(), format!("Sum of the month\n{text}")],
        "{md}"
    );
}

// A line that CommonMark reads as a thematic break or as the
// underline of a setext heading is escaped, so it stays the text it is. One test per form.

#[test]
fn hyphens_with_a_blank_between_them_are_no_rule() {
    // Three hyphens or more with blanks between them are a thematic break.
    stays_text("-- -", "\\-- -");
}

#[test]
fn two_groups_of_hyphens_are_no_rule() {
    // A sum underline printed as text in two columns.
    stays_text("-----   -----", "\\-----   -----");
    stays_text("--\t-", "\\--\t-");
    // Hyphens before a word open nothing and stay.
    stays_text("-- x", "-- x");
    stays_text("--x --", "--x --");
}

#[test]
fn stars_with_blanks_between_them_are_no_rule() {
    stays_text("* * *", "\\* \\* \\*");
}

#[test]
fn a_line_of_underscores_is_no_rule() {
    stays_text("___", "\\_\\_\\_");
}

#[test]
fn a_line_of_equal_signs_is_no_underline_of_a_heading() {
    stays_text("===", "\\===");
}

#[test]
fn a_line_of_hyphens_is_no_rule_and_no_underline_of_a_heading() {
    stays_text("---", "\\---");
}

#[test]
fn a_line_of_dashes_in_two_pieces_kept_as_laid_out_is_no_rule() {
    // The failure of the finding through its path: a block kept as laid out whose last line
    // holds two pieces of hyphens, written with the gap between pieces.
    let md = body_of(vec![spatial(&[
        &[(0, "12,00"), (10, "34,00")],
        &[(0, "-----"), (10, "-----")],
    ])]);
    assert!(
        md.contains("\n\n12,00   34,00\\\n\\-----   -----\n"),
        "{md}"
    );
    let from = md.find("12,00").unwrap();
    let to = md[from..].find("\n\n").map_or(md.len(), |n| from + n);
    assert_eq!(
        read_paragraphs(&md[from..to]),
        ["12,00   34,00\n-----   -----"]
    );
}

#[test]
fn spatial_blocks_in_the_same_columns_are_one_aligned_fence() {
    // The engine may cut a small table into regions of one line each. Blocks
    // kept as laid out that the reader places as rows under one another at one column of the
    // page grid are written as one fence, each piece at its column: which value stands
    // under which label is meaning, and plain lines with one gap do not say it.
    let md = body_of(vec![
        on_grid(
            spatial(&[&[(4, "Kind Goods Base"), (30, "Rate"), (40, "Tax")]]),
            7,
            false,
        ),
        on_grid(
            spatial(&[&[(4, "Std"), (22, "252,10"), (40, "19"), (50, "47,90")]]),
            7,
            true,
        ),
    ]);
    assert!(
        md.contains(
            "\n```text\nKind Goods Base           Rate      Tax\n\
             Std               252,10            19        47,90\n```\n"
        ),
        "{md}"
    );
    // A whole run, not pairs: each block joins the one before it. A picture between two
    // blocks does not end the run and is written after the fence.
    let md = body_of(vec![
        on_grid(spatial(&[&[(0, "a"), (10, "b")]]), 0, false),
        Block::Media {
            asset: "gone".into(),
            alt: Some("mark".into()),
            anchor: None,
        },
        on_grid(spatial(&[&[(0, "c"), (12, "d")]]), 0, true),
        on_grid(spatial(&[&[(3, "e"), (12, "f")], &[(0, "g")]]), 0, true),
    ]);
    assert!(
        md.contains("\n```text\na         b\nc           d\n   e        f\ng\n```\n"),
        "{md}"
    );
    assert!(
        md.find("g\n```\n").unwrap() < md.find("Picture gone").unwrap(),
        "{md}"
    );
}

#[test]
fn spatial_blocks_that_are_no_rows_on_one_grid_stay_plain_lines() {
    // The columns of a block are counted from its own left edge, so equal
    // columns of two blocks say nothing about the page. Both ways: no place on the page
    // known, another column of the page grid (the second block starts further right), a
    // block that does not join (too far under the first), another block between, one block
    // alone.
    let a = || spatial(&[&[(0, "a"), (10, "b")]]);
    let c = || spatial(&[&[(0, "c"), (10, "d")]]);
    for list in [
        vec![a(), c()],
        vec![on_grid(a(), 0, false), c()],
        vec![a(), on_grid(c(), 0, true)],
        vec![on_grid(a(), 0, false), on_grid(c(), 30, true)],
        vec![on_grid(a(), 0, false), on_grid(c(), 0, false)],
        vec![
            on_grid(a(), 0, false),
            Block::Paragraph {
                inlines: vec![Inline::plain("between")],
                role: None,
                anchor: None,
            },
            on_grid(c(), 0, true),
        ],
        vec![on_grid(
            spatial(&[&[(0, "a"), (10, "b")], &[(0, "c"), (10, "d")]]),
            0,
            false,
        )],
    ] {
        let md = body_of(list);
        assert!(!md.contains("```"), "{md}");
        assert!(md.contains("a   b"), "{md}");
        assert!(md.contains("c   d"), "{md}");
    }
    // The same two blocks as rows on one grid are one fence.
    let md = body_of(vec![on_grid(a(), 0, false), on_grid(c(), 0, true)]);
    assert!(
        md.contains("\n```text\na         b\nc         d\n```\n"),
        "{md}"
    );
}

#[test]
fn spatial_fence_names_links_and_references_by_line_and_outgrows_backticks() {
    // A fence shows no link: the targets and references of a run are written right after
    // it, by line of the fence. The text is verbatim, the fence longer than its backticks.
    let span = |start, end, link: Option<u32>, note: Option<&str>| rezzer_model::SpatialSpan {
        start,
        end,
        link,
        footnote: note.map(str::to_string),
        ..rezzer_model::SpatialSpan::default()
    };
    let piece = |col, text: &str, spans| rezzer_model::SpatialPiece {
        col,
        text: text.into(),
        spans,
    };
    let mut first = true;
    let mut block = |pieces, links: &[&str]| Block::Spatial {
        lines: vec![rezzer_model::SpatialLine { pieces }],
        links: links.iter().map(|l| (*l).to_string()).collect(),
        grid: Some(rezzer_model::SpatialGrid {
            col: 0,
            joins: !std::mem::take(&mut first),
        }),
        anchor: None,
    };
    let md = body_of(vec![
        block(
            vec![
                piece(0, "Name1", vec![span(4, 5, None, Some("p1-1"))]),
                piece(10, "*a* ``` b", Vec::new()),
            ],
            &[],
        ),
        block(
            vec![
                piece(0, "www.x.de", vec![span(0, 8, Some(0), None)]),
                piece(10, "y", vec![span(0, 1, Some(1), None)]),
            ],
            &["http://www.x.de/", "https://y.org/"],
        ),
        block(
            vec![
                piece(0, "x.de", vec![span(0, 4, Some(0), None)]),
                piece(10, "z", Vec::new()),
            ],
            &["http://www.x.de/"],
        ),
    ]);
    assert!(
        md.contains(
            "\n````text\nName1     *a* ``` b\nwww.x.de  y\nx.de      z\n````\n\n\
             Links: [lines 2 and 3](http://www.x.de/), [line 2](https://y.org/). Footnote \
             references: line 1[^p1-1].\n"
        ),
        "{md}"
    );
}

#[test]
fn spatial_fence_keeps_text_at_overlaps_and_huge_columns() {
    // A piece that starts before the end of the one before it, or at a column too far to
    // pad, gets one space: no text is lost, only the alignment. Columns count characters.
    let md = body_of(vec![
        on_grid(spatial(&[&[(2, "Größe"), (10, "Preis")]]), 3, false),
        on_grid(
            spatial(&[&[(2, "Maß"), (10, "1,00"), (11, "x"), (u32::MAX, "late")]]),
            3,
            true,
        ),
    ]);
    assert!(
        md.contains("\n```text\nGröße   Preis\nMaß     1,00 x late\n```\n"),
        "{md}"
    );
}

#[test]
fn a_picture_in_a_table_cell_is_written_in_its_cell_with_its_codes() {
    // A picture in a table cell stands after the cell's text, with the
    // same words as a media block; the codes read from it stand in the cell too, at its first
    // place only.
    let mut d = doc();
    d.assets = vec![Asset {
        id: "page-1-pic-1".into(),
        path: Some("assets/page-1-pic-1.png".into()),
        sha256: "ff".into(),
        mime: "image/png".into(),
        caption: None,
        alt: Some("small picture".into()),
        needs_vision: false,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }];
    let cell = |text: &str, media: bool| {
        let mut c = rezzer_model::Cell::new(vec![Inline::plain(text)]);
        if media {
            c.media.push(rezzer_model::CellMedia {
                asset: "page-1-pic-1".into(),
                alt: Some("small picture, box 40, 500 to 88, 548".into()),
            });
        }
        c
    };
    d.body = vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![
            vec![cell("Artikel", false), cell("Preis", false)],
            vec![cell("Kaffeebecher", true), cell("12,50", false)],
            vec![cell("Teekanne", true), cell("34,56", false)],
        ],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "| Kaffeebecher ![small picture, box 40, 500 to 88, 548](assets/page-1-pic-1.png) | 12,50 |"
        ),
        "{md}"
    );
    assert!(!md.contains("Code 128"), "{md}");
    d.assets[0].codes = vec![rezzer_model::Barcode {
        symbology: "Code 128".into(),
        text: Some("0000000001".into()),
        base64: None,
        bytes: 10,
        bounds: None,
        place: None,
    }];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(md.matches("Code 128: 0000000001").count(), 1, "{md}");
    let row = md
        .lines()
        .find(|l| l.contains("Kaffeebecher"))
        .unwrap_or("");
    assert!(row.contains("Code 128: 0000000001"), "{md}");
}

fn ordered(start: Option<u32>, words: &[&str]) -> Block {
    Block::List {
        ordered: true,
        start,
        items: words.iter().map(|w| vec![para(w)]).collect(),
        anchor: None,
    }
}

/// The lists a CommonMark parse finds in `md`, in document order: the start number (`None`
/// for a bullet list), the nesting depth and the plain text of each item.
fn parsed_lists(md: &str) -> Vec<(Option<u64>, usize, Vec<String>)> {
    let mut found: Vec<(Option<u64>, usize, Vec<String>)> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for event in Parser::new_ext(after_frontmatter(md), Options::empty()) {
        match event {
            Event::Start(Tag::List(start)) => {
                open.push(found.len());
                found.push((start, open.len() - 1, Vec::new()));
            }
            Event::End(TagEnd::List(_)) => {
                open.pop();
            }
            Event::Start(Tag::Item) => {
                if let Some(&k) = open.last() {
                    found[k].2.push(String::new());
                }
            }
            Event::Text(t) => {
                if let Some(&k) = open.last()
                    && let Some(item) = found[k].2.last_mut()
                {
                    item.push_str(&t);
                }
            }
            _ => {}
        }
    }
    found
}

#[test]
fn an_ordered_list_prints_its_start() {
    let md = body_of(vec![ordered(Some(16), &["Alpha", "Beta"])]);
    assert!(md.contains("\n16. Alpha\n17. Beta\n"), "{md}");
    assert_eq!(
        parsed_lists(&md),
        vec![(Some(16), 0, vec!["Alpha".into(), "Beta".into()])]
    );
    // A start of one, or none, prints as before.
    let md = body_of(vec![ordered(Some(1), &["Alpha"]), para("Gamma")]);
    assert!(md.contains("\n1. Alpha\n"), "{md}");
    let md = body_of(vec![ordered(None, &["Alpha"])]);
    assert!(md.contains("\n1. Alpha\n"), "{md}");
}

#[test]
fn a_list_not_starting_at_one_after_a_paragraph_has_a_blank_line_before_it() {
    // CommonMark lets only a list that starts at 1 break into a paragraph; any other start
    // would join the paragraph as text.
    let md = body_of(vec![para("Lead"), ordered(Some(16), &["Alpha"])]);
    assert!(md.contains("\nLead\n\n16. Alpha\n"), "{md}");
    assert_eq!(parsed_lists(&md), vec![(Some(16), 0, vec!["Alpha".into()])]);
    // Inside an item, where a paragraph and a list join tightly.
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![para("Lead"), ordered(Some(16), &["Alpha"])]],
        anchor: None,
    }]);
    assert!(md.contains("\n- Lead\n\n  16. Alpha\n"), "{md}");
    assert_eq!(
        parsed_lists(&md),
        vec![
            (None, 0, vec!["Lead".into()]),
            (Some(16), 1, vec!["Alpha".into()])
        ]
    );
    // A list that starts at 1 still joins tightly.
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![para("Lead"), ordered(None, &["Alpha"])]],
        anchor: None,
    }]);
    assert!(md.contains("\n- Lead\n  1. Alpha\n"), "{md}");
}

#[test]
fn a_nested_list_not_starting_at_one_is_apart_from_the_item_line() {
    // The lead line of a task item.
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![
            Block::Task {
                state: TaskState::Open,
                inlines: vec![txt("Lead")],
                anchor: None,
            },
            ordered(Some(16), &["Alpha"]),
        ]],
        anchor: None,
    }]);
    assert!(md.contains("\n- [ ] Lead\n\n  16. Alpha\n"), "{md}");
    let lists = parsed_lists(&md);
    assert_eq!(lists.len(), 2, "{md}");
    assert_eq!(lists[1], (Some(16), 1, vec!["Alpha".into()]), "{md}");
    // A task item without text: its check box is paragraph text to plain CommonMark, so the
    // late list needs the blank line there too.
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![vec![
            Block::Task {
                state: TaskState::Open,
                inlines: vec![],
                anchor: None,
            },
            ordered(Some(16), &["Alpha"]),
        ]],
        anchor: None,
    }]);
    let lists = parsed_lists(&md);
    assert_eq!(lists.len(), 2, "{md}");
    assert_eq!(lists[1], (Some(16), 1, vec!["Alpha".into()]), "{md}");
    // The lead line of an ordered item that itself starts late.
    let md = body_of(vec![Block::List {
        ordered: true,
        start: Some(7),
        items: vec![vec![para("Lead"), ordered(Some(3), &["Alpha"])]],
        anchor: None,
    }]);
    assert_eq!(
        parsed_lists(&md),
        vec![
            (Some(7), 0, vec!["Lead".into()]),
            (Some(3), 1, vec!["Alpha".into()])
        ],
        "{md}"
    );
}

#[test]
fn a_list_starting_at_zero_prints_zero() {
    let md = body_of(vec![ordered(Some(0), &["Alpha", "Beta"])]);
    assert!(md.contains("\n0. Alpha\n1. Beta\n"), "{md}");
    assert_eq!(
        parsed_lists(&md),
        vec![(Some(0), 0, vec!["Alpha".into(), "Beta".into()])]
    );
}

/// The start of every list the workspace Markdown reader finds in `md`, in document order.
fn read_back_starts(md: &str) -> Vec<Option<u32>> {
    use rezzer_model::{Bytes, ReadOptions, Reader, Source};
    fn walk(blocks: &[Block], out: &mut Vec<Option<u32>>) {
        for b in blocks {
            match b {
                Block::List { start, items, .. } => {
                    out.push(*start);
                    for item in items {
                        walk(item, out);
                    }
                }
                Block::Section { blocks, .. } => walk(blocks, out),
                _ => {}
            }
        }
    }
    let src = Source {
        path: None,
        name: "note.md".into(),
        mime: None,
        bytes: Bytes::Owned(std::sync::Arc::new(md.as_bytes().to_vec())),
        sha256: "00".repeat(32),
        size: md.len() as u64,
        format: FormatId::Markdown,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "md".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    let doc = rezzer_read_markdown::MarkdownReader
        .read(
            &src,
            &ReadOptions::default(),
            &rezzer_limits::Budget::new(rezzer_limits::Limits::default()),
        )
        .document;
    let mut out = Vec::new();
    walk(&doc.body, &mut out);
    out
}

#[test]
fn three_adjacent_lists_keep_their_starts() {
    // CommonMark joins two adjacent lists with the same delimiter and drops the start of the
    // second, so adjacent lists alternate `.` and `)`.
    let three = vec![
        ordered(Some(16), &["Alpha"]),
        ordered(Some(20), &["Beta", "Gamma"]),
        ordered(Some(23), &["Delta"]),
    ];
    let md = body_of(three.clone());
    assert!(
        md.contains("\n16. Alpha\n\n20) Beta\n21) Gamma\n\n23. Delta\n"),
        "{md}"
    );
    assert_eq!(
        read_back_starts(&md),
        vec![Some(16), Some(20), Some(23)],
        "{md}"
    );
    // The same three inside an item, where they join tightly.
    let mut item = vec![para("Lead")];
    item.extend(three);
    let md = body_of(vec![Block::List {
        ordered: false,
        start: None,
        items: vec![item],
        anchor: None,
    }]);
    assert_eq!(
        read_back_starts(&md),
        vec![None, Some(16), Some(20), Some(23)],
        "{md}"
    );
}

#[test]
fn a_list_whose_last_number_passes_nine_digits_keeps_every_number() {
    // CommonMark reads at most nine digits as a list number: such a list is written as a
    // bullet list with each item's number as its first text. The number is escaped like any
    // text at the start of a line, so a number of nine digits opens no list inside the item.
    let md = body_of(vec![ordered(Some(999_999_999), &["Alpha", "Beta"])]);
    assert!(
        md.contains("\n- 999999999\\. Alpha\n- 1000000000\\. Beta\n"),
        "{md}"
    );
    assert_eq!(
        parsed_lists(&md),
        vec![(
            None,
            0,
            vec!["999999999. Alpha".into(), "1000000000. Beta".into()]
        )],
        "{md}"
    );
    // The limit both ways: a last number of nine digits keeps the list numbers.
    let md = body_of(vec![ordered(Some(999_999_998), &["Alpha", "Beta"])]);
    assert!(md.contains("\n999999998. Alpha\n999999999. Beta\n"), "{md}");
    assert_eq!(
        parsed_lists(&md),
        vec![(Some(999_999_998), 0, vec!["Alpha".into(), "Beta".into()])]
    );
    // A start of ten digits.
    let md = body_of(vec![ordered(Some(u32::MAX), &["Alpha"])]);
    assert_eq!(
        parsed_lists(&md),
        vec![(None, 0, vec!["4294967295. Alpha".into()])],
        "{md}"
    );
    // Written as bullets, it alternates with a bullet list after it.
    let md = body_of(vec![
        ordered(Some(999_999_999), &["Alpha", "Beta"]),
        Block::List {
            ordered: false,
            start: None,
            items: vec![vec![para("Gamma")]],
            anchor: None,
        },
    ]);
    assert_eq!(parsed_lists(&md).len(), 2, "{md}");
    // An item that does not start with a paragraph keeps its number on a line of its own.
    let md = body_of(vec![Block::List {
        ordered: true,
        start: Some(1_000_000_000),
        items: vec![vec![Block::Code {
            lang: None,
            text: "zorp".into(),
            anchor: None,
        }]],
        anchor: None,
    }]);
    let lists = parsed_lists(&md);
    assert_eq!(lists.len(), 1, "{md}");
    assert!(lists[0].2[0].starts_with("1000000000.zorp"), "{md}");
}

/// A refused grid kept as laid out, aligned, as the PDF reader writes it: one block a line,
/// each after the first a further row of the one before on the page grid. The run prints as
/// one fenced block: a header cell of three lines stands in one column of characters, the
/// cell beside it in another, and each value under its title.
#[test]
fn a_kept_grid_prints_aligned() {
    let lines: [&[(u32, &str)]; 4] = [
        &[(0, "(5) Mark if kept"), (24, "Plim"), (36, "Total")],
        &[(0, "with you over"), (24, "Kind")],
        &[(0, "most of the plorn")],
        &[(2, "Aye"), (24, "12,50"), (36, "3,00")],
    ];
    let blocks: Vec<Block> = lines
        .iter()
        .enumerate()
        .map(|(k, l)| on_grid(spatial(&[l]), 4, k > 0))
        .collect();
    let md = body_of(blocks);
    let fences: Vec<&str> = md.split("```").collect();
    assert_eq!(fences.len(), 3, "one fence:\n{md}");
    let fence: Vec<&str> = fences[1]
        .lines()
        .filter(|l| !l.trim().is_empty() && *l != "text")
        .collect();
    assert_eq!(fence.len(), 4, "{md}");
    let col = |line: &str, word: &str| {
        line.find(word)
            .map(|b| line[..b].chars().count())
            .unwrap_or_else(|| panic!("{word} in {line:?}:\n{md}"))
    };
    assert_eq!(col(fence[0], "(5) Mark"), col(fence[1], "with you"));
    assert_eq!(col(fence[1], "with you"), col(fence[2], "most of"));
    assert_eq!(col(fence[0], "Plim"), col(fence[1], "Kind"));
    assert_eq!(col(fence[0], "Plim"), col(fence[3], "12,50"));
    assert_eq!(col(fence[0], "Total"), col(fence[3], "3,00"));
    assert_eq!(col(fence[3], "Aye"), col(fence[0], "(5) Mark") + 2);
}

/// The body of a document of `blocks`, as rendered.
fn render_body(blocks: Vec<Block>) -> String {
    let mut doc = Document::new(source());
    doc.body = blocks;
    let md = render(&doc, Completeness::Complete, &opts());
    let (_, body) = md.split_once("\n---\n\n").expect("frontmatter");
    body.to_string()
}

/// A check box is written as a task is, `[x]`, `[ ]` or `[?]`, never escaped; a paragraph that
/// starts with one is a task of a task list, one with a box later in it stays a paragraph.
#[test]
fn a_check_box_is_written_with_its_state() {
    let body = render_body(vec![
        Block::paragraph(vec![
            Inline::check_box(rezzer_model::Mark::Checked),
            Inline::plain(" Wexa"),
        ]),
        Block::paragraph(vec![
            Inline::plain("Plan "),
            Inline::check_box(rezzer_model::Mark::Unchecked),
            Inline::plain(" Vorn "),
            Inline::check_box(rezzer_model::Mark::Unsure),
            Inline::plain(" Tarn"),
        ]),
    ]);
    assert!(body.contains("- [x] Wexa\n"), "{body}");
    assert!(body.contains("\nPlan [ ] Vorn [?] Tarn\n"), "{body}");
    // A box after its label, the label run without a space at its end: one space between.
    let body = render_body(vec![Block::paragraph(vec![
        Inline::plain("Wexa"),
        Inline::check_box(rezzer_model::Mark::Checked),
    ])]);
    assert!(body.contains("Wexa [x]"), "{body}");
}

/// A check box in a line kept as laid out is a span without text: it is written where it
/// stands, a space before the text after it.
#[test]
fn a_check_box_in_a_line_kept_as_laid_out_is_written_where_it_stands() {
    let span = |at: u32, m| rezzer_model::SpatialSpan {
        start: at,
        end: at,
        mark: Some(m),
        ..rezzer_model::SpatialSpan::default()
    };
    let body = render_body(vec![Block::Spatial {
        lines: vec![rezzer_model::SpatialLine {
            pieces: vec![
                rezzer_model::SpatialPiece {
                    col: 0,
                    text: "Wexa".into(),
                    spans: vec![span(0, rezzer_model::Mark::Unchecked)],
                },
                rezzer_model::SpatialPiece {
                    col: 20,
                    text: String::new(),
                    spans: vec![span(0, rezzer_model::Mark::Checked)],
                },
            ],
        }],
        links: Vec::new(),
        grid: None,
        anchor: None,
    }]);
    assert!(body.contains("[ ] Wexa   [x]"), "{body}");
}

/// A run without a check box writes no `mark` key: the JSON of a document without boxes is
/// as before.
#[test]
fn a_run_without_a_check_box_has_no_mark_in_its_json() {
    let json = serde_json::to_string(&Inline::plain("Wexa")).expect("json");
    assert_eq!(json, r#"{"type":"text","text":"Wexa"}"#);
    let json = serde_json::to_string(&Inline::check_box(rezzer_model::Mark::Unsure)).expect("json");
    assert_eq!(json, r#"{"type":"text","text":"","mark":"unsure"}"#);
}

/// A paragraph with several boxes, or a box without text after it, is no task: only one box
/// at the start of a paragraph makes it the task of its label.
#[test]
fn only_one_box_with_its_label_makes_a_task() {
    let body = render_body(vec![
        Block::paragraph(vec![
            Inline::check_box(rezzer_model::Mark::Unchecked),
            Inline::plain(" Wexa "),
            Inline::check_box(rezzer_model::Mark::Checked),
            Inline::plain(" Vorn"),
        ]),
        Block::paragraph(vec![
            Inline::check_box(rezzer_model::Mark::Unsure),
            Inline::check_box(rezzer_model::Mark::Unchecked),
        ]),
        Block::paragraph(vec![Inline::check_box(rezzer_model::Mark::Unchecked)]),
    ]);
    assert!(body.contains("\n[ ] Wexa [x] Vorn\n"), "{body}");
    assert!(!body.contains("- ["), "{body}");
    assert!(!body.contains("* ["), "{body}");
}

/// A box without a label says so in the JSON of its run; one with a label writes no key.
#[test]
fn a_box_without_a_label_says_so_in_its_json() {
    let json = serde_json::to_string(&Inline::check_box_without_label(
        rezzer_model::Mark::Checked,
    ))
    .expect("json");
    assert_eq!(
        json,
        r#"{"type":"text","text":"","mark":"checked","no_label":true}"#
    );
}

fn unit_opts() -> RenderOptions {
    RenderOptions {
        unit: Some(UnitMeta {
            address: "docs/specs/pump.pdf".into(),
            parent_address: "docs/specs".into(),
            leaf: "pump.pdf".into(),
            resource: Some("/src/a.zip#specs/pump.pdf".into()),
            container: Some("/src/a.zip".into()),
            member_path: Some("specs/pump.pdf".into()),
            name_encoding: None,
            member_of: Some(Link {
                title: "specs".into(),
                href: "_overview.md".into(),
            }),
        }),
        ..opts()
    }
}

fn key_positions(md: &str, keys: &[&str]) -> Vec<usize> {
    let front = md.split("\n---\n").next().unwrap();
    keys.iter()
        .map(|k| {
            front
                .lines()
                .position(|l| l.starts_with(&format!("{k}:")))
                .unwrap_or_else(|| panic!("key {k} missing"))
        })
        .collect()
}

#[test]
fn unit_keys_follow_the_losses_and_member_of_closes_the_document() {
    let md = render(&doc(), Completeness::Complete, &unit_opts());
    assert!(md.contains("resource: \"/src/a.zip#specs/pump.pdf\"\n"));
    assert!(md.contains("address: \"docs/specs/pump.pdf\"\n"));
    assert!(md.contains("parent_address: \"docs/specs\"\n"));
    assert!(md.contains("container: \"/src/a.zip\"\n"));
    assert!(md.contains("container_member: \"specs/pump.pdf\"\n"));
    let pos = key_positions(
        &md,
        &[
            "losses",
            "address",
            "parent_address",
            "container",
            "container_member",
        ],
    );
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
    assert!(md.ends_with("## Relations\n\n- member_of [specs](_overview.md)\n"));
}

#[test]
fn a_member_name_read_in_another_encoding_says_so_after_container_member() {
    let mut o = unit_opts();
    o.unit.as_mut().unwrap().name_encoding = Some("cp437".into());
    let md = render(&doc(), Completeness::Complete, &o);
    assert!(
        md.contains("container_member: \"specs/pump.pdf\"\nname_encoding: \"cp437\"\n"),
        "{md}"
    );
    assert!(!render(&doc(), Completeness::Complete, &unit_opts()).contains("name_encoding"));
}

#[test]
fn unit_without_optional_keys_and_without_unit() {
    let mut o = unit_opts();
    let u = o.unit.as_mut().unwrap();
    u.resource = None;
    u.container = None;
    u.member_path = None;
    u.member_of = None;
    let md = render(&doc(), Completeness::Complete, &o);
    assert!(md.contains("resource: \"/data/report.md\"\n"));
    assert!(md.contains("address: \"docs/specs/pump.pdf\"\n"));
    assert!(!md.contains("container"));
    assert!(!md.contains("member_of"));
    assert!(!md.contains("## Relations"));
    let plain = render(&doc(), Completeness::Complete, &opts());
    assert!(!plain.contains("address:") && !plain.contains("member_of"));
}

#[test]
fn member_of_title_is_escaped() {
    let mut o = unit_opts();
    o.unit.as_mut().unwrap().member_of = Some(Link {
        title: "a [b] *c*".into(),
        href: "x y/_overview.md".into(),
    });
    let md = render(&doc(), Completeness::Complete, &o);
    assert!(
        md.ends_with("- member_of [a \\[b\\] \\*c\\*](<x y/_overview.md>)\n"),
        "{md}"
    );
}

#[test]
fn a_part_carries_no_member_of() {
    let mut o = unit_opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 1,
        count: 2,
        location: "pages 1 to 2".into(),
        title: "Report: A".into(),
    });
    let md = render(&doc(), Completeness::Complete, &o);
    assert!(!md.contains("member_of"));
    assert!(!md.contains("## Relations"));
    assert!(md.contains("address: \"docs/specs/pump.pdf\"\n"));
}

#[test]
fn source_date_is_public_and_unchanged() {
    let mut d = doc();
    d.properties.created = Some(Value::Date {
        value: "2024-02-29".into(),
    });
    assert_eq!(source_date(&d), Some(("2024-02-29", "explicit")));
    let d2 = doc();
    assert_eq!(source_date(&d2), Some(("2026-01-05", "inferred")));
}

#[test]
fn unit_keys_follow_the_part_keys_when_a_part_is_set() {
    let mut o = unit_opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 1,
        count: 2,
        location: "pages 1 to 2".into(),
        title: "Report: A".into(),
    });
    let md = render(&doc(), Completeness::Complete, &o);
    let pos = key_positions(
        &md,
        &["parts", "part", "location", "address", "parent_address"],
    );
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
}

#[test]
fn hostile_unit_values_stay_quoted_and_the_relation_stays_one_line() {
    let hostile = "a\"b\nc\\d";
    let mut o = unit_opts();
    let u = o.unit.as_mut().unwrap();
    u.address = hostile.into();
    u.container = Some(hostile.into());
    u.member_path = Some(hostile.into());
    u.member_of = Some(Link {
        title: "x]]y|z\nw".into(),
        href: "h]]|\n.md".into(),
    });
    let md = render(&doc(), Completeness::Complete, &o);
    for key in ["address", "container", "container_member"] {
        assert!(
            md.contains(&format!("{key}: \"a\\\"b\\nc\\\\d\"\n")),
            "{key}: {md}"
        );
    }
    let line = md.lines().last().unwrap();
    assert!(line.starts_with("- member_of ["), "{line}");
    assert_eq!(line, "- member_of [x\\]\\]y\\|z w](h%5D%5D%7C%0A.md)");
    assert!(md.ends_with(".md)\n"));
}

#[test]
fn a_relations_heading_from_the_source_stays_content() {
    let mut d = doc();
    d.body = vec![
        Block::Heading {
            level: 2,
            inlines: vec![txt("Relations")],
            anchor: None,
        },
        para("own text of the source"),
    ];
    let md = render(&d, Completeness::Complete, &unit_opts());
    assert_eq!(md.matches("## Relations").count(), 2, "{md}");
    let own = md
        .rfind("\n## Relations\n\n- member_of")
        .expect("own section");
    assert!(md.find("own text of the source").unwrap() < own);
    assert_eq!(md.matches("- member_of").count(), 1);
}

// ---------------------------------------------------------------------------------------
// Mail documents: the mail keys, the mail tags, the wikilink relations and the quote cite.

const MAIL_K1: &str = "0123456789abcdef01234567";
const MAIL_K2: &str = "89abcdef0123456789abcdef";
const MAIL_A1: &str = "fedcba9876543210fedcba98";

fn addr(
    name: Option<&str>,
    address: Option<&str>,
    group: Option<&str>,
) -> rezzer_model::MailAddress {
    rezzer_model::MailAddress {
        name: name.map(Into::into),
        address: address.map(Into::into),
        group: group.map(Into::into),
    }
}

fn mail_ref(id: &str, key: &str) -> rezzer_model::MailRef {
    rezzer_model::MailRef {
        id: id.into(),
        key: key.into(),
    }
}

/// A mail with every field the frontmatter writes.
fn full_mail() -> rezzer_model::MailFacts {
    rezzer_model::MailFacts {
        id: Some("a1@example.com".into()),
        key: MAIL_K2.into(),
        id_from: Some("content".into()),
        thread: MAIL_K1.into(),
        date: Some("2026-12-05T10:00:00+01:00".into()),
        date_written: Some("Sat, 5 Dec 2026 10:00:00 +0100".into()),
        subject: Some("Pump test".into()),
        from: vec![addr(Some("Mary Smith"), Some("mary@example.net"), None)],
        to: vec![addr(None, Some("bob@example.net"), None)],
        cc: vec![addr(Some("Ann"), Some("ann@example.net"), Some("Team"))],
        bcc: vec![addr(None, Some("carl@example.net"), None)],
        reply_to: vec![addr(None, Some("list@example.net"), None)],
        folders: vec!["INBOX".into(), "Work/2020".into()],
        account: Some("0A1B2C3D-0000-4000-8000-00000000000A".into()),
        direction: Some("received".into()),
        labels: vec!["work".into()],
        source_format: "mbox".into(),
        resource: Some("/mail/Work.mbox#42".into()),
        in_reply_to: vec![mail_ref("orig@example.com", MAIL_K1)],
        references: vec![
            mail_ref("root@example.com", MAIL_K1),
            mail_ref("orig@example.com", MAIL_K1),
        ],
        attachments: vec![
            rezzer_model::MailAttachment {
                name: Some("a.pdf".into()),
                mime: "application/pdf".into(),
                size: 12,
                sha256: "00".into(),
                key: MAIL_A1.into(),
                part: "2".into(),
                inline: false,
            },
            rezzer_model::MailAttachment {
                name: None,
                mime: "image/png".into(),
                size: 7,
                sha256: "11".into(),
                key: MAIL_A1.into(),
                part: "3".into(),
                inline: true,
            },
        ],
        forwards: Vec::new(),
        copies: Some(rezzer_model::MailCopies {
            count: 2,
            differ: true,
        }),
    }
}

fn mail_doc(mail: rezzer_model::MailFacts) -> Document {
    let mut d = doc();
    d.source.format = FormatId::Mbox;
    d.facets.mail = Some(mail);
    d
}

fn link(kind: &str, target: &str) -> rezzer_model::DocLink {
    rezzer_model::DocLink {
        kind: kind.into(),
        target: target.into(),
    }
}

/// The scalars of a frontmatter, in order, as a YAML parser reads them.
fn yaml_scalars(md: &str) -> Vec<String> {
    let mut scalars = Vec::new();
    for item in saphyr_parser::Parser::new_from_str(frontmatter_of(md)) {
        let (event, _) = item.expect("valid yaml");
        if let saphyr_parser::Event::Scalar(value, ..) = event {
            scalars.push(value.into_owned());
        }
    }
    scalars
}

#[test]
fn mail_keys_follow_the_unit_keys_in_order() {
    let mut d = mail_doc(full_mail());
    d.facets.attachment = Some(rezzer_model::AttachmentFacts {
        sha256: "ab".into(),
        names: vec!["a.pdf".into()],
    });
    d.properties.facts.pages = Some(1);
    let md = render(&d, Completeness::Complete, &unit_opts());
    let pos = key_positions(
        &md,
        &[
            "losses",
            "address",
            "parent_address",
            "container",
            "container_member",
            "mail_id",
            "mail_key",
            "mail_thread",
            "mail_id_from",
            "mail_date",
            "mail_from",
            "mail_to",
            "mail_cc",
            "mail_bcc",
            "mail_reply_to",
            "mail_folders",
            "mail_account",
            "mail_in_reply_to",
            "mail_references",
            "mail_attachments",
            "mail_copies",
            "mail_copies_differ",
            "attachment_names",
            "pages",
        ],
    );
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}\n{md}");
    let expected = format!(
        "mail_id: \"a1@example.com\"\n\
         mail_key: \"{MAIL_K2}\"\n\
         mail_thread: \"{MAIL_K1}\"\n\
         mail_id_from: \"content\"\n\
         mail_date: \"2026-12-05T10:00:00+01:00\"\n\
         mail_from: [\"Mary Smith <mary@example.net>\"]\n\
         mail_to: [\"bob@example.net\"]\n\
         mail_cc: [\"Team: Ann <ann@example.net>\"]\n\
         mail_bcc: [\"carl@example.net\"]\n\
         mail_reply_to: [\"list@example.net\"]\n\
         mail_folders: [\"INBOX\", \"Work/2020\"]\n\
         mail_account: \"0A1B2C3D-0000-4000-8000-00000000000A\"\n\
         mail_in_reply_to: [\"orig@example.com\"]\n\
         mail_references: [\"root@example.com\", \"orig@example.com\"]\n\
         mail_attachments:\n  \
         - {{ name: \"a.pdf\", type: \"application/pdf\", size: 12, link: \"attachment/{MAIL_A1}\" }}\n  \
         - {{ type: \"image/png\", size: 7, link: \"attachment/{MAIL_A1}\" }}\n\
         mail_copies: 2\n\
         mail_copies_differ: true\n\
         attachment_names: [\"a.pdf\"]\n\
         pages: 1\n"
    );
    assert!(md.contains(&expected), "{md}");
    // The place inside the mailbox is the resource; the date as written is left out when
    // the date was read.
    assert!(md.contains("resource: \"/mail/Work.mbox#42\"\n"), "{md}");
    assert!(!md.contains("mail_date_written"), "{md}");
    // The folders are the mailbox paths, as the model holds them, and nothing else.
    let scalars = yaml_scalars(&md);
    let at = scalars.iter().position(|s| s == "mail_folders").unwrap();
    assert_eq!(
        scalars[at + 1..at + 5],
        [
            "INBOX",
            "Work/2020",
            "mail_account",
            "0A1B2C3D-0000-4000-8000-00000000000A"
        ]
    );

    // A date that did not parse: the date as written, under its own key, at the same place.
    let mut m = full_mail();
    m.date = None;
    m.id_from = None;
    m.copies = None;
    let md = render(&mail_doc(m), Completeness::Complete, &opts());
    assert!(
        md.contains(&format!(
            "mail_thread: \"{MAIL_K1}\"\nmail_date_written: \"Sat, 5 Dec 2026 10:00:00 +0100\"\nmail_from:"
        )),
        "{md}"
    );
    assert!(
        !md.contains("mail_id_from") && !md.contains("mail_copies"),
        "{md}"
    );
    // Without a mail, none of it.
    let plain = render(&doc(), Completeness::Complete, &unit_opts());
    assert!(
        !plain.contains("mail_") && !plain.contains("attachment_names"),
        "{plain}"
    );
}

#[test]
fn mail_address_forms() {
    let mut m = rezzer_model::MailFacts {
        key: MAIL_K1.into(),
        ..Default::default()
    };
    m.to = vec![
        addr(Some("Mary Smith"), Some("mary@example.net"), None),
        // A blank display name is no name.
        addr(Some("  "), Some("bob@example.net"), None),
        // An item that is not an address: the item as written, never `Name <...>`.
        addr(Some("not an <address"), None, None),
        addr(Some("Ann"), Some("ann@example.net"), Some("Team")),
        // An item in a group with no name: no group part.
        addr(None, Some("carl@example.net"), None),
        // An empty group: one entry with only the group.
        addr(None, None, Some("Empty")),
        // An unread item in a group.
        addr(Some("???"), None, Some("Team")),
    ];
    let md = render(&mail_doc(m), Completeness::Complete, &opts());
    assert!(
        md.contains(
            "mail_to: [\"Mary Smith <mary@example.net>\", \"bob@example.net\", \
             \"not an <address\", \"Team: Ann <ann@example.net>\", \"carl@example.net\", \
             \"Empty:\", \"Team: ???\"]\n"
        ),
        "{md}"
    );
}

#[test]
fn mail_values_are_quoted_and_escaped() {
    let hostile = "a\"b\nc\u{2028}d\u{2029}e\tf\\g\u{1}h";
    let mut m = full_mail();
    m.id = Some(hostile.into());
    m.date = None;
    m.date_written = Some(hostile.into());
    m.from = vec![addr(Some(hostile), Some("mary@example.net"), None)];
    m.to = vec![addr(Some(hostile), None, None)];
    m.cc = vec![addr(None, None, Some(hostile))];
    m.folders = vec![hostile.into()];
    m.account = Some(hostile.into());
    m.in_reply_to = vec![mail_ref(hostile, MAIL_K1)];
    m.resource = Some(hostile.into());
    m.attachments[0].name = Some(hostile.into());
    m.attachments[0].mime = hostile.into();
    let mut d = mail_doc(m);
    d.facets.attachment = Some(rezzer_model::AttachmentFacts {
        sha256: String::new(),
        names: vec![hostile.into()],
    });
    let md = render(&d, Completeness::Complete, &opts());
    // Every value is one line of the frontmatter.
    assert!(
        frontmatter_of(&md)
            .lines()
            .all(|l| l.contains(':') || l.starts_with("  - ")),
        "{md}"
    );
    let scalars = yaml_scalars(&md);
    let after = |key: &str| {
        let pos = scalars.iter().position(|s| s == key).expect(key);
        scalars[pos + 1].clone()
    };
    for key in [
        "mail_id",
        "mail_date_written",
        "mail_to",
        "mail_folders",
        "mail_account",
        "mail_in_reply_to",
        "resource",
        "attachment_names",
    ] {
        assert_eq!(after(key), hostile, "{key}");
    }
    // The name and the type inside the first flow map of `mail_attachments`.
    let at = scalars
        .iter()
        .position(|s| s == "mail_attachments")
        .unwrap();
    let in_map = |key: &str| {
        let pos = at + scalars[at..].iter().position(|s| s == key).expect(key);
        scalars[pos + 1].clone()
    };
    assert_eq!(in_map("name"), hostile);
    assert_eq!(in_map("type"), hostile);
    assert_eq!(after("mail_from"), format!("{hostile} <mary@example.net>"));
    assert_eq!(after("mail_cc"), format!("{hostile}:"));
    // The size stays a number in the flow map.
    assert_eq!(after("size"), "12");
}

#[test]
fn mail_tags_are_small_sets() {
    let mut m = full_mail();
    m.source_format = "eml".into();
    m.folders = vec![
        "INBOX".into(),
        "Work/2020".into(),
        "Entwürfe".into(),
        // A folder tag Crystalline would not take is left out.
        "Входящие".into(),
    ];
    m.labels = vec!["work".into(), "Big Plans".into()];
    let mut d = mail_doc(m);
    d.source.format = FormatId::Eml;
    // Nothing else of the document makes a tag on a mail: not the kind, the keywords or the
    // file system tags.
    d.properties.facts.signed = Some(true);
    d.properties.keywords = vec!["keyword".into()];
    d.source.file_tags = vec!["red".into()];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains(
            "tags: [\"rezzer\", \"mail\", \"eml\", \"received\", \"folder-inbox\", \
             \"folder-work-2020\", \"folder-entwuerfe\", \"label-work\", \"label-big-plans\"]\n"
        ),
        "{md}"
    );
    // The source format in place of the format: an mbox file's mail says `mbox` once; no
    // thread, sender or subject tag.
    let mut m = full_mail();
    m.direction = Some("sent".into());
    m.folders = Vec::new();
    m.labels = Vec::new();
    let md = render(&mail_doc(m), Completeness::Complete, &opts());
    assert!(
        md.contains("tags: [\"rezzer\", \"mail\", \"mbox\", \"sent\"]\n"),
        "{md}"
    );
    // A document that is not a mail keeps its tags.
    let mut d = doc();
    d.properties.keywords = vec!["keyword".into()];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("tags: [\"rezzer\", \"markdown\", \"keyword\"]\n"),
        "{md}"
    );
}

#[test]
fn relations_are_wikilinks_once_each() {
    let mut d = mail_doc(full_mail());
    d.facets.links = vec![
        link("replies_to", &format!("mail/{MAIL_K1}")),
        link("has_attachment", &format!("attachment/{MAIL_A1}")),
        link("replies_to", &format!("mail/{MAIL_K1}")),
        link("references", &format!("mail/{MAIL_K1}")),
    ];
    let md = render(&d, Completeness::Complete, &unit_opts());
    let expected = format!(
        "\n## Relations\n\n- member_of [specs](_overview.md)\n\
         - replies_to [[mail/{MAIL_K1}]]\n- has_attachment [[attachment/{MAIL_A1}]]\n\
         - references [[mail/{MAIL_K1}]]\n"
    );
    assert!(md.ends_with(&expected), "{md}");
    assert_eq!(md.matches("## Relations").count(), 1);
    // Without a unit the links alone make the section, still `- ` bullets.
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.ends_with(&format!(
            "\n## Relations\n\n- replies_to [[mail/{MAIL_K1}]]\n\
             - has_attachment [[attachment/{MAIL_A1}]]\n- references [[mail/{MAIL_K1}]]\n"
        )),
        "{md}"
    );
    // A part file of the document carries none of them.
    let mut o = opts();
    o.part = Some(rezzer_render::PartMeta {
        index: 1,
        count: 2,
        location: "pages 1 to 2".into(),
        title: "Report: A".into(),
    });
    let md = render(&d, Completeness::Complete, &o);
    assert!(!md.contains("[[") && !md.contains("## Relations"), "{md}");
}

#[test]
fn split_mail_keeps_its_relations_on_the_main_document() {
    let mut d = mail_doc(full_mail());
    d.facets.links = vec![link("replies_to", &format!("mail/{MAIL_K1}"))];
    d.body = (0..40)
        .flat_map(|i| {
            [
                Block::Heading {
                    level: 2,
                    inlines: vec![txt(&format!("Section {i}"))],
                    anchor: None,
                },
                para(&"word ".repeat(80)),
            ]
        })
        .collect();
    let out =
        rezzer_render::render_output(&d, Completeness::Complete, &unit_opts(), 2_500, "m.md", "m");
    assert!(out.parts.len() > 1, "not split");
    assert!(
        out.main.ends_with(&format!(
            "\n## Relations\n\n- member_of [specs](_overview.md)\n- replies_to [[mail/{MAIL_K1}]]\n"
        )),
        "{}",
        out.main
    );
    for part in &out.parts {
        assert!(!part.markdown.contains("replies_to"), "{}", part.markdown);
    }
}

#[test]
fn unsafe_link_targets_are_not_written() {
    let mut m = full_mail();
    // An attachment with a key that is no key gets no link.
    m.attachments.truncate(1);
    m.attachments[0].key = "../x".into();
    let mut d = mail_doc(m);
    d.facets.links = vec![
        link("replies_to", "mail/../x"),
        link("replies_to", "mail/ABCDEF0123456789abcdef01"),
        link("replies_to", "mail/0123"),
        link("replies_to", &format!("note/{MAIL_K1}")),
        link("replies_to", &format!("mail/{MAIL_K1}]]x")),
        link("replies_to", &format!("mail/{MAIL_K1}/x")),
        link("replies_to", "attachment/"),
        link("replies_to", ""),
        // A kind that is no single token gives no relation either.
        link("replies to", &format!("mail/{MAIL_K1}")),
        link("", &format!("mail/{MAIL_K1}")),
        link("\"x\"", &format!("mail/{MAIL_K1}")),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("[["), "{md}");
    assert!(!md.contains("## Relations"), "{md}");
    assert!(
        md.contains(
            "mail_attachments:\n  - { name: \"a.pdf\", type: \"application/pdf\", size: 12 }\n"
        ),
        "{md}"
    );
}

fn cited(cite: Option<&str>, text: &str) -> Block {
    Block::Quote {
        blocks: vec![para(text)],
        cite: cite.map(Into::into),
        kind: None,
        anchor: None,
    }
}

#[test]
fn quote_cite_line_once_per_run() {
    let k1 = format!("mail/{MAIL_K1}");
    let md = body_of(vec![
        para("Reply."),
        cited(Some(&k1), "first"),
        cited(Some(&k1), "second"),
        para("Between."),
        cited(Some(&k1), "third"),
    ]);
    let line = format!("Quoted from [[mail/{MAIL_K1}]]");
    assert_eq!(md.matches(&line).count(), 2, "{md}");
    assert!(
        md.contains(&format!(
            "Reply.\n\n{line}\n\n> first\n\n> second\n\nBetween.\n\n{line}\n\n> third"
        )),
        "{md}"
    );
    // Another cite starts a new run; a quote without a cite has no line.
    let k2 = format!("mail/{MAIL_K2}");
    let md = body_of(vec![
        cited(Some(&k1), "a"),
        cited(Some(&k2), "b"),
        cited(None, "c"),
        cited(Some(&k2), "d"),
    ]);
    assert_eq!(md.matches("Quoted from").count(), 3, "{md}");
    // A cite that is no safe mail link is text, escaped: never a wikilink.
    let md = body_of(vec![
        cited(Some("[[mail/../x]]"), "e"),
        cited(Some(&format!("attachment/{MAIL_A1}")), "f"),
        cited(Some("https://example.com/*a*"), "g"),
    ]);
    assert!(!md.contains("[["), "{md}");
    assert!(
        md.contains("Quoted from \\[\\[mail/../x\\]\\]\n\n> e"),
        "{md}"
    );
    assert!(
        md.contains(&format!("Quoted from attachment/{MAIL_A1}\n\n> f")),
        "{md}"
    );
    assert!(
        md.contains("Quoted from https://example.com/\\*a\\*\n\n> g"),
        "{md}"
    );
}

#[test]
fn attachment_names_key() {
    let mut d = doc();
    d.facets.attachment = Some(rezzer_model::AttachmentFacts {
        sha256: "ab".into(),
        names: vec!["a.pdf".into(), "b \"c\".pdf".into()],
    });
    d.properties.facts.pages = Some(3);
    let md = render(&d, Completeness::Complete, &unit_opts());
    assert!(
        md.contains("attachment_names: [\"a.pdf\", \"b \\\"c\\\".pdf\"]\npages: 3\n"),
        "{md}"
    );
    let pos = key_positions(&md, &["container_member", "attachment_names", "pages"]);
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
    assert!(!render(&doc(), Completeness::Complete, &opts()).contains("attachment_names"));
}

/// A Gmail label the tag form cannot hold (a tag is ASCII letters, digits and `-`) is no tag:
/// it is written under `mail_labels`, after `mail_folders`, so it is not lost without a word.
/// Labels that are tags are not repeated there.
#[test]
fn labels_that_cannot_be_tags_are_listed_under_mail_labels() {
    let mut m = full_mail();
    m.labels = vec!["work".into(), "仕事".into(), "Café".into()];
    let md = render(&mail_doc(m), Completeness::Complete, &unit_opts());
    assert!(md.contains("label-work"), "{md}");
    assert!(md.contains("label-cafe"), "{md}");
    assert!(md.contains("mail_labels: [\"仕事\"]\n"), "{md}");
    let pos = key_positions(&md, &["mail_folders", "mail_labels", "mail_account"]);
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}\n{md}");
    // Only tag labels: no key.
    let md = render(&mail_doc(full_mail()), Completeness::Complete, &unit_opts());
    assert!(!md.contains("mail_labels"), "{md}");
}

#[test]
fn group_column_only_when_a_field_has_a_group() {
    // No field has a group (a PDF form): the columns stay as they were.
    let md = render(&form_document(), Completeness::Complete, &opts());
    assert!(
        md.contains("| Field | Type | Role | Value | Format | Rule | Reads | Flags |\n"),
        "{md}"
    );
    assert!(!md.contains("| Group |"), "{md}");
    // One field has a group (the legend of an HTML fieldset): a Group column after the name,
    // empty for a field without one.
    let mut d = doc();
    let mut mail = form_field("mail", Role::Input, None, &["required"]);
    mail.pages = Vec::new();
    mail.group = Some("Account > Contact".into());
    mail.label = Some("Mail".into());
    let mut q = form_field("q", Role::Input, None, &[]);
    q.role = None;
    q.pages = Vec::new();
    d.facets.fields = vec![mail, q];
    let md = render(&d, Completeness::Complete, &opts());
    let logic = md.split("\n## Logic\n").nth(1).expect("a logic section");
    assert!(
        logic.starts_with(
            "\n### Form\n\n\
             | Field | Group | Type | Role | Value | Format | Rule | Reads | Flags |\n\
             | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n\
             | mail (Mail) | Account > Contact | text | input |  |  |  |  | required |\n\
             | q |  | text |  |  |  |  |  |  |\n"
        ),
        "{logic}"
    );
}

#[test]
fn a_pattern_in_backticks_is_code_in_the_form_table() {
    let mut d = doc();
    let mut a = form_field("a", Role::Input, None, &[]);
    a.format = Some("pattern `[A-Z]{3}`, maximum length 3".into());
    let mut b = form_field("b", Role::Input, None, &[]);
    b.format = Some("pattern `` a|`b ``".into());
    let mut c = form_field("c", Role::Input, None, &[]);
    c.format = Some("accepts *.txt, one ` alone".into());
    d.facets.fields = vec![a, b, c];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("| input |  | pattern `[A-Z]{3}`, maximum length 3 |"),
        "{md}"
    );
    assert!(md.contains("| pattern ``a\\|`b`` |"), "{md}");
    // Text around code is escaped as text; a lone backtick is text.
    assert!(md.contains("| accepts \\*.txt, one \\` alone |"), "{md}");
}

// ---- Page entities in the logic section (C3c) ----

use rezzer_model::{Entity, EntityProperty, Page};

fn eprop(key: &str, value: &str) -> EntityProperty {
    EntityProperty {
        key: key.into(),
        value: value.into(),
        ..EntityProperty::default()
    }
}

fn eref(key: &str, to: u32) -> EntityProperty {
    EntityProperty {
        key: key.into(),
        entity: Some(to),
        ..EntityProperty::default()
    }
}

/// A raw JSON-LD block that tries every way out of a fence: a backtick fence, the end of a
/// script, a comment, a tag and Markdown.
const RAW_BLOCK: &str = "{\"a\": \"x\n```\n# Heading\n</script><!-- c --><b>LIVE</b>\n````";

/// A page with a form field, an article that names its author, the author, a lone thing, a
/// raw JSON-LD block and the entities graph with its one edge.
fn entities_document() -> Document {
    let mut d = doc();
    let mut q = form_field("q", Role::Input, None, &[]);
    q.pages = Vec::new();
    d.facets.fields = vec![q];
    let article = Entity {
        types: vec!["Article".into(), "NewsArticle".into()],
        name: Some("Hallo".into()),
        source: "json-ld".into(),
        properties: vec![
            eprop("name.@language", "de"),
            eprop("datePublished", "2020-01-01"),
            eprop("datePublished.@type", "Date"),
            eref("author", 1),
            eprop("description", "a | b\nc"),
            eprop("description.@language", "de"),
            eprop("description.@type", "rdf:HTML"),
            EntityProperty {
                cut: true,
                ..eprop("articleBody", "# Start of the")
            },
            eprop("url", "https://example.org/a"),
            eprop("wordCount", "120"),
            eprop("inLanguage", "de"),
            eprop("keywords", "x"),
            eprop("keywords.@language", "de"),
        ],
        more_properties: 3,
        ..Entity::default()
    };
    let author = Entity {
        types: vec!["Person".into()],
        type_addresses: vec!["https://schema.org/Person".into()],
        name: Some("Jo *Doe*".into()),
        name_cut: true,
        source: "microdata".into(),
        properties: vec![eprop("url", "https://example.org/jo")],
        ..Entity::default()
    };
    let lone = Entity {
        source: "microdata".into(),
        ..Entity::default()
    };
    d.facets.page = Some(Page {
        entities: vec![article, author, lone],
        json_ld_raw: vec![RAW_BLOCK.into()],
        ..Page::default()
    });
    d.facets.graphs = vec![Graph {
        id: "entities".into(),
        kind: "entity".into(),
        nodes: vec![
            Node {
                id: "e1".into(),
                label: "Article, NewsArticle: Hallo".into(),
                kind: None,
                anchor: None,
            },
            Node {
                id: "e2".into(),
                label: "Person: Jo *Doe*".into(),
                kind: None,
                anchor: None,
            },
            Node {
                id: "e3".into(),
                label: "entity".into(),
                kind: None,
                anchor: None,
            },
        ],
        edges: vec![Edge {
            from: "e1".into(),
            to: "e2".into(),
            kind: "author".into(),
            anchor: None,
        }],
    }];
    d
}

#[test]
fn entities_render_after_the_form() {
    let md = render(&entities_document(), Completeness::Complete, &opts());
    let logic = md.split("\n## Logic\n").nth(1).expect("a logic section");
    let form = logic.find("### Form").expect("the form");
    let entities = logic.find("### Entities").expect("the entities");
    assert!(form < entities, "{logic}");
    assert!(
        logic.contains("| Type | Name | Source | Properties |\n| --- | --- | --- | --- |\n"),
        "{logic}"
    );
    // A typed value and a language stand next to their value and do not count toward the
    // six shown; the name keeps its language.
    assert!(
        logic.contains("| Article, NewsArticle | Hallo (de) | json-ld |"),
        "{logic}"
    );
    assert!(logic.contains("datePublished=2020-01-01 (Date)"), "{logic}");
    assert!(!logic.contains("datePublished.@type"), "{logic}");
    assert!(
        logic.contains("description=a \\| b c (de, rdf:HTML)"),
        "{logic}"
    );
    // A reference names the entity it points to.
    assert!(logic.contains("author=→ Person: Jo \\*Doe\\*"), "{logic}");
    // A cut value and a cut name say they are partial.
    assert!(logic.contains("articleBody=# Start of the..."), "{logic}");
    assert!(
        logic.contains("| Person | Jo \\*Doe\\*... | microdata |"),
        "{logic}"
    );
    // Six shown (author counts), then the rest: two kept beyond six and three counted.
    assert!(logic.contains("wordCount=120<br>and 5 more |"), "{logic}");
    assert!(!logic.contains("inLanguage"), "{logic}");
    assert!(logic.contains("|  |  | microdata |  |"), "{logic}");
    // The graph has an edge: it is drawn once, in the entities part.
    assert_eq!(md.matches("### Graph: entities").count(), 1, "{md}");
    assert!(
        entities < logic.find("### Graph: entities").unwrap(),
        "{logic}"
    );
    // The raw block is data in a fence longer than any backtick run inside.
    assert!(
        logic.contains("\n`````text\n{\"a\": \"x\n```\n# Heading\n</script>"),
        "{logic}"
    );
    assert!(logic.contains("\n````\n`````"), "{logic}");
    let mut in_fence = false;
    for event in Parser::new_ext(&md, Options::all()) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_fence = true,
            Event::End(TagEnd::CodeBlock) => in_fence = false,
            Event::Html(h) | Event::InlineHtml(h) => {
                assert!(
                    in_fence || !h.contains("script") && !h.contains("LIVE"),
                    "{h}"
                )
            }
            Event::Start(Tag::Heading { .. }) => assert!(!in_fence),
            _ => {}
        }
    }
    insta::assert_snapshot!(logic);
}

#[test]
fn entities_without_edges_get_no_graph() {
    let mut d = entities_document();
    d.facets.graphs[0].edges.clear();
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("### Entities"), "{md}");
    assert!(!md.contains("### Graph: entities"), "{md}");
    assert!(!md.contains("```mermaid"), "{md}");
}

#[test]
fn no_entities_no_section() {
    // A page facet without entities or raw blocks: no entities part and no logic section.
    let mut d = doc();
    d.facets.page = Some(Page::default());
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("### Entities"), "{md}");
    assert!(!md.contains("## Logic"), "{md}");
    // Raw blocks alone still show, as data.
    d.facets.page = Some(Page {
        json_ld_raw: vec!["{broken".into()],
        ..Page::default()
    });
    let md = render(&d, Completeness::Complete, &opts());
    let logic = md.split("\n## Logic\n").nth(1).expect("a logic section");
    assert!(logic.contains("### Entities"), "{logic}");
    assert!(logic.contains("```text\n{broken\n```"), "{logic}");
    assert!(!logic.contains("| Type |"), "{logic}");
}

/// Whole-branch review M-7: an attachment without any file name writes no `attachment_names`
/// key; one with a name writes it.
#[test]
fn attachment_names_are_left_out_when_there_are_none() {
    for (names, written) in [(Vec::new(), false), (vec!["a.txt".to_string()], true)] {
        let mut d = mail_doc(full_mail());
        d.facets.mail = None;
        d.facets.attachment = Some(rezzer_model::AttachmentFacts {
            sha256: String::new(),
            names,
        });
        let md = render(&d, Completeness::Complete, &opts());
        assert_eq!(
            frontmatter_of(&md).contains("attachment_names:"),
            written,
            "{md}"
        );
    }
}

// The page keys of a web page (spec 26) and its description.

fn html_page_doc() -> Document {
    let mut s = source();
    s.format = FormatId::Html;
    s.name = "p.html".into();
    s.path = Some("/data/p.html".into());
    s.file_tags = vec!["Red".into()];
    s.downloaded_from = Some("https://example.org/p.html".into());
    let mut d = Document::new(s);
    d.facets.page = Some(rezzer_model::Page {
        source_url: Some(rezzer_model::SourceUrl {
            url: "https://example.com/a?q=\"x\"".into(),
            from: "saved-from comment".into(),
        }),
        canonical: Some("https://example.com/a".into()),
        ..rezzer_model::Page::default()
    });
    d
}

#[test]
fn html_keys_follow_the_source_keys_and_are_quoted() {
    let md = render(&html_page_doc(), Completeness::Complete, &opts());
    assert!(
        md.contains(
            "\ndownloaded_from: \"https://example.org/p.html\"\n\
             file_tags: [\"Red\"]\n\
             source_url: \"https://example.com/a?q=\\\"x\\\"\"\n\
             source_url_from: \"saved-from comment\"\n\
             canonical_url: \"https://example.com/a\"\n\
             format: html\n"
        ),
        "{md}"
    );
    // A one-word record is a plain token.
    let mut d = html_page_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.source_url.as_mut().unwrap().from = "mhtml".into();
    page.canonical = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_url_from: mhtml\nformat: html\n"),
        "{md}"
    );
    assert!(!md.contains("canonical_url"), "{md}");
    // Empty values give no key.
    let mut d = html_page_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.source_url = None;
    page.canonical = Some("  ".into());
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("source_url"), "{md}");
    assert!(!md.contains("canonical_url"), "{md}");
}

#[test]
fn no_page_facet_no_new_keys() {
    let mut d = html_page_doc();
    d.facets.page = None;
    let md = render(&d, Completeness::Complete, &opts());
    for key in ["source_url", "source_url_from", "canonical_url"] {
        assert!(!md.contains(key), "{key}: {md}");
    }
    // An empty page facet gives none either.
    let mut d = html_page_doc();
    d.facets.page = Some(rezzer_model::Page::default());
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        !md.contains("source_url") && !md.contains("canonical_url"),
        "{md}"
    );
}

#[test]
fn save_date_is_inferred_after_own_dates() {
    let saved = |date: &str| {
        let mut d = html_page_doc();
        d.facets.page.as_mut().unwrap().saved = Some(rezzer_model::SavedBy {
            tool: None,
            date: Some(date.into()),
            date_written: None,
        });
        d
    };
    // The save date comes before the file system date.
    let md = render(
        &saved("2025-07-08T09:10:11Z"),
        Completeness::Complete,
        &opts(),
    );
    assert!(
        md.contains("\nsource_date: 2025-07-08\ntemporal_confidence: inferred\n"),
        "{md}"
    );
    // The document's own date comes first.
    let mut d = saved("2025-07-08T09:10:11Z");
    d.properties.modified = Some(Value::Date {
        value: "2024-01-02".into(),
    });
    let md = render(&d, Completeness::Complete, &opts());
    assert!(
        md.contains("\nsource_date: 2024-01-02\ntemporal_confidence: explicit\n"),
        "{md}"
    );
    // A save date that is no calendar date falls back to the file system.
    let md = render(
        &saved("2025-02-30T00:00:00Z"),
        Completeness::Complete,
        &opts(),
    );
    assert!(
        md.contains("\nsource_date: 2026-01-05\ntemporal_confidence: inferred\n"),
        "{md}"
    );
}

fn mark_para(anchor: &str) -> Block {
    Block::Paragraph {
        inlines: vec![Inline::AnchorMark {
            anchor: Anchor(anchor.into()),
        }],
        role: None,
        anchor: None,
    }
}

fn page_field(anchor: &str) -> rezzer_model::FormField {
    rezzer_model::FormField {
        anchor: Anchor(anchor.into()),
        name: anchor.trim_start_matches("field:").into(),
        label: None,
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: None,
        role: None,
        format: None,
        calc_order: None,
        actions: Vec::new(),
        flags: Vec::new(),
        options: Vec::new(),
        pages: Vec::new(),
        group: None,
    }
}

/// A page whose main content has two headings and whose moved chrome has a heading and a
/// search field.
fn chrome_page(main_fields: bool) -> Document {
    let mut d = html_page_doc();
    d.facets.page.as_mut().unwrap().landmarks = vec![rezzer_model::Landmark {
        kind: "outside".into(),
        anchor: Some(Anchor("chrome:outside".into())),
        section: Some(Anchor("h:outside-the-main-content".into())),
        moved: true,
        ..rezzer_model::Landmark::default()
    }];
    d.body = vec![
        heading(1, "Title", None),
        para("Text."),
        heading(2, "More", None),
    ];
    if main_fields {
        d.body.push(mark_para("field:form1/q"));
        d.facets.fields.push(page_field("field:form1/q"));
    }
    d.body.push(Block::Section {
        kind: SectionKind::Other,
        title: Some("Outside the main content".into()),
        anchor: Some(Anchor("h:outside-the-main-content".into())),
        blocks: vec![heading(3, "Menu", None), mark_para("field:form2/s")],
    });
    d.facets.fields.push(page_field("field:form2/s"));
    // A hidden field of the chrome's form has no mark: it goes with its form.
    d.facets.fields.push(page_field("field:form2/token"));
    d
}

#[test]
fn html_description_counts_headings_first_and_main_content_fields() {
    let md = render(&chrome_page(true), Completeness::Complete, &opts());
    assert!(
        md.contains("\ndescription: \"HTML, 42 bytes. 2 headings, 1 form field.\"\n"),
        "{md}"
    );
    assert!(
        md.contains("\ntags: [\"rezzer\", \"html\", \"form\", \"red\"]\n"),
        "{md}"
    );
    // Only chrome fields: no form in the description or the tags.
    let md = render(&chrome_page(false), Completeness::Complete, &opts());
    assert!(
        md.contains("\ndescription: \"HTML, 42 bytes. 2 headings.\"\n"),
        "{md}"
    );
    assert!(
        md.contains("\ntags: [\"rezzer\", \"html\", \"red\"]\n"),
        "{md}"
    );
    // Other formats count no headings.
    let mut d = chrome_page(true);
    d.source.format = FormatId::Markdown;
    d.facets.page = None;
    let md = render(&d, Completeness::Complete, &opts());
    assert!(!md.contains("headings"), "{md}");
}

/// Annotations fold into their value only for JSON-LD: a microdata key that happens to end in
/// `.@type` is a property of its own. An orphan annotation (no value of its key before it) is
/// shown and does not take one of the six places.
#[test]
fn annotations_fold_only_for_json_ld_and_orphans_take_no_place() {
    let entities_md = |e: Entity| {
        let mut d = doc();
        d.facets.page = Some(Page {
            entities: vec![e],
            ..Page::default()
        });
        let md = render(&d, Completeness::Complete, &opts());
        md.split("### Entities").nth(1).unwrap().to_string()
    };
    let md = entities_md(Entity {
        types: vec!["Thing".into()],
        source: "microdata".into(),
        properties: vec![eprop("x", "1"), eprop("x.@type", "Date")],
        ..Entity::default()
    });
    assert!(md.contains("x=1<br>x.@type=Date |"), "{md}");
    let six: Vec<EntityProperty> = (1..=6).map(|i| eprop(&format!("k{i}"), "v")).collect();
    let mut props = vec![eprop("lone.@type", "Date")];
    props.extend(six.clone());
    let md = entities_md(Entity {
        types: vec!["Thing".into()],
        source: "json-ld".into(),
        properties: props,
        ..Entity::default()
    });
    assert!(md.contains("lone.@type=Date<br>k1=v"), "{md}");
    assert!(md.contains("k6=v |"), "{md}");
    assert!(!md.contains("more"), "{md}");
    // A seventh real property is counted.
    let mut props = six;
    props.push(eprop("k7", "v"));
    let md = entities_md(Entity {
        types: vec!["Thing".into()],
        source: "json-ld".into(),
        properties: props,
        ..Entity::default()
    });
    assert!(md.contains("k6=v<br>and 1 more |"), "{md}");
}

/// Fields of one name in different forms are told apart in the Form table by their anchor
/// (`form2/a`); a name used once stays the name.
#[test]
fn same_named_fields_show_their_anchor() {
    let mut d = doc();
    let mut a1 = form_field("a", Role::Input, None, &[]);
    a1.anchor = Anchor("field:form1/a".into());
    let mut a2 = form_field("a", Role::Input, None, &[]);
    a2.anchor = Anchor("field:form2/a".into());
    let mut b = form_field("b", Role::Input, None, &[]);
    b.anchor = Anchor("field:form1/b".into());
    d.facets.fields = vec![a1, a2, b];
    let md = render(&d, Completeness::Complete, &opts());
    assert!(md.contains("\n| form1/a | text |"), "{md}");
    assert!(md.contains("\n| form2/a | text |"), "{md}");
    assert!(md.contains("\n| b | text |"), "{md}");
}

/// A file whose bytes confirm a type no Crystalline import takes (an SVG picture, an MP4
/// video) keeps its own extension, but is named in code and never linked: a link would lead
/// to no file after an import. A PNG is linked as before.
#[test]
fn a_file_no_import_takes_is_named_not_linked() {
    let mut d = doc();
    d.body = ["pic1", "media1", "pic2"]
        .into_iter()
        .map(|id| Block::Media {
            asset: id.into(),
            alt: None,
            anchor: None,
        })
        .collect();
    d.assets = vec![
        asset("pic1", Some("a.assets/pic1.svg"), "image/svg+xml", true),
        asset("media1", Some("a.assets/media1.mp4"), "video/mp4", false),
        asset("pic2", Some("a.assets/pic2.png"), "image/png", true),
    ];
    let md = render(&d, Completeness::Complete, &opts());
    assert_eq!(
        destinations(&md)
            .iter()
            .filter(|t| !t.ends_with("pic2.png"))
            .count(),
        0,
        "{md}"
    );
    assert!(
        destinations(&md).iter().any(|t| t == "a.assets/pic2.png"),
        "{md}"
    );
    assert!(
        md.contains(
            "Picture pic1 (image/svg+xml) is written as `a.assets/pic1.svg`, not linked: an \
             import into Crystalline takes no file of this type."
        ),
        "{md}"
    );
    assert!(md.contains("`a.assets/media1.mp4`"), "{md}");
    // A video is a file, no picture.
    assert!(
        md.contains("File media1 (video/mp4) is written as `a.assets/media1.mp4`, not linked"),
        "{md}"
    );
}
