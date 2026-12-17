// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Align, Anchor, Block, Bytes, CalloutKind, Completeness, Confidence, Detection, FormatId,
    Inline, LossReason, ReadOptions, ReadOutcome, Reader, SectionKind, Source, TaskState, Value,
};
use rezzer_read_markdown::MarkdownReader;

fn source(bytes: &[u8]) -> Source {
    Source {
        path: None,
        name: "note.md".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Markdown,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "md".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

fn read_with(bytes: &[u8], limits: Limits) -> ReadOutcome {
    MarkdownReader.read(
        &source(bytes),
        &ReadOptions::default(),
        &Budget::new(limits),
    )
}

fn read(text: &str) -> ReadOutcome {
    read_with(text.as_bytes(), Limits::default())
}

/// The wall-clock stop of the work-bound tests: far above any machine, so only a hang fails
/// it. The work itself is bounded by counted steps.
const SAFETY: std::time::Duration = std::time::Duration::from_secs(60);

/// Reads `text` and gives the outcome, the steps of frontmatter work it did
/// ([`rezzer_read_markdown::work_steps`], `None` in a release build) and its wall time.
fn counted_read(text: &str) -> (ReadOutcome, Option<u64>, std::time::Duration) {
    let before = rezzer_read_markdown::work_steps();
    let start = std::time::Instant::now();
    let out = read(text);
    let took = start.elapsed();
    let steps = before
        .zip(rezzer_read_markdown::work_steps())
        .map(|(b, a)| a - b);
    (out, steps, took)
}

/// Checks a work bound: at most the `measured` steps with half of them again as margin (in a
/// debug build, which counts them), and the wall time under [`SAFETY`]. Each `measured` is
/// the count of the input when the bound was set (2026-10-27, debug build, `--no-capture`):
/// a growth past the margin is a change in the work, not a slow machine. A count of 0 means
/// the YAML parser was not asked at all (frontmatter over 256 KiB is kept as text unread).
/// The work inside the YAML parser between two events is not counted; it is linear in the
/// text, and the safety stop catches a hang.
fn assert_work(what: &str, steps: Option<u64>, measured: u64, took: std::time::Duration) {
    let max = measured + measured / 2;
    eprintln!("{what}: {steps:?} steps (bound {max}) in {took:?}");
    if cfg!(debug_assertions) {
        // At least half the measured count too: a count of 0 would mean the work ran where
        // it is not counted (another thread), not that it got cheaper.
        assert!(
            steps.is_some_and(|n| (measured / 2..=max).contains(&n)),
            "{what}: {steps:?} steps of work, expected {}..={max}",
            measured / 2
        );
    } else {
        assert_eq!(steps, None);
    }
    assert!(took < SAFETY, "{what}: took {took:?}");
}

fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } | Inline::Code { text } => text.clone(),
            Inline::Link { inlines, .. } => plain(inlines),
            Inline::Math { latex } => format!("${latex}$"),
            Inline::FootnoteRef { id } => format!("[^{id}]"),
            Inline::Image { alt, .. } => alt.clone(),
            Inline::LineBreak => "\n".into(),
            other => panic!("unexpected inline {other:?}"),
        })
        .collect()
}

fn text(s: &str) -> Value {
    Value::Text { value: s.into() }
}

#[test]
fn yaml_frontmatter_to_properties() {
    let out = read(
        "---\ntitle: My Note\ntags: [a, b]\nversions:\n  fpt: '*'\n  ghes: '>=3.0'\nauthor: Jordi\ndate: 2024-05-01\ndraft: true\nweight: 3\nlang: de\n---\n\n# Heading\n",
    );
    let p = &out.document.properties;
    assert_eq!(p.title.as_deref(), Some("My Note"));
    assert_eq!(p.keywords, vec!["a", "b"]);
    assert_eq!(p.authors, vec!["Jordi"]);
    assert_eq!(p.language.as_deref(), Some("de"));
    assert_eq!(
        p.created,
        Some(Value::Date {
            value: "2024-05-01".into()
        })
    );
    assert_eq!(p.custom["versions.fpt"], text("*"));
    assert_eq!(p.custom["versions.ghes"], text(">=3.0"));
    assert_eq!(p.custom["draft"], Value::Bool { value: true });
    assert_eq!(p.custom["weight"], Value::number(3.0, None));
    assert!(!p.custom.contains_key("title"));
    assert_eq!(out.completeness, Completeness::Complete);
    // The frontmatter is not repeated in the body.
    assert!(matches!(
        out.document.body[0],
        Block::Heading { level: 1, .. }
    ));
}

#[test]
fn toml_frontmatter_to_properties() {
    let out = read(
        "+++\ntitle = \"Traits\"\ndescription = \"About traits\"\nauthors = [\"A\", \"B\"]\ndate = 2024-05-01\n[extra]\nmath = true\n+++\n\nBody\n",
    );
    let p = &out.document.properties;
    assert_eq!(p.title.as_deref(), Some("Traits"));
    assert_eq!(p.description.as_deref(), Some("About traits"));
    assert_eq!(p.authors, vec!["A", "B"]);
    assert_eq!(
        p.created,
        Some(Value::Date {
            value: "2024-05-01".into()
        })
    );
    assert_eq!(p.custom["extra.math"], Value::Bool { value: true });
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn broken_frontmatter_is_loss_not_failure() {
    let out = read("---\ntitle: [unclosed\nfoo: : :\n---\n\nStill here.\n");
    assert_eq!(out.completeness, Completeness::Partial);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged && l.location == "frontmatter")
    );
    assert!(matches!(
        &out.document.body[..],
        [
            Block::Code { lang: Some(l), text, .. },
            Block::Paragraph { inlines, .. }
        ] if l == "yaml" && text.contains("unclosed") && plain(inlines) == "Still here."
    ));
}

#[test]
fn title_falls_back_to_first_h1() {
    let out = read("Intro\n\n# The Real *Title*\n\n# Second\n");
    assert_eq!(
        out.document.properties.title.as_deref(),
        Some("The Real Title")
    );
}

#[test]
fn alert_becomes_callout() {
    let out = read("> [!WARNING]\n> Careful with *this*.\n\n> plain quote\n");
    match &out.document.body[..] {
        [
            Block::Callout { kind, blocks, .. },
            Block::Quote { blocks: q, .. },
        ] => {
            assert_eq!(*kind, CalloutKind::Warning);
            assert!(matches!(
                &blocks[..],
                [Block::Paragraph { inlines, .. }] if plain(inlines) == "Careful with this."
            ));
            assert_eq!(q.len(), 1);
        }
        other => panic!("unexpected body {other:?}"),
    }
}

#[test]
fn wikilinks_in_link_graph() {
    let out = read(
        "See [[Getting Started]] and [site](https://example.com) and [up](#hello) and [rel](../a.md).\n\nNot a link: `[[In Code]]`. Again [[Getting Started]].\n",
    );
    let graph = &out.document.facets.graphs[0];
    assert_eq!(graph.id, "links");
    assert_eq!(graph.kind, "link");
    let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "self",
            "Getting Started",
            "https://example.com",
            "h:hello",
            "../a.md"
        ]
    );
    assert!(!ids.contains(&"In Code"));
    assert_eq!(graph.edges.len(), 4);
    assert!(
        graph
            .edges
            .iter()
            .all(|e| e.from == "self" && e.kind == "links_to")
    );
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("not a paragraph");
    };
    let links: Vec<(&str, bool)> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Link {
                target, internal, ..
            } => Some((target.as_str(), *internal)),
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        vec![
            ("Getting Started", true),
            ("https://example.com", false),
            ("#hello", true),
            ("../a.md", true)
        ]
    );
}

/// RUSTSEC-2026-0433: with wikilinks on, pulldown-cmark before 0.13.6 rescans the body of
/// every enclosing `![[` of nested image wikilinks, quadratic in the depth. The read must
/// end well inside [`SAFETY`].
#[test]
fn nested_image_wikilinks_read_in_linear_time() {
    let depth = 500_000;
    let text = format!("{}x{}\n", "![[".repeat(depth), "]]".repeat(depth));
    let (out, _, took) = counted_read(&text);
    assert!(!out.document.body.is_empty());
    assert!(took < SAFETY, "took {took:?}");
}

#[test]
fn no_links_no_graph() {
    assert!(read("plain text\n").document.facets.graphs.is_empty());
}

#[test]
fn heading_anchor_slug() {
    let out = read("## Hello, World!\n\n## Hello, World!\n\n### `Code` & more\n");
    let anchors: Vec<_> = out
        .document
        .body
        .iter()
        .map(|b| match b {
            Block::Heading { anchor, .. } => anchor.clone(),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        anchors,
        vec![
            Some(Anchor("h:hello-world".into())),
            Some(Anchor("h:hello-world-1".into())),
            Some(Anchor("h:code--more".into())),
        ]
    );
}

#[test]
fn deep_nesting_hits_depth_limit() {
    let input = format!("{} deep\n\nafter\n", ">".repeat(10_000));
    let limits = Limits {
        max_depth: 256,
        ..Limits::default()
    };
    let out = read_with(input.as_bytes(), limits);
    assert_eq!(out.completeness, Completeness::Partial);
    let limit_losses: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .collect();
    assert_eq!(limit_losses.len(), 1);
    // The text after the nested quote is still read.
    assert!(
        out.document
            .body
            .iter()
            .any(|b| matches!(b, Block::Paragraph { inlines, .. } if plain(inlines) == "after"))
    );
}

#[test]
fn deep_lists_hit_depth_limit() {
    let mut input = String::new();
    for i in 0..2000 {
        input.push_str(&" ".repeat(i * 2));
        input.push_str("- x\n");
    }
    let limits = Limits {
        max_depth: 64,
        ..Limits::default()
    };
    let out = read_with(input.as_bytes(), limits);
    assert_eq!(out.completeness, Completeness::Partial);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Limit)
    );
}

#[test]
fn tasks_code_math_and_tables() {
    let out = read(
        "- [ ] open\n- [x] done\n- plain\n\n```rust,ignore\nfn main() {}\n```\n\n$$\nE = mc^2\n$$\n\nInline $a+b$ here.\n\n| A | B |\n|---|---|\n| 1 | **2** |\n",
    );
    let body = &out.document.body;
    let Block::List { items, ordered, .. } = &body[0] else {
        panic!("{body:?}");
    };
    assert!(!ordered);
    assert!(matches!(
        &items[0][..],
        [Block::Task { state: TaskState::Open, inlines, .. }] if plain(inlines) == "open"
    ));
    assert!(matches!(
        &items[1][..],
        [Block::Task {
            state: TaskState::Done,
            ..
        }]
    ));
    assert!(matches!(
        &items[2][..],
        [Block::Paragraph { inlines, .. }] if plain(inlines) == "plain"
    ));
    assert!(matches!(
        &body[1],
        Block::Code { lang: Some(l), text, .. } if l == "rust" && text == "fn main() {}"
    ));
    assert!(matches!(
        &body[2],
        Block::Math { latex, source_kind, .. } if latex.trim() == "E = mc^2" && source_kind == "latex"
    ));
    assert!(matches!(
        &body[3],
        Block::Paragraph { inlines, .. } if plain(inlines) == "Inline $a+b$ here."
    ));
    let Block::Table {
        header_rows, rows, ..
    } = &body[4]
    else {
        panic!("{body:?}");
    };
    assert_eq!(*header_rows, 1);
    assert_eq!(rows.len(), 2);
    assert_eq!(plain(&rows[1][1].inlines), "2");
    assert!(matches!(
        &rows[1][1].inlines[0],
        Inline::Text { strong: true, .. }
    ));
}

#[test]
fn footnotes_become_a_section() {
    let out = read("Text[^a] and more[^b].\n\n[^a]: First note.\n[^b]: Second note.\n");
    let body = &out.document.body;
    let Block::Paragraph { inlines, .. } = &body[0] else {
        panic!("{body:?}");
    };
    assert!(inlines.contains(&Inline::FootnoteRef { id: "a".into() }));
    let Block::Section {
        kind,
        title,
        blocks,
        ..
    } = body.last().unwrap()
    else {
        panic!("{body:?}");
    };
    assert_eq!(*kind, SectionKind::Other);
    assert_eq!(title.as_deref(), Some("Footnotes"));
    assert_eq!(blocks.len(), 2);
    assert!(matches!(
        &blocks[0],
        Block::Section { anchor: Some(a), .. } if a.0 == "fn:a"
    ));
    assert!(matches!(
        &blocks[1],
        Block::Section { anchor: Some(a), .. } if a.0 == "fn:b"
    ));
}

#[test]
fn liquid_tags_and_html_stay_text() {
    let out = read("{% if x %}Hello {{ name }}{% endif %}\n\n<div>raw</div>\n");
    assert!(matches!(
        &out.document.body[0],
        Block::Paragraph { inlines, .. } if plain(inlines) == "{% if x %}Hello {{ name }}{% endif %}"
    ));
    // With the `html` feature the balanced block is read as HTML (see `html_blocks`).
    #[cfg(not(feature = "html"))]
    assert!(matches!(
        &out.document.body[1],
        Block::Code { lang: Some(l), text, .. } if l == "html" && text == "<div>raw</div>"
    ));
}

#[test]
fn legacy_encoding_is_decoded_and_recorded() {
    // "Grüße" in windows-1252 plus enough text for the detector.
    let mut bytes = b"# Gr".to_vec();
    bytes.extend_from_slice(&[0xFC, 0xDF, b'e']);
    bytes.extend_from_slice(b"\n\nDas ist ein l\xE4ngerer Text mit Umlauten: \xE4\xF6\xFC\xDF.\n");
    let out = read_with(&bytes, Limits::default());
    assert!(out.document.source.encoding.is_some());
    assert_eq!(out.document.source.reader.as_ref().unwrap().id, "markdown");
    assert_eq!(out.document.properties.title.as_deref(), Some("Grüße"));
}

#[test]
fn images_are_references_with_graph_and_embedded() {
    let out = read(
        "![a cat](cat.png \"Tom\") and ![[pic.png]]\n\n[![badge](https://img.example/b.svg)](https://ci.example.com)\n",
    );
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("{:?}", out.document.body);
    };
    assert!(inlines.contains(&Inline::Image {
        target: "cat.png".into(),
        alt: "a cat".into(),
        title: Some("Tom".into()),
    }));
    assert!(
        inlines
            .iter()
            .any(|i| matches!(i, Inline::Image { target, .. } if target == "pic.png"))
    );
    let g = &out.document.facets.graphs[0];
    let node = |id: &str| {
        g.nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    assert_eq!(node("cat.png").kind.as_deref(), Some("image"));
    assert!(
        g.edges
            .iter()
            .any(|e| e.to == "cat.png" && e.kind == "embeds")
    );
    assert!(
        g.edges
            .iter()
            .any(|e| e.to == "https://img.example/b.svg" && e.kind == "embeds")
    );
    assert!(
        g.edges
            .iter()
            .any(|e| e.to == "https://ci.example.com" && e.kind == "links_to")
    );
    let emb = &out.document.facets.embedded;
    assert_eq!(emb.len(), 3);
    assert_eq!(emb[0].kind, "image");
    assert_eq!(emb[0].name, "a cat");
    assert_eq!(emb[0].target.as_deref(), Some("cat.png"));
    assert!(out.document.losses.is_empty());
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn flow_nesting_bomb_in_yaml_is_fast_and_kept_as_text() {
    let input = format!("---\nk: {}\n---\n\nBody\n", "[".repeat(300_000));
    let (out, steps, took) = counted_read(&input);
    // Over 256 KiB: kept as text, the parser is never asked (0 steps, measured 2026-10-27).
    assert_work("flow nesting bomb", steps, 0, took);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| matches!(l.why, LossReason::Damaged | LossReason::Limit))
    );
    assert!(matches!(&out.document.body[0], Block::Code { lang: Some(l), .. } if l == "yaml"));
    assert!(matches!(
        out.document.body.last(),
        Some(Block::Paragraph { .. })
    ));
}

#[test]
fn block_nesting_bomb_in_yaml_is_rejected() {
    let mut fm = String::new();
    for i in 0..300 {
        fm.push_str(&" ".repeat(i));
        fm.push_str("a:\n");
    }
    let out = read(&format!("---\n{fm}---\n\nBody\n"));
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged)
    );
}

#[test]
fn rule_block_in_the_middle_is_not_frontmatter() {
    let out = read("Para\n\n---\nfoo: bar\ntitle: Hijack\n---\n\nAfter\n");
    let p = &out.document.properties;
    assert_eq!(p.title, None);
    assert!(p.custom.is_empty());
    assert!(
        out.document
            .body
            .iter()
            .any(|b| matches!(b, Block::Rule { .. }))
    );
    let all = format!("{:?}", out.document.body);
    assert!(all.contains("Hijack"));
    assert!(all.contains("After"));
}

#[test]
fn unreadable_frontmatter_text_is_kept() {
    let out = read("---\nHello world\n---\n\nBody\n");
    assert!(format!("{:?}", out.document.body).contains("Hello world"));
    let out = read("---\ntitle: A\ntitle: B\nother: 1\n---\n\nBody\n");
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged)
    );
    assert!(matches!(&out.document.body[0], Block::Code { text, .. } if text.contains("other: 1")));
}

#[test]
fn oversize_frontmatter_is_truncated_text_with_limit_loss() {
    let big = "x".repeat(2 * 1024 * 1024);
    let out = read(&format!("---\nk: {big}\n---\n\nBody\n"));
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Limit)
    );
    let Block::Code { text, .. } = &out.document.body[0] else {
        panic!("not code");
    };
    assert_eq!(text.len(), 1024 * 1024);
}

#[test]
fn rules_breaks_strike_and_alignment() {
    let out = read(
        "one\n\n---\n\nline  \nbreak ~~gone~~ soft\nwrap\n\n| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n",
    );
    let body = &out.document.body;
    assert!(matches!(&body[1], Block::Rule { .. }));
    let Block::Paragraph { inlines, .. } = &body[2] else {
        panic!("{body:?}");
    };
    assert!(inlines.contains(&Inline::LineBreak));
    assert!(
        inlines
            .iter()
            .any(|i| matches!(i, Inline::Text { text, strike: true, .. } if text == "gone"))
    );
    assert!(plain(inlines).contains("soft wrap"));
    let Block::Table { alignments, .. } = &body[3] else {
        panic!("{body:?}");
    };
    assert_eq!(alignments, &[Align::Left, Align::Center, Align::Right]);
}

#[test]
fn display_math_flag_does_not_leak() {
    let out = read("| $$x$$ |\n|---|\n| y |\n\n$y$\n\nText $$z$$ more\n");
    let body = &out.document.body;
    assert!(
        matches!(&body[1], Block::Paragraph { inlines, .. } if matches!(inlines[0], Inline::Math { .. }))
    );
    assert!(matches!(&body[2], Block::Paragraph { .. }));
}

#[test]
fn rezzer_callout_dialect_is_read_back() {
    let out = read(
        "> [!NOTE] My *Title*\n> body text\n\n> [!tip]- Folded\n> x\n\n> [!DETAILS]+ Open\n> y\n\n> [!unknown] Not a callout\n> z\n",
    );
    let body = &out.document.body;
    match &body[0] {
        Block::Callout {
            kind,
            title,
            folded,
            blocks,
            ..
        } => {
            assert_eq!(*kind, CalloutKind::Note);
            assert_eq!(title.as_deref(), Some("My Title"));
            assert_eq!(*folded, None);
            assert!(
                matches!(&blocks[..], [Block::Paragraph { inlines, .. }] if plain(inlines) == "body text")
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(&body[1], Block::Callout { kind: CalloutKind::Tip, title: Some(t), folded: Some(true), .. } if t == "Folded")
    );
    assert!(matches!(
        &body[2],
        Block::Callout {
            kind: CalloutKind::Details,
            folded: Some(false),
            ..
        }
    ));
    assert!(matches!(&body[3], Block::Quote { .. }));
}

#[test]
fn frontmatter_edge_cases() {
    let out = read("---\ndate: true\nempty:\nn: 1\n---\n");
    let p = &out.document.properties;
    assert_eq!(p.created, None);
    assert_eq!(p.custom["date"], Value::Bool { value: true });
    assert_eq!(p.custom["empty"], text(""));
}

#[test]
fn footnote_in_quote_leaves_no_empty_quote() {
    let out = read("x[^1]\n\n> [^1]: in a quote\n");
    assert!(
        !out.document
            .body
            .iter()
            .any(|b| matches!(b, Block::Quote { .. }))
    );
    assert!(format!("{:?}", out.document.body).contains("in a quote"));
}

#[test]
fn slug_ignores_html_tags() {
    let out = read("# H with <span>html</span> x\n");
    assert!(matches!(&out.document.body[0],
        Block::Heading { anchor: Some(a), .. } if a.0 == "h:h-with-html-x"));
}

#[test]
fn depth_loss_names_the_line() {
    let input = format!("a\n\nb\n\n{} deep\n", ">".repeat(300));
    let limits = Limits {
        max_depth: 16,
        ..Limits::default()
    };
    let out = read_with(input.as_bytes(), limits);
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.why == LossReason::Limit)
        .unwrap();
    assert!(loss.location.contains("line 5"), "{}", loss.location);
}

/// Reads frontmatter `k: <frontmatter_value>` and checks it is rejected and kept as text,
/// with the work bound of `measured` steps (see [`assert_work`]).
fn assert_bomb_rejected(frontmatter_value: &str, measured: u64) {
    let input = format!("---\nk: {frontmatter_value}\n---\n\nBody\n");
    let (out, steps, took) = counted_read(&input);
    assert_work("bomb", steps, measured, took);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| matches!(l.why, LossReason::Damaged | LossReason::Limit))
    );
    assert!(matches!(&out.document.body[0], Block::Code { lang: Some(l), .. } if l == "yaml"));
}

#[test]
fn quoted_bracket_bombs_are_rejected_fast() {
    // The second figures are the steps measured once (2026-10-27).
    // Over the parse size cap.
    assert_bomb_rejected(&"[\"]\",".repeat(200_000), 0);
    assert_bomb_rejected(&"[']',".repeat(200_000), 0);
    // Under the cap: the depth scan itself must see the nesting.
    assert_bomb_rejected(&"[\"]\",".repeat(40_000), 11);
    assert_bomb_rejected(&"[']',".repeat(40_000), 11);
    // A plain scalar with a quote character does not hide real nesting.
    assert_bomb_rejected(&format!("[a '{}", "[".repeat(5_000)), 9);
    // A stray quote in a block scalar does not flip the quote parity afterwards.
    let input = format!(
        "---\nk: |\n  \"\nz: {}\n---\n\nBody\n",
        "[\"]\",".repeat(40_000)
    );
    let out = read(&input);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged)
    );
}

#[test]
fn quoted_brackets_in_normal_frontmatter_still_parse() {
    let out = read("---\ntitle: \"a ] b [ c\"\nk: ['x]', \"y[\", it's]\nnote: it's # [[[\n---\n");
    assert_eq!(out.document.properties.title.as_deref(), Some("a ] b [ c"));
    assert!(out.document.losses.is_empty());
}

#[test]
fn later_dash_block_is_normal_markdown() {
    let out = read("Para\n\n---\n- a\n- b\n\nSee [l](x.md)\n\n---\n\nAfter\n");
    let body = &out.document.body;
    assert!(
        body.iter()
            .any(|b| matches!(b, Block::List { items, .. } if items.len() == 2))
    );
    assert_eq!(
        body.iter()
            .filter(|b| matches!(b, Block::Rule { .. }))
            .count(),
        2
    );
    let g = &out.document.facets.graphs[0];
    assert!(g.nodes.iter().any(|n| n.id == "x.md"));
}

#[test]
fn hard_break_ends_the_callout_title() {
    let out = read("> [!WARNING] Title  \n> body line\n> second\n");
    match &out.document.body[0] {
        Block::Callout { title, blocks, .. } => {
            assert_eq!(title.as_deref(), Some("Title"));
            assert!(
                matches!(&blocks[..], [Block::Paragraph { inlines, .. }] if plain(inlines) == "body line second")
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn image_kind_wins_and_h_prefix_is_not_doubled() {
    let out = read("[x](cat.png) ![c](cat.png) [y](#h:foo)\n");
    let g = &out.document.facets.graphs[0];
    let cat = g.nodes.iter().find(|n| n.id == "cat.png").unwrap();
    assert_eq!(cat.kind.as_deref(), Some("image"));
    assert!(g.nodes.iter().any(|n| n.id == "h:foo"));
    assert!(!g.nodes.iter().any(|n| n.id == "h:h:foo"));
}

#[test]
fn continuation_line_quote_does_not_hide_nesting() {
    // YAML reads the quote on the second line as plain text of the scalar `a "`. The second
    // figures are the steps measured once (2026-10-27).
    assert_bomb_rejected(&format!("a\n \"\nz: {}", "[".repeat(250_000)), 13);
    assert_bomb_rejected(&format!("a\n '\nz: {}", "[".repeat(250_000)), 13);
}

#[test]
fn wide_alias_of_a_big_map_is_cut_by_the_node_budget() {
    let keys: Vec<String> = (0..2000).map(|i| format!("k{i}: v")).collect();
    let mut fm = format!("a: &a {{{}}}\nb: [", keys.join(", "));
    while fm.len() < 256 * 1024 - 10 {
        fm.push_str("*a,");
    }
    fm.push(']');
    let input = format!("---\n{fm}\n---\n\nBody\n");
    let (out, steps, took) = counted_read(&input);
    // Measured once (2026-10-27): the node budget of 100,000 runs out at 104,060 steps.
    assert_work("wide alias", steps, 104_060, took);
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged)
    );
    assert!(matches!(&out.document.body[0], Block::Code { lang: Some(l), .. } if l == "yaml"));
    assert_eq!(out.completeness, Completeness::Partial);
}

#[test]
fn small_aliases_and_anchors_still_map() {
    let out = read(
        "---\nbase: &b\n  x: 1\n  y: [a, b]\ncopy: *b\nlist: [*b, \"q]\"]\nname: &n Jordi\nauthor: *n\nflag: yes\nn: 0x1F\nf: 1.5e2\nneg: -3\nnull_: ~\nstr: !!str 123\nd: 2024-01-02\n---\n",
    );
    let p = &out.document.properties;
    assert!(out.document.losses.is_empty(), "{:?}", out.document.losses);
    assert_eq!(p.authors, vec!["Jordi"]);
    assert_eq!(p.custom["base.x"], Value::number(1.0, None));
    assert_eq!(
        p.custom["copy.y"],
        Value::List {
            value: vec![text("a"), text("b")]
        }
    );
    assert_eq!(p.custom["copy.x"], Value::number(1.0, None));
    assert_eq!(p.custom["flag"], text("yes"));
    assert_eq!(p.custom["n"], Value::number(31.0, None));
    assert_eq!(p.custom["f"], Value::number(150.0, None));
    assert_eq!(p.custom["neg"], Value::number(-3.0, None));
    assert_eq!(p.custom["null_"], text(""));
    assert_eq!(p.custom["str"], text("123"));
    assert_eq!(
        p.custom["d"],
        Value::Date {
            value: "2024-01-02".into()
        }
    );
}

#[test]
fn blank_line_after_opening_dashes_is_no_frontmatter() {
    let out = read("---\n\n# Intro\n\nSome [a link](x.md)\n\n---\n\nMore\n");
    assert!(out.document.losses.is_empty());
    assert!(
        out.document
            .body
            .iter()
            .any(|b| matches!(b, Block::Heading { .. }))
    );
    assert!(
        out.document.facets.graphs[0]
            .nodes
            .iter()
            .any(|n| n.id == "x.md")
    );
    let out = read("---\n---\n\nText\n");
    assert_eq!(
        out.document
            .body
            .iter()
            .filter(|b| matches!(b, Block::Rule { .. }))
            .count(),
        2
    );
}

/// Bytes of keys plus values in `custom`, measured as the reader caps them.
fn custom_bytes(out: &ReadOutcome) -> usize {
    fn value_bytes(v: &Value) -> usize {
        match v {
            Value::Text { value } | Value::Date { value } | Value::DateTime { value } => {
                value.len()
            }
            Value::Number { unit, .. } => 8 + unit.as_ref().map_or(0, String::len),
            Value::Percent { .. } => 8,
            Value::Bool { .. } => 1,
            Value::List { value } => value.iter().map(value_bytes).sum(),
        }
    }
    out.document
        .properties
        .custom
        .iter()
        .map(|(k, v)| k.len() + value_bytes(v))
        .sum()
}

/// Reads frontmatter `fm` and checks that writing its properties stops at a limit, with the
/// work bound of `measured` steps (see [`assert_work`]).
fn assert_flatten_bounded(fm: &str, measured: u64) -> ReadOutcome {
    let input = format!("---\n{fm}\n---\n\nBody\n");
    let (out, steps, took) = counted_read(&input);
    assert_work("flatten", steps, measured, took);
    assert!(custom_bytes(&out) <= 1024 * 1024, "{}", custom_bytes(&out));
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Limit && l.location == "frontmatter"),
        "{:?}",
        out.document.losses
    );
    assert!(matches!(&out.document.body[0], Block::Code { lang: Some(l), .. } if l == "yaml"));
    assert_eq!(out.completeness, Completeness::Partial);
    out
}

fn b36(mut i: usize) -> String {
    let d = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut v = vec![b'k'];
    loop {
        v.push(d[i % 36]);
        i /= 36;
        if i == 0 {
            break;
        }
    }
    String::from_utf8(v).unwrap()
}

#[test]
fn long_key_path_times_aliased_leaves_is_bounded() {
    // `l: &l {100 keys}`, one explicit key of 230,000 bytes, 440 aliases of `l` below it.
    let mut fm = String::from("l: &l {");
    for i in 0..100 {
        fm.push_str(&format!("{}: 1,", b36(i)));
    }
    fm.push_str("z: 1}\n");
    fm.push_str(&format!("? {}\n:\n", "K".repeat(230_000)));
    for i in 0..440 {
        fm.push_str(&format!("  {}: *l\n", b36(i)));
    }
    assert!(fm.len() < 256 * 1024);
    // The steps were measured once (2026-10-27).
    let out = assert_flatten_bounded(&fm, 105_739);
    // What was written before the budget ran out is kept.
    assert!(out.document.properties.custom.contains_key("l.k0"));
}

#[test]
fn long_key_path_without_aliases_is_bounded() {
    let mut fm = format!("? {}\n:\n", "K".repeat(128 * 1024));
    let mut i = 0;
    while fm.len() < 256 * 1024 - 20 {
        fm.push_str(&format!("  {}: 1\n", b36(i)));
        i += 1;
    }
    // The steps were measured once (2026-10-27).
    assert_flatten_bounded(&fm, 89_828);
}

#[test]
fn flattened_output_is_capped_at_one_mebibyte() {
    // 300 leaves under a 4,000-byte key: about 1.2 MB of key paths, well inside the work budget.
    let mut fm = format!("? {}\n:\n", "K".repeat(4000));
    for i in 0..300 {
        fm.push_str(&format!("  {}: 1\n", b36(i)));
    }
    // The steps were measured once (2026-10-27).
    let out = assert_flatten_bounded(&fm, 34_087);
    assert!(custom_bytes(&out) > 900 * 1024, "{}", custom_bytes(&out));
    assert!(
        out.document.losses.iter().any(|l| l.what.contains("1 MiB")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn second_yaml_document_is_a_loss() {
    let out = read("---\na: 1\n--- b: 2\nc: 3\n---\n\nBody\n");
    let p = &out.document.properties;
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.why == LossReason::Damaged
                && l.what.contains("extra YAML document in frontmatter")),
        "{:?}",
        out.document.losses
    );
    assert_eq!(p.custom["a"], Value::number(1.0, None));
    assert!(!p.custom.contains_key("b") && !p.custom.contains_key("c"));
    assert!(matches!(&out.document.body[0], Block::Code { lang: Some(l), .. } if l == "yaml"));
    assert_eq!(out.completeness, Completeness::Partial);
}

#[test]
fn wikilinks_are_marked() {
    let out = read("See [[Getting Started]], [[a#sec|label]] and [web](https://example.com).\n");
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("not a paragraph");
    };
    let links: Vec<(&str, &str, bool)> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Link {
                target,
                wiki,
                inlines,
                ..
            } => Some((
                target.as_str(),
                if inlines.is_empty() { "" } else { "text" },
                *wiki,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        links.iter().map(|l| (l.0, l.2)).collect::<Vec<_>>(),
        vec![
            ("Getting Started", true),
            ("a#sec", true),
            ("https://example.com", false)
        ]
    );
}

#[test]
fn empty_pothole_wikilink_does_not_repeat_the_paragraph() {
    let out = read("A [[x|]] b [[y]] end.\n");
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("not a paragraph");
    };
    assert_eq!(plain(inlines), "A x b y end.");
    let targets: Vec<&str> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Link { target, wiki, .. } => {
                assert!(wiki);
                Some(target.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(targets, ["x", "y"]);
}

#[test]
fn empty_pothole_in_code_is_left_alone() {
    let out = read("`[[x|]]` and\n\n```\n[[x|]]\n```\n");
    let json = serde_json::to_string(&out.document.body).unwrap();
    assert_eq!(json.matches("[[x|]]").count(), 2, "{json}");
}

#[test]
fn inline_math_in_rezzer_dialect_drops_the_backticks() {
    let out = read("a $`y^2`$ b and $x$\n");
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("{:?}", out.document.body);
    };
    let maths: Vec<&str> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Math { latex } => Some(latex.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(maths, ["y^2", "x"]);
}

#[test]
fn fragment_links_use_the_heading_slug() {
    let out = read(
        "# Hello World\n\n[a](#Hello-World) [b](#hello%20world) [c](#hello-world) [d](#Gr%C3%BC%C3%9Fe!)\n",
    );
    let g = &out.document.facets.graphs[0];
    let ids: Vec<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["self", "h:hello-world", "h:grüße"]);
    assert_eq!(g.edges.len(), 2);
    let node = &g.nodes[1];
    assert_eq!(node.label, "#Hello-World");
    assert_eq!(node.anchor, Some(Anchor("h:hello-world".into())));
    let Block::Heading { anchor, .. } = &out.document.body[0] else {
        panic!()
    };
    assert_eq!(anchor, &Some(Anchor("h:hello-world".into())));
}

#[test]
fn a_dotted_key_and_a_nested_key_keep_both_values() {
    let out = read("---\na:\n  b: 1\na.b: 2\n---\n\ntext\n");
    let custom = &out.document.properties.custom;
    assert_eq!(custom["a.b"], Value::number(1.0, None));
    assert_eq!(custom["a.b#2"], Value::number(2.0, None));
    let losses: Vec<_> = out.document.losses.iter().collect();
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Uncertain);
    assert_eq!(losses[0].severity, rezzer_model::Severity::Warning);
    assert_eq!(losses[0].location, "frontmatter");
    assert_eq!(
        losses[0].what,
        "key a.b is given twice (as a nested and a dotted key), the second value is kept as a.b#2"
    );
    assert_eq!(out.completeness, Completeness::Complete);
    // The frontmatter was read, so it is not kept as text.
    assert!(
        !out.document
            .body
            .iter()
            .any(|b| matches!(b, Block::Code { .. })),
        "{:?}",
        out.document.body
    );
}

#[test]
fn the_element_budget_stops_the_document_with_a_limit_loss() {
    let text = "*a* ".repeat(1_000);
    let budget = Budget::new(Limits {
        max_elements: 100,
        ..Limits::default()
    });
    let out = MarkdownReader.read(&source(text.as_bytes()), &ReadOptions::default(), &budget);
    assert_eq!(out.completeness, Completeness::Partial);
    let limits: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .collect();
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert_eq!(
        limits[0].what,
        "element limit reached, rest of the document not read"
    );
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("{:?}", out.document.body);
    };
    assert!(inlines.len() <= 100, "{}", inlines.len());
    assert!(!inlines.is_empty());
}

#[test]
fn the_parser_input_is_cut_by_the_element_budget() {
    // 100 lines of plain words and many markup bytes after them.
    let mut text = "word\n".repeat(100);
    text.push_str(&"````a```` ".repeat(1_000));
    let budget = Budget::new(Limits {
        max_elements: 3_000,
        ..Limits::default()
    });
    let out = MarkdownReader.read(&source(text.as_bytes()), &ReadOptions::default(), &budget);
    assert_eq!(out.completeness, Completeness::Partial);
    let limits: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .collect();
    assert_eq!(limits.len(), 1, "{limits:?}");
    // 6,000 markup bytes (twice the elements): 100 line ends, then 737 code spans of eight
    // backticks each and half of the next. The model itself stays under 3,000 elements.
    assert_eq!(limits[0].location, "line 101");
    assert_eq!(
        limits[0].what,
        "element limit reached, rest of the document not read"
    );
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("{:?}", out.document.body);
    };
    let code = inlines
        .iter()
        .filter(|i| matches!(i, Inline::Code { .. }))
        .count();
    assert_eq!(code, 737);
}

#[test]
fn time_stop_before_cut_reports_time() {
    // 3,000 short paragraphs. The element budget of 1,500 cuts the parser input after about
    // 1,500 paragraphs, but the budget is cancelled, so the time check at event 1,024 stops
    // the read long before that point.
    let text = "a\n\n".repeat(3_000);
    let budget = Budget::new(Limits {
        max_elements: 1_500,
        ..Limits::default()
    });
    budget.cancel();
    let out = MarkdownReader.read(&source(text.as_bytes()), &ReadOptions::default(), &budget);
    assert_eq!(out.completeness, Completeness::Partial);
    let limits: Vec<_> = out
        .document
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Limit)
        .collect();
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert!(
        limits[0].what.starts_with("time limit reached"),
        "{limits:?}"
    );
    assert!(!limits[0].what.contains("element"), "{limits:?}");
}

#[test]
fn empty_inline_math_is_a_loss() {
    let out = read("a $``$ b\n");
    let Block::Paragraph { inlines, .. } = &out.document.body[0] else {
        panic!("{:?}", out.document.body);
    };
    assert!(
        !inlines.iter().any(|i| matches!(i, Inline::Math { .. })),
        "{inlines:?}"
    );
    let losses: Vec<_> = out.document.losses.iter().collect();
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Uncertain);
    assert!(losses[0].what.contains("empty math"), "{losses:?}");
    assert_eq!(losses[0].location, "line 1");
    // A doubtful reading does not make the document partial.
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn list_item_with_a_reference_and_a_tab_reads() {
    // These 13 bytes made pulldown-cmark 0.13.4 panic in `into_offset_iter`.
    let out = read("- [o]:u\n    \t");
    assert_ne!(
        out.completeness,
        Completeness::Failed,
        "{:?}",
        out.document.losses
    );
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("internal error")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn empty_block_scalar_reads_as_empty_text() {
    // As the last key the block ends where the frontmatter ends; the YAML spec makes an
    // empty block scalar an empty string, with or without a key after it.
    let out = read("---\ntitle: Note\nnext: |\nafter: x\nsummary: |\n---\n\nBody\n");
    let p = &out.document.properties;
    assert_eq!(p.custom["summary"], text(""));
    assert_eq!(p.custom["next"], text(""));
    assert_eq!(p.custom["after"], text("x"));
    let out = read("---\nsummary: >-\n---\n");
    assert_eq!(out.document.properties.custom["summary"], text(""));
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn block_scalars_with_content_read_their_values() {
    // The span of a block scalar changed in saphyr-parser 0.4.0 (it starts at the indicator);
    // Rezzer ignores spans, so every value must stay the same across the bump.
    let out = read(concat!(
        "---\n",
        "lit: |\n  one\n  two\n\n",
        "fold: >\n  one\n  two\n\n  three\n",
        "lit_strip: |-\n  one\n  two\n\n",
        "lit_keep: |+\n  one\n\n",
        "fold_keep: >+\n  one\n  two\n\n",
        "fold_strip: >-\n  one\n  two\n",
        "---\n\nBody\n"
    ));
    let p = &out.document.properties;
    assert_eq!(p.custom["lit"], text("one\ntwo\n"));
    assert_eq!(p.custom["fold"], text("one two\nthree\n"));
    assert_eq!(p.custom["lit_strip"], text("one\ntwo"));
    assert_eq!(p.custom["lit_keep"], text("one\n\n"));
    assert_eq!(p.custom["fold_keep"], text("one two\n\n"));
    assert_eq!(p.custom["fold_strip"], text("one two"));
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn block_scalar_in_a_nested_map_and_a_list_reads_its_value() {
    let out = read(concat!(
        "---\n",
        "outer:\n",
        "  inner: |\n    first\n    second\n",
        "  note: >-\n    a\n    b\n",
        "  after: x\n",
        "items:\n",
        "  - |\n    li\n    ne\n",
        "  - plain\n",
        "---\n\nBody\n"
    ));
    let p = &out.document.properties;
    assert_eq!(p.custom["outer.inner"], text("first\nsecond\n"));
    assert_eq!(p.custom["outer.note"], text("a b"));
    assert_eq!(p.custom["outer.after"], text("x"));
    assert_eq!(
        p.custom["items"],
        Value::List {
            value: vec![text("li\nne\n"), text("plain")]
        }
    );
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn byte_order_mark_inside_frontmatter_is_a_loss() {
    // A byte order mark at the start of a file is not text, but inside a YAML document it
    // is an error. The frontmatter is then not read and the loss says why.
    let out = read("---\ntitle: Note\n\u{feff}author: Jordi\n---\n\nBody\n");
    let loss = out
        .document
        .losses
        .iter()
        .find(|l| l.location == "frontmatter")
        .unwrap_or_else(|| panic!("{:?}", out.document.losses));
    assert_eq!(loss.why, LossReason::Damaged);
    assert!(loss.what.contains("byte order mark"), "{}", loss.what);
    assert_eq!(out.completeness, Completeness::Partial);
    assert!(
        matches!(&out.document.body[0], Block::Code { lang: Some(l), text, .. }
        if l == "yaml" && text.contains("author: Jordi"))
    );
    // At the start of the file it is skipped and the frontmatter is read.
    let out = read("\u{feff}---\ntitle: Note\n---\n\nBody\n");
    assert_eq!(out.document.properties.title.as_deref(), Some("Note"));
    assert_eq!(out.completeness, Completeness::Complete);
    // Inside a quoted value it is text.
    let out = read("---\ntitle: \"a\u{feff}b\"\n---\n");
    assert_eq!(out.document.properties.title.as_deref(), Some("a\u{feff}b"));
    // Inside a plain value the value is not cut short: the frontmatter is damaged.
    let out = read("---\ntitle: a\u{feff}b\n---\n");
    assert_ne!(out.document.properties.title.as_deref(), Some("a"));
    assert!(
        out.document
            .losses
            .iter()
            .any(|l| l.location == "frontmatter"
                && l.why == LossReason::Damaged
                && l.what.contains("byte order mark")),
        "{:?} {:?}",
        out.document.properties.title,
        out.document.losses
    );
}

#[test]
fn flow_mapping_in_a_pair_keeps_its_keys() {
    // saphyr-parser before 0.3.1 cut the flow mapping at its first comma.
    let out = read("---\npairs: [a: {b: 1, c: 2}, d: 3]\n---\n\nBody\n");
    assert_eq!(
        out.document.properties.custom["pairs"],
        Value::List {
            value: vec![text(r#"{"a":{"b":1,"c":2}}"#), text(r#"{"d":3}"#)]
        }
    );
    assert_eq!(out.completeness, Completeness::Complete);
}

#[test]
fn an_ordered_list_keeps_its_start() {
    let start_of = |text: &str| {
        let out = read(text);
        let Block::List { ordered, start, .. } = &out.document.body[0] else {
            panic!("{:?}", out.document.body);
        };
        assert!(*ordered);
        *start
    };
    assert_eq!(start_of("16. Alpha\n17. Beta\n"), Some(16));
    assert_eq!(start_of("1. Alpha\n"), None);
    assert_eq!(start_of("0. Alpha\n"), Some(0));
    assert_eq!(start_of("999999999) Alpha\n"), Some(999_999_999));
    // A bullet list has no start.
    let out = read("- Alpha\n");
    assert!(matches!(
        &out.document.body[0],
        Block::List {
            ordered: false,
            start: None,
            ..
        }
    ));
}

/// Every block of the body, containers before what they hold.
fn all_blocks(blocks: &[Block]) -> Vec<&Block> {
    let mut out = Vec::new();
    let mut stack: Vec<&Block> = blocks.iter().rev().collect();
    while let Some(b) = stack.pop() {
        out.push(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks.iter().rev()),
            Block::List { items, .. } => {
                for item in items.iter().rev() {
                    stack.extend(item.iter().rev());
                }
            }
            _ => {}
        }
    }
    out
}

/// The inline lists of the body's text, in order.
fn all_lines(blocks: &[Block]) -> Vec<&Vec<Inline>> {
    let mut out = Vec::new();
    for b in all_blocks(blocks) {
        match b {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::Task { inlines, .. } => out.push(inlines),
            Block::Table { rows, .. } => out.extend(rows.iter().flatten().map(|c| &c.inlines)),
            _ => {}
        }
    }
    out
}

/// Every inline of the body, link texts included.
fn all_inlines(blocks: &[Block]) -> Vec<&Inline> {
    let mut out = Vec::new();
    let mut stack: Vec<&Inline> = Vec::new();
    for line in all_lines(blocks) {
        stack.extend(line.iter().rev());
        while let Some(i) = stack.pop() {
            out.push(i);
            if let Inline::Link { inlines, .. } = i {
                stack.extend(inlines.iter().rev());
            }
        }
    }
    out
}

fn html_codes(blocks: &[Block]) -> Vec<String> {
    all_blocks(blocks)
        .into_iter()
        .filter_map(|b| match b {
            Block::Code {
                lang: Some(l),
                text,
                ..
            } if l == "html" => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// What the Markdown reader made of HTML before it read HTML blocks: every HTML block a code
/// block, inline HTML literal text, comment blocks code too.
fn assert_html_as_before(out: &ReadOutcome) {
    let body = &out.document.body;
    assert_eq!(
        html_codes(body),
        [
            "<p align=\"center\">\n<img src=\"logo.png\" alt=\"Logo\">\n</p>",
            "<!-- note -->"
        ]
    );
    let inlines = all_inlines(body);
    assert!(!inlines.iter().any(|i| matches!(i, Inline::Image { .. })));
    assert!(!inlines.iter().any(|i| matches!(i, Inline::LineBreak)));
    assert!(
        plain(match &body[2] {
            Block::Paragraph { inlines, .. } => inlines,
            other => panic!("{other:?}"),
        })
        .contains("a<br>b")
    );
    assert!(out.document.losses.is_empty(), "{:?}", out.document.losses);
}

const AS_BEFORE: &str = "<p align=\"center\">\n<img src=\"logo.png\" alt=\"Logo\">\n</p>\n\n\
                         <!-- note -->\n\na<br>b\n";

#[test]
fn without_the_feature_output_is_unchanged() {
    let src = source(AS_BEFORE.as_bytes());
    let budget = Budget::new(Limits::default());
    let out = rezzer_read_markdown::read_without_html(&src, &ReadOptions::default(), &budget);
    assert_html_as_before(&out);
    // Built without the feature, the reader itself reads that way.
    #[cfg(not(feature = "html"))]
    assert_html_as_before(&read(AS_BEFORE));
}

#[cfg(feature = "html")]
mod html_blocks {
    use super::*;

    /// Every anchor of the body: on blocks and as marks in the text.
    fn all_anchors(blocks: &[Block]) -> Vec<String> {
        let mut out: Vec<String> = all_blocks(blocks)
            .into_iter()
            .filter_map(|b| match b {
                Block::Section { anchor, .. }
                | Block::Heading { anchor, .. }
                | Block::Paragraph { anchor, .. }
                | Block::List { anchor, .. }
                | Block::Table { anchor, .. }
                | Block::Code { anchor, .. }
                | Block::Spatial { anchor, .. }
                | Block::Quote { anchor, .. }
                | Block::Math { anchor, .. }
                | Block::Media { anchor, .. }
                | Block::Callout { anchor, .. }
                | Block::Rule { anchor, .. }
                | Block::ModelRead { anchor, .. }
                | Block::Task { anchor, .. } => anchor.as_ref().map(|a| a.0.clone()),
            })
            .collect();
        out.extend(all_inlines(blocks).into_iter().filter_map(|i| match i {
            Inline::AnchorMark { anchor } => Some(anchor.0.clone()),
            _ => None,
        }));
        out
    }

    /// A PNG header of the given size: enough for the picture reader.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend(13u32.to_be_bytes());
        v.extend(b"IHDR");
        v.extend(w.to_be_bytes());
        v.extend(h.to_be_bytes());
        v.extend([8, 6, 0, 0, 0]);
        v.extend([0, 0, 0, 0]);
        v.extend(0u32.to_be_bytes());
        v.extend(b"IEND");
        v.extend([0, 0, 0, 0]);
        v
    }

    fn base64(bytes: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for k in 0..4 {
                if k <= chunk.len() {
                    out.push(ABC[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    fn png_data_url(w: u32, h: u32) -> String {
        format!("data:image/png;base64,{}", base64(&png(w, h)))
    }

    fn read_extracting(text: &str) -> ReadOutcome {
        MarkdownReader.read(
            &source(text.as_bytes()),
            &ReadOptions {
                extract_assets: true,
                ..ReadOptions::default()
            },
            &Budget::new(Limits::default()),
        )
    }

    #[test]
    fn balanced_p_align_center_with_img_becomes_a_picture() {
        let out =
            read("<p align=\"center\">\n  <img src=\"logo.png\" alt=\"Logo\">\n</p>\n\n# Title\n");
        let body = &out.document.body;
        assert!(html_codes(body).is_empty(), "{body:?}");
        assert!(
            all_inlines(body).iter().any(|i| matches!(i,
                Inline::Image { target, alt, .. } if target == "logo.png" && alt == "Logo")),
            "{body:?}"
        );
        assert!(
            matches!(body.last(), Some(Block::Heading { anchor: Some(a), .. }) if a.0 == "h:title")
        );
    }

    #[test]
    fn processing_instructions_declarations_and_cdata_stay_code() {
        // HTML reads these as comments or drops them; their text would vanish.
        for block in [
            "<?php echo \"hi\"; ?>",
            "<!DOCTYPE html>",
            "<![CDATA[x < y]]>",
            "<div><?php echo 1; ?></div>",
        ] {
            let out = read(&format!("{block}\n"));
            assert_eq!(html_codes(&out.document.body), [block], "{block}");
        }
    }

    #[test]
    fn a_balanced_block_that_shows_nothing_stays_code() {
        // HTML never shows these in a body; as code their text is still there to read.
        for block in [
            "<style>p { color: red }</style>",
            "<title>Secret title</title>",
            "<meta name=\"description\" content=\"About\">",
        ] {
            let out = read(&format!("{block}\n"));
            assert_eq!(html_codes(&out.document.body), [block], "{block}");
        }
        // A block with content is still read.
        let out = read("<style>p { color: red }</style><p>Shown</p>\n");
        let body = &out.document.body;
        assert!(html_codes(body).is_empty(), "{body:?}");
        assert!(
            matches!(&body[..], [Block::Paragraph { inlines, .. }] if plain(inlines) == "Shown")
        );
    }

    #[test]
    fn an_inline_img_is_listed_as_a_markdown_image_is() {
        let html = read("See <img src=\"a.png\" alt=\"A\" title=\"T\"> here.\n");
        let md = read("See ![A](a.png \"T\") here.\n");
        assert_eq!(html.document.facets.embedded, md.document.facets.embedded);
        assert_eq!(html.document.facets.graphs, md.document.facets.graphs);
        assert!(
            html.document
                .facets
                .embedded
                .iter()
                .any(|e| e.kind == "image" && e.target.as_deref() == Some("a.png"))
        );
    }

    #[test]
    fn a_link_to_an_element_before_the_blocks_first_heading_never_lands_on_a_slug_clash() {
        let block = "<p><a href=\"#x\">to x</a></p><p id=\"x\">X</p>";
        let link = |out: &ReadOutcome| {
            all_inlines(&out.document.body)
                .into_iter()
                .find_map(|i| match i {
                    Inline::Link { target, .. } => Some(target.clone()),
                    _ => None,
                })
        };
        // The element stands under the Markdown heading before the block.
        let out = read(&format!("# Top\n\n{block}\n\n## X\n"));
        assert_eq!(link(&out).as_deref(), Some("#top"));
        // No heading before it: the link text stays text, as on a page without headings.
        let out = read(&format!("{block}\n\n## X\n"));
        assert_eq!(link(&out), None);
        assert!(
            plain(match &out.document.body[0] {
                Block::Paragraph { inlines, .. } => inlines,
                other => panic!("{other:?}"),
            })
            .contains("to x")
        );
    }

    #[test]
    fn a_generated_html_note_label_never_takes_a_later_markdown_label() {
        // The note's id is no valid label, so the HTML reader names it `note-1`, which the
        // Markdown footnote after the block takes.
        let out = read(
            "<p>Html<a href=\"#n:1\" role=\"doc-noteref\">1</a>.</p>\
             <div id=\"n:1\" role=\"doc-footnote\"><p>Html note.</p></div>\n\n\
             Markdown[^note-1].\n\n[^note-1]: Markdown note.\n",
        );
        let refs: Vec<String> = all_inlines(&out.document.body)
            .into_iter()
            .filter_map(|i| match i {
                Inline::FootnoteRef { id } => Some(id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(refs.len(), 2, "{:?}", out.document.body);
        assert_eq!(refs[1], "note-1");
        assert_ne!(refs[0], "note-1");
        assert!(refs[0].starts_with("note-"), "{refs:?}");
    }

    #[test]
    fn an_html_h1_names_the_file_as_a_markdown_one_does() {
        let out = read("<h1 align=\"center\">Tool</h1>\n\n# Later\n");
        assert_eq!(out.document.properties.title.as_deref(), Some("Tool"));
    }

    #[test]
    fn details_written_in_one_block_is_a_folded_callout() {
        let out = read("<details>\n<summary>More</summary>\n<p>Hidden text.</p>\n</details>\n");
        let body = &out.document.body;
        assert!(html_codes(body).is_empty(), "{body:?}");
        match &body[..] {
            [
                Block::Callout {
                    kind: CalloutKind::Details,
                    title: Some(t),
                    folded: Some(true),
                    blocks,
                    ..
                },
            ] => {
                assert_eq!(t, "More");
                assert!(matches!(&blocks[..],
                    [Block::Paragraph { inlines, .. }] if plain(inlines) == "Hidden text."));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unbalanced_details_stays_code() {
        let out = read("<details>\n<summary>More</summary>\n\nBody text.\n\n</details>\n");
        let body = &out.document.body;
        assert_eq!(
            html_codes(body),
            ["<details>\n<summary>More</summary>", "</details>"]
        );
        assert!(
            matches!(&body[1], Block::Paragraph { inlines, .. } if plain(inlines) == "Body text.")
        );
    }

    #[test]
    fn comment_blocks_are_left_out_and_counted() {
        let out = read(
            "<!-- an author note -->\n\n# T\n\n<!-- one\ntwo --> <!-- three -->\n\n\
             <div>Kept<!-- not a block of its own --></div>\n",
        );
        let body = &out.document.body;
        assert!(html_codes(body).is_empty(), "{body:?}");
        assert_eq!(body.len(), 2, "{body:?}");
        assert!(matches!(&body[1], Block::Paragraph { inlines, .. } if plain(inlines) == "Kept"));
        let comments: Vec<_> = out
            .document
            .losses
            .iter()
            .filter(|l| l.what.contains("comment"))
            .collect();
        assert_eq!(comments.len(), 1, "{:?}", out.document.losses);
        assert_eq!(comments[0].what, "2 HTML comment blocks are not shown");
        assert_eq!(comments[0].severity, rezzer_model::Severity::Info);
        // One block: the count says so in the singular.
        let one = read("<!-- x -->\n");
        assert!(one.document.body.is_empty());
        assert_eq!(
            one.document.losses[0].what,
            "1 HTML comment block is not shown"
        );
    }

    #[test]
    fn two_html_blocks_number_pictures_on() {
        let text = format!(
            "<p><img src=\"{}\" alt=\"First\"></p>\n\nBetween.\n\n<p><img src=\"{}\" alt=\"Second\"></p>\n",
            png_data_url(16, 16),
            png_data_url(32, 32)
        );
        let out = read_extracting(&text);
        let ids: Vec<&str> = out.document.assets.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["pic1", "pic2"]);
        let blobs: Vec<&str> = out.blobs.iter().map(|b| b.asset.as_str()).collect();
        assert_eq!(blobs, ["pic1", "pic2"]);
        let media: Vec<&str> = all_blocks(&out.document.body)
            .into_iter()
            .filter_map(|b| match b {
                Block::Media { asset, .. } => Some(asset.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(media, ["pic1", "pic2"]);
    }

    #[test]
    fn br_and_single_img_inline() {
        let out = read(
            "One<br>two<br/>three <img src=\"a.png\" alt=\"A\" title=\"T\"> and <kbd>K</kbd>.\n",
        );
        let body = &out.document.body;
        let Block::Paragraph { inlines, .. } = &body[0] else {
            panic!("{body:?}");
        };
        assert_eq!(
            inlines
                .iter()
                .filter(|i| matches!(i, Inline::LineBreak))
                .count(),
            2,
            "{inlines:?}"
        );
        assert!(inlines.iter().any(|i| matches!(i,
            Inline::Image { target, alt, title: Some(t) } if target == "a.png" && alt == "A" && t == "T")));
        // Every other inline tag stays literal text.
        assert!(plain(inlines).contains("<kbd>K</kbd>"), "{inlines:?}");
        assert!(!plain(inlines).contains("<br"), "{inlines:?}");
    }

    #[test]
    fn an_html_note_never_takes_a_markdown_footnote_label() {
        // The Markdown footnote is defined after the HTML block that would take its label.
        let out = read(
            "<p>Html<a href=\"#n1\" role=\"doc-noteref\">1</a>.</p>\
             <div id=\"n1\" role=\"doc-footnote\"><p>Html note.</p></div>\n\n\
             Markdown[^N1].\n\n[^N1]: Markdown note.\n",
        );
        let body = &out.document.body;
        let refs: Vec<&str> = all_inlines(body)
            .into_iter()
            .filter_map(|i| match i {
                Inline::FootnoteRef { id } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(refs.len(), 2, "{body:?}");
        assert_eq!(refs[1], "N1");
        assert!(!refs[0].eq_ignore_ascii_case("n1"), "{refs:?}");
        // One Footnotes section at the end holds both definitions.
        let sections: Vec<&Block> = all_blocks(body)
            .into_iter()
            .filter(|b| matches!(b, Block::Section { title: Some(t), .. } if t == "Footnotes"))
            .collect();
        assert_eq!(sections.len(), 1, "{body:?}");
        let Some(Block::Section {
            title: Some(t),
            blocks,
            ..
        }) = body.last()
        else {
            panic!("{body:?}");
        };
        assert_eq!(t, "Footnotes");
        let labels: Vec<String> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Section {
                    anchor: Some(a), ..
                } => Some(a.0.to_ascii_lowercase()),
                _ => None,
            })
            .collect();
        assert_eq!(labels.len(), 2, "{labels:?}");
        assert_ne!(labels[0], labels[1]);
        assert!(labels.contains(&format!("fn:{}", refs[0].to_ascii_lowercase())));
    }

    #[test]
    fn an_html_heading_never_takes_a_markdown_heading_slug() {
        let out = read("# Intro\n\n<h2>Intro</h2>\n\n## Intro\n");
        let anchors = all_anchors(&out.document.body);
        assert_eq!(anchors, ["h:intro", "h:intro-1", "h:intro-2"]);
    }

    #[test]
    fn two_html_blocks_never_share_an_anchor() {
        let block = "<div><h2>Part</h2><p>See <a href=\"#t\">t</a> and the note\
                     <a href=\"#n\" role=\"doc-noteref\">1</a>.</p>\
                     <table id=\"t\"><caption>T</caption><tr><th>K</th><th>V</th></tr>\
                     <tr><th>a</th><td>1</td></tr></table>\
                     <table><tr><th>K</th><th>V</th></tr><tr><th>b</th><td>2</td></tr></table>\
                     <form><input name=\"q\"></form>\
                     <div id=\"n\" role=\"doc-footnote\"><p>Note.</p></div></div>";
        let text = format!("## Part\n\n{block}\n\n{block}\n\nText[^n].\n\n[^n]: Md.\n");
        let out = read(&text);
        let body = &out.document.body;
        assert!(html_codes(body).is_empty(), "{body:?}");
        let anchors = all_anchors(body);
        let mut seen = std::collections::BTreeSet::new();
        for a in &anchors {
            assert!(
                seen.insert(a.to_ascii_lowercase()),
                "{a} twice in {anchors:?}"
            );
        }
        // The second block numbers its table on past the first block's `table:2`.
        assert!(anchors.iter().any(|a| a == "table:3"), "{anchors:?}");
        for prefix in ["h:", "fn:", "id:", "field:", "table:"] {
            assert!(
                anchors.iter().filter(|a| a.starts_with(prefix)).count() >= 2,
                "{prefix} in {anchors:?}"
            );
        }
        let fields: Vec<&str> = out
            .document
            .facets
            .fields
            .iter()
            .map(|f| f.anchor.0.as_str())
            .collect();
        assert_eq!(fields.len(), 2, "{fields:?}");
        assert_ne!(fields[0], fields[1]);
    }

    #[test]
    fn an_in_page_link_to_a_markdown_heading_stays_a_link() {
        let out = read("<p align=\"center\"><a href=\"#install\">Install</a></p>\n\n## Install\n");
        let body = &out.document.body;
        assert!(
            all_inlines(body).iter().any(|i| matches!(i,
                Inline::Link { target, .. } if target == "#install")),
            "{body:?}"
        );
        assert!(out.document.losses.is_empty(), "{:?}", out.document.losses);
    }
}
