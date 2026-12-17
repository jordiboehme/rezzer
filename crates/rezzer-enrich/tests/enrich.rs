// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::time::Instant;

use rezzer_enrich::{EnrichOptions, enrich};
use rezzer_model::{
    Anchor, Annotation, Asset, Block, Cell, Confidence, Detection, Document, Edge, Entity,
    EntityProperty, Event, FormatId, Formula, Graph, HeadLink, Inline, Landmark, LinkStats, Loss,
    LossReason, Node, Page, PageCounts, PageDate, Parameter, PictureNote, Refresh, Role, Rule,
    SavedBy, SectionKind, Severity, SourceInfo, SourceUrl, Value,
};

fn doc() -> Document {
    Document::new(SourceInfo {
        path: None,
        name: "t.csv".into(),
        sha256: "00".into(),
        size: 1,
        format: FormatId::Csv,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "test".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: None,
    })
}

fn a(s: &str) -> Anchor {
    Anchor(s.into())
}

fn txt(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        emphasis: false,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    }
}

fn para(s: &str, anchor: Option<&str>) -> Block {
    Block::Paragraph {
        inlines: vec![txt(s)],
        role: None,
        anchor: anchor.map(a),
    }
}

fn formula(anchor: &str, refs: &[&str]) -> Formula {
    Formula {
        anchor: a(anchor),
        expression: "=A1".into(),
        dialect: "excel".into(),
        references: refs.iter().map(|r| a(r)).collect(),
        cached: None,
        role: None,
        pattern: None,
        latex: None,
        note: None,
        kind: None,
        range: None,
        original: None,
    }
}

fn sheet(name: &str, rows: usize, cols: usize) -> Block {
    Block::Section {
        kind: SectionKind::Sheet,
        title: Some(name.into()),
        anchor: Some(a(name)),
        blocks: vec![Block::Table {
            caption: None,
            header_rows: 1,
            role: None,
            rows: (0..rows)
                .map(|r| {
                    (0..cols)
                        .map(|c| {
                            let mut cell = Cell::new(vec![txt("x")]);
                            cell.anchor =
                                Some(a(&format!("{name}!{}{}", (b'A' + c as u8) as char, r + 1)));
                            cell
                        })
                        .collect()
                })
                .collect(),
            alignments: vec![],
            anchor: None,
            layout: None,
        }],
    }
}

fn only(disabled: &[&str]) -> EnrichOptions {
    // Helper: disable everything except what the test names is not needed; plain options.
    EnrichOptions {
        disabled: disabled.iter().map(|s| (*s).to_string()).collect(),
    }
}

#[test]
fn dangling_reference_becomes_loss() {
    let mut d = doc();
    d.body = vec![para("hello", Some("p1"))];
    d.facets.annotations.push(Annotation {
        kind: "comment".into(),
        author: None,
        date: None,
        anchor: Some(a("p1")),
        quoted: None,
        body: vec![],
        replies: vec![],
        resolved: None,
    });
    d.facets.annotations.push(Annotation {
        kind: "comment".into(),
        author: None,
        date: None,
        anchor: Some(a("gone")),
        quoted: None,
        body: vec![],
        replies: vec![],
        resolved: None,
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.losses.len(), 1, "{:?}", d.losses);
    let l = &d.losses[0];
    assert_eq!(l.what, "reference to gone not found");
    // A broken reference is no content left unread: uncertain, not damaged.
    assert_eq!(l.why, LossReason::Uncertain);
    assert_eq!(l.severity, Severity::Warning);
}

#[test]
fn references_resolve_through_every_anchor_place() {
    let mut d = doc();
    d.body = vec![
        sheet("Costs", 2, 2),
        Block::Quote {
            blocks: vec![Block::Paragraph {
                inlines: vec![Inline::Link {
                    target: "x".into(),
                    title: None,
                    internal: false,
                    wiki: false,
                    inlines: vec![Inline::AnchorMark { anchor: a("deep") }],
                }],
                role: None,
                anchor: None,
            }],
            cite: None,
            kind: None,
            anchor: Some(a("q1")),
        },
    ];
    d.facets.graphs.push(Graph {
        id: "g".into(),
        kind: "feature-tree".into(),
        nodes: vec![Node {
            id: "n".into(),
            label: "N".into(),
            kind: None,
            anchor: Some(a("q1")),
        }],
        edges: vec![],
    });
    d.facets.formulas = vec![
        formula(
            "Costs!B2",
            &["Costs!A1", "Costs!A:A", "Costs!A1:B2", "'Costs'!A1"],
        ),
        formula("Costs!C9", &["deep", "q1"]),
    ];
    d.facets.timeline.push(Event {
        time: None,
        actor: None,
        kind: "note".into(),
        anchor: Some(a("deep")),
        text: None,
    });
    enrich(&mut d, &only(&[]));
    assert!(d.losses.is_empty(), "{:?}", d.losses);

    // A range on an unknown sheet is not resolved.
    d.facets.formulas.push(formula("Costs!A1", &["Other!A:A"]));
    enrich(&mut d, &only(&[]));
    assert_eq!(d.losses.len(), 1);
    assert_eq!(d.losses[0].what, "reference to Other!A:A not found");
}

#[test]
fn unresolved_references_are_capped() {
    let mut d = doc();
    d.body = vec![para("x", Some("p1"))];
    let refs: Vec<String> = (0..250).map(|i| format!("missing{i}")).collect();
    let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
    d.facets.formulas = vec![formula("p1", &refs)];
    enrich(&mut d, &only(&[]));
    assert_eq!(d.losses.len(), 101);
    assert!(d.losses[100].what.contains("150"), "{:?}", d.losses[100]);
}

const GERMAN: &str = "Dies ist ein längerer deutscher Text über die Entwicklung der Software in \
    den letzten Jahren. Die Anwendung liest viele Dateien und macht daraus Wissen für Agenten, \
    damit sie die Inhalte besser verstehen können. Das Ergebnis ist ein klarer Text.";

#[test]
fn language_detected_for_german_text() {
    let mut d = doc();
    d.body = vec![para(GERMAN, None)];
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language.as_deref(), Some("de"));
}

#[test]
fn language_not_set_for_short_text() {
    let mut d = doc();
    d.body = vec![para("Das ist kurz.", None)];
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language, None);
}

#[test]
fn language_kept_when_already_set() {
    let mut d = doc();
    d.properties.language = Some("fr".into());
    d.body = vec![para(GERMAN, None)];
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language.as_deref(), Some("fr"));
}

#[test]
fn overview_lists_sections_and_counts() {
    let mut d = doc();
    d.properties.created = Some(Value::Date {
        value: "2026-01-01".into(),
    });
    d.properties.modified = Some(Value::DateTime {
        value: "2026-02-03T04:05:06Z".into(),
    });
    d.body = vec![
        sheet("Input", 10, 3),
        sheet("Calc", 4, 2),
        Block::Section {
            kind: SectionKind::Chapter,
            title: None,
            anchor: None,
            blocks: vec![para("a", None), para("b", None)],
        },
        Block::Media {
            asset: "img1".into(),
            alt: None,
            anchor: None,
        },
    ];
    d.assets.push(Asset {
        id: "img1".into(),
        path: None,
        sha256: "00".into(),
        mime: "image/png".into(),
        caption: None,
        alt: None,
        needs_vision: false,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    });
    d.facets.formulas = vec![formula("Calc!A1", &["Input!A1", "Input!B2"])];
    d.facets.graphs.push(Graph {
        id: "l".into(),
        kind: "link".into(),
        nodes: vec![],
        edges: vec![Edge {
            from: "a".into(),
            to: "b".into(),
            kind: "links_to".into(),
            anchor: None,
        }],
    });
    d.facets.timeline.push(Event {
        time: None,
        actor: None,
        kind: "save".into(),
        anchor: None,
        text: None,
    });
    d.losses.push(Loss {
        location: "x".into(),
        what: "y".into(),
        why: LossReason::Unsupported,
        severity: Severity::Warning,
    });
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    assert_eq!(o.parts.len(), 3);
    assert_eq!(o.parts[0].name, "Input");
    assert_eq!(o.parts[0].kind, "sheet");
    // Ten table rows, one of them the header.
    assert_eq!(o.parts[0].size, "9 rows x 3 columns");
    assert_eq!(o.parts[0].role, Some(Role::Input));
    assert!(o.parts[0].reads.is_empty());
    assert_eq!(o.parts[1].role, Some(Role::Result));
    assert_eq!(o.parts[1].reads, vec!["Input".to_string()]);
    assert_eq!(o.parts[2].name, "Part 3");
    assert_eq!(o.parts[2].kind, "chapter");
    assert_eq!(o.parts[2].size, "2 paragraphs");
    assert_eq!(o.parts[2].role, None);
    let facts: Vec<(&str, &str)> = o
        .facts
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        facts,
        vec![
            ("Formulas", "1"),
            ("Graphs", "1"),
            ("Links", "1"),
            ("Images", "1"),
            ("Changes", "1"),
            ("Not read", "1"),
            ("Last changed", "2026-02-03T04:05:06Z"),
        ]
    );
}

#[test]
fn overview_counts_one_picture_at_several_places_once_more() {
    // One picture at three places and one at one: four images, two distinct.
    let mut d = doc();
    let place = |asset: &str| Block::Media {
        asset: asset.into(),
        alt: None,
        anchor: None,
    };
    d.body = vec![place("logo"), place("logo"), place("chart"), place("logo")];
    for id in ["logo", "chart"] {
        d.assets.push(Asset {
            id: id.into(),
            path: None,
            sha256: "00".into(),
            mime: "image/png".into(),
            caption: None,
            alt: None,
            needs_vision: false,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        });
    }
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    let images = o.facts.iter().find(|(k, _)| k == "Images").map(|(_, v)| v);
    assert_eq!(images.map(String::as_str), Some("4 (2 distinct)"));
}

#[test]
fn overview_counts_no_picture_that_shows_a_block_of_the_text() {
    // A picture of a region of text kept as laid out is no image of the file: it shows a
    // block. The picture of the file beside it is counted.
    let mut d = doc();
    let place = |asset: &str| Block::Media {
        asset: asset.into(),
        alt: None,
        anchor: None,
    };
    d.body = vec![place("chart"), place("page-1-region-1")];
    for (id, shows) in [("chart", None), ("page-1-region-1", Some("p1:b1"))] {
        d.assets.push(Asset {
            id: id.into(),
            path: None,
            sha256: "00".into(),
            mime: "image/png".into(),
            caption: None,
            alt: None,
            needs_vision: shows.is_some(),
            codes: Vec::new(),
            code_unread: false,
            shows: shows.map(|a| Anchor(a.into())),
            vision_note: None,
        });
    }
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    let images = o.facts.iter().find(|(k, _)| k == "Images").map(|(_, v)| v);
    assert_eq!(images.map(String::as_str), Some("1"));
}

#[test]
fn last_changed_falls_back_to_created() {
    let mut d = doc();
    d.properties.created = Some(Value::Date {
        value: "2026-01-01".into(),
    });
    d.body = vec![para("x", None)];
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    assert_eq!(
        o.facts,
        vec![("Last changed".to_string(), "2026-01-01".to_string())]
    );
}

#[test]
fn disabled_pass_is_skipped() {
    let mut d = doc();
    d.body = vec![para(GERMAN, None)];
    enrich(&mut d, &only(&["language", "overview"]));
    assert_eq!(d.properties.language, None);
    assert!(d.overview.is_none());
    enrich(&mut d, &only(&["anchors", "overview"]));
    assert_eq!(d.properties.language.as_deref(), Some("de"));
    let mut d2 = doc();
    d2.facets.formulas = vec![formula("zz", &[])];
    enrich(&mut d2, &only(&["anchors"]));
    assert!(d2.losses.is_empty());
}

#[test]
fn big_document_takes_linear_work() {
    let mut d = doc();
    d.body = (0..100_000)
        .map(|i| {
            para(
                &format!("Paragraph number {i} of the big test document."),
                Some(&format!("p{i}")),
            )
        })
        .collect();
    d.facets.formulas = (0..1000)
        .map(|i| formula(&format!("p{i}"), &["p5", "nope"]))
        .collect();
    let before = rezzer_enrich::work_steps();
    let start = Instant::now();
    enrich(&mut d, &only(&[]));
    let took = start.elapsed();
    let steps = before.zip(rezzer_enrich::work_steps()).map(|(b, a)| a - b);
    // The steps of the passes ([`rezzer_enrich::work_steps`], debug builds), measured once
    // (2026-10-27, debug build, `--no-capture`) with half again as margin: 607,764, a few
    // for each block and inline and one for each anchor. A pass that walked the body again for each
    // of the 2,000 references would take 200 million and more. The wall time is only a
    // safety stop.
    const STEPS: u64 = 607_764;
    eprintln!("big document: {steps:?} steps in {took:?}");
    if cfg!(debug_assertions) {
        assert!(
            steps.is_some_and(|n| (STEPS / 2..=STEPS + STEPS / 2).contains(&n)),
            "{steps:?} steps, measured {STEPS}"
        );
    } else {
        assert_eq!(steps, None);
    }
    assert!(took.as_secs() < 60, "{took:?}");
    assert_eq!(d.losses.len(), 101);
}

#[test]
fn dangling_node_anchor_becomes_loss() {
    let mut d = doc();
    d.body = vec![para("x", Some("h:intro"))];
    d.facets.graphs.push(Graph {
        id: "g".into(),
        kind: "link".into(),
        nodes: vec![
            Node {
                id: "a".into(),
                label: "A".into(),
                kind: None,
                anchor: Some(a("h:intro")),
            },
            Node {
                id: "b".into(),
                label: "B".into(),
                kind: None,
                anchor: Some(a("h:gone")),
            },
        ],
        edges: vec![],
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.losses.len(), 1, "{:?}", d.losses);
    assert_eq!(d.losses[0].what, "reference to h:gone not found");
}

#[test]
fn enrich_is_idempotent() {
    let mut d = doc();
    d.body = vec![para(GERMAN, Some("p1")), sheet("S", 2, 2)];
    let refs: Vec<String> = (0..150).map(|i| format!("missing{i}")).collect();
    let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
    d.facets.formulas = vec![formula("p1", &refs)];
    enrich(&mut d, &only(&[]));
    let once = d.clone();
    enrich(&mut d, &only(&[]));
    assert_eq!(d, once);
}

#[test]
fn numeric_table_gets_no_language() {
    let mut d = doc();
    let rows: Vec<Vec<Cell>> = std::iter::once(vec!["Year", "Total", "Gas Fuel", "Liquid Fuel"])
        .chain(std::iter::repeat_n(
            vec!["1999", "6.5e3", "2025-01-02", "A12-B7"],
            300,
        ))
        .map(|r| r.into_iter().map(|c| Cell::new(vec![txt(c)])).collect())
        .collect();
    d.body = vec![Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows,
        alignments: vec![],
        anchor: None,
        layout: None,
    }];
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language, None);
}

#[test]
fn links_fact_counts_only_links_to_edges() {
    let mut d = doc();
    d.body = vec![para("x", None)];
    let edge = |kind: &str| Edge {
        from: "a".into(),
        to: "b".into(),
        kind: kind.into(),
        anchor: None,
    };
    d.facets.graphs.push(Graph {
        id: "l".into(),
        kind: "link".into(),
        nodes: vec![],
        edges: vec![edge("links_to"), edge("embeds"), edge("links_to")],
    });
    enrich(&mut d, &only(&[]));
    let facts = d.overview.unwrap().facts;
    assert!(
        facts.contains(&("Links".to_string(), "2".to_string())),
        "{facts:?}"
    );
}

#[test]
fn footnote_wrapper_is_not_a_part() {
    let mut d = doc();
    let note = Block::Section {
        kind: SectionKind::Part,
        title: None,
        anchor: Some(a("fn:1")),
        blocks: vec![para("note", None)],
    };
    d.body = vec![
        Block::Section {
            kind: SectionKind::Chapter,
            title: Some("Main".into()),
            anchor: None,
            blocks: vec![para("x", None)],
        },
        Block::Section {
            kind: SectionKind::Other,
            title: Some("Footnotes".into()),
            anchor: None,
            blocks: vec![note],
        },
    ];
    enrich(&mut d, &only(&[]));
    let parts = d.overview.unwrap().parts;
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert_eq!(parts[0].name, "Main");
}

#[test]
fn odd_sheet_names_resolve() {
    for name in ["a!b.csv", "'q.csv", "it's data", "my data"] {
        let mut d = doc();
        d.body = vec![sheet(name, 2, 2)];
        d.facets.formulas = vec![formula(
            &format!("{name}!B2"),
            &[&format!("{name}!A:A"), &format!("{name}!A1:B2")],
        )];
        enrich(&mut d, &only(&[]));
        assert!(d.losses.is_empty(), "{name}: {:?}", d.losses);
    }
}

#[test]
fn parts_are_linked_by_id_not_name() {
    let mut d = doc();
    let sec = |anchor: &str| Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Same".into()),
        anchor: Some(a(anchor)),
        blocks: vec![para("x", Some(&format!("{anchor}!A1")))],
    };
    d.body = vec![sec("s1"), sec("s2")];
    d.facets.formulas = vec![formula("s2!A1", &["s1!A1"])];
    enrich(&mut d, &only(&[]));
    let parts = d.overview.unwrap().parts;
    assert_eq!(parts[0].id, "s1");
    assert_eq!(parts[1].reads, vec!["s1".to_string()]);
    assert!(parts[0].reads.is_empty());
}

fn read_csv(bytes: &[u8]) -> Document {
    use rezzer_model::{Bytes, ReadOptions, Reader, Source};
    let source = Source {
        path: None,
        name: "data.csv".into(),
        mime: None,
        bytes: Bytes::Owned(std::sync::Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Csv,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "csv".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    rezzer_read_csv::CsvReader
        .read(
            &source,
            &ReadOptions::default(),
            &rezzer_limits::Budget::new(rezzer_limits::Limits::default()),
        )
        .document
}

#[test]
fn csv_columns_summary_does_not_set_a_language() {
    let names = [
        "Year",
        "Total",
        "Gas Fuel",
        "Liquid Fuel",
        "Solid Fuel",
        "Cement",
        "Flaring",
        "Per Capita",
        "Bunker Fuels",
        "Gas Flaring",
        "Coal Burning",
        "Oil Burning",
    ];
    let mut csv = names.join(",");
    csv.push('\n');
    for y in 1900..2100 {
        let row: Vec<String> = (0..names.len())
            .map(|c| format!("{}.{}", y * (c + 1), c % 7))
            .collect();
        csv.push_str(&row.join(","));
        csv.push('\n');
    }
    let mut d = read_csv(csv.as_bytes());
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language, None);
}

#[test]
fn csv_of_english_sentences_is_english() {
    let mut csv = String::from("id,text\n");
    for i in 0..12 {
        csv.push_str(&format!(
            "{i},\"The quick brown fox jumps over the lazy dog while the weather stays warm and everybody enjoys the long afternoon.\"\n"
        ));
    }
    let mut d = read_csv(csv.as_bytes());
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language.as_deref(), Some("en"));
}

fn custom_number(d: &mut Document, key: &str, n: f64) {
    d.properties
        .custom
        .insert(key.into(), rezzer_model::Value::number(n, None));
}

#[test]
fn a_single_sheet_takes_its_size_from_the_reader() {
    let mut d = doc();
    d.body.push(sheet("data", 11, 4));
    custom_number(&mut d, "rows", 30_000.0);
    custom_number(&mut d, "columns", 6.0);
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    assert_eq!(o.parts[0].size, "30000 rows x 6 columns (10 shown)");
}

#[test]
fn a_sheet_with_every_row_shown_has_no_shown_note() {
    let mut d = doc();
    d.body.push(sheet("data", 10, 9));
    custom_number(&mut d, "rows", 9.0);
    custom_number(&mut d, "columns", 9.0);
    enrich(&mut d, &only(&[]));
    assert_eq!(d.overview.unwrap().parts[0].size, "9 rows x 9 columns");
}

#[test]
fn a_summary_table_is_not_the_sheet_data() {
    // After a time cut the sheet holds only the reader's Columns table.
    let mut d = doc();
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("data".into()),
        anchor: Some(a("data")),
        blocks: vec![Block::Table {
            caption: Some("Columns".into()),
            header_rows: 1,
            role: Some("summary".into()),
            rows: vec![vec![Cell::new(vec![txt("Column")])]; 5],
            alignments: vec![],
            anchor: None,
            layout: None,
        }],
    });
    custom_number(&mut d, "rows", 4094.0);
    custom_number(&mut d, "columns", 2.0);
    enrich(&mut d, &only(&[]));
    assert_eq!(
        d.overview.unwrap().parts[0].size,
        "4094 rows x 2 columns (none shown)"
    );
}

#[test]
fn workbook_names_and_external_references_resolve() {
    use rezzer_model::FormulaKind;
    let mut d = doc();
    d.body = vec![sheet("S", 1, 1), sheet("'My T'", 1, 1)];
    let mut gg = formula("name:gg", &["S!A1"]);
    gg.kind = Some(FormulaKind::Name);
    let mut twice = formula("name:S!twice", &[]);
    twice.kind = Some(FormulaKind::Lambda);
    d.facets.formulas = vec![
        gg,
        twice,
        formula(
            "S!A1",
            &[
                "name:gg",
                "name:S!twice",
                "ext:[1]Sheet1!A1",
                "ext:[2]!fn",
                "S:'My T'!A1:B2",
                "'S:My T'!B5",
            ],
        ),
    ];
    enrich(&mut d, &only(&[]));
    assert!(d.losses.is_empty(), "{:?}", d.losses);

    // A name the workbook does not define stays a loss, also when a cell formula has it as
    // its own anchor.
    d.facets
        .formulas
        .push(formula("S!A1", &["name:zz", "S:Other!A1"]));
    d.facets.formulas.push(formula("name:cell", &[]));
    enrich(&mut d, &only(&[]));
    let what: Vec<_> = d.losses.iter().map(|l| l.what.as_str()).collect();
    assert_eq!(
        what,
        [
            "reference to name:zz not found",
            "reference to S:Other!A1 not found",
            "reference to name:cell not found"
        ]
    );
}

#[test]
fn parameter_rule_and_formula_range_anchors_are_checked() {
    use rezzer_model::FormulaKind;
    let mut d = doc();
    d.body = vec![sheet("S", 2, 2)];
    let mut gg = formula("name:gg", &[]);
    gg.kind = Some(FormulaKind::Name);
    let mut spill = formula("S!A1", &[]);
    spill.range = Some(a("S!A1:B2"));
    d.facets.formulas = vec![gg, spill];
    let param = |anchor: &str| Parameter {
        anchor: a(anchor),
        name: None,
        label: None,
        value: Some(Value::number(1.0, None)),
        unit: None,
        unit_source: None,
        read_by: 1,
        path: Vec::new(),
    };
    let rule = |anchor: &str| Rule {
        kind: "validation".into(),
        anchor: a(anchor),
        detail: "whole number".into(),
        formulas: vec![],
        message: None,
    };
    d.facets.parameters = vec![param("S!B1"), param("name:gg")];
    d.facets.rules = vec![rule("S!A1:A2 B1:B2")];
    enrich(&mut d, &only(&[]));
    assert!(d.losses.is_empty(), "{:?}", d.losses);

    let mut gone = formula("S!B2", &[]);
    gone.range = Some(a("Gone!A1:A3"));
    d.facets.formulas.push(gone);
    d.facets.parameters.push(param("Gone!C3"));
    d.facets.rules.push(Rule {
        kind: "conditional-format".into(),
        ..rule("Lost!A1:A9")
    });
    enrich(&mut d, &only(&[]));
    let found: Vec<_> = d
        .losses
        .iter()
        .map(|l| (l.location.as_str(), l.what.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("S!B2", "reference to Gone!A1:A3 not found"),
            ("parameter", "reference to Gone!C3 not found"),
            (
                "rule (conditional-format)",
                "reference to Lost!A1:A9 not found"
            ),
        ]
    );
}

#[test]
fn workbook_overview_counts() {
    let mut d = doc();
    d.source.format = FormatId::Xlsx;
    let hidden = |name: &str, state: &str| Block::Section {
        kind: SectionKind::Sheet,
        title: Some(name.into()),
        anchor: Some(a(name)),
        blocks: vec![Block::Paragraph {
            inlines: vec![Inline::Status {
                text: state.into(),
                color: rezzer_model::StatusColor::Grey,
            }],
            role: Some("status".into()),
            anchor: None,
        }],
    };
    d.body = vec![
        sheet("Input", 3, 2),
        sheet("Calc", 3, 2),
        hidden("Old", "hidden"),
        hidden("Secret", "very hidden"),
    ];
    let with = |f: Formula, role: Option<Role>, pattern: Option<&str>| Formula {
        role,
        pattern: pattern.map(Into::into),
        kind: Some(rezzer_model::FormulaKind::Cell),
        ..f
    };
    d.facets.formulas = vec![
        with(formula("Calc!A1", &["Input!A1"]), Some(Role::Result), None),
        with(
            formula("Calc!A2", &["Input!A2"]),
            Some(Role::Intermediate),
            Some("p1"),
        ),
        with(
            formula("Calc!A3", &["Input!A3"]),
            Some(Role::Intermediate),
            Some("p1"),
        ),
        Formula {
            kind: Some(rezzer_model::FormulaKind::Name),
            ..formula("name:rate", &["Input!A1"])
        },
        Formula {
            kind: Some(rezzer_model::FormulaKind::Lambda),
            ..formula("name:Twice", &[])
        },
    ];
    d.facets.parameters = vec![rezzer_model::Parameter {
        anchor: a("Input!A1"),
        name: None,
        label: None,
        value: None,
        unit: None,
        unit_source: None,
        read_by: 1,
        path: Vec::new(),
    }];
    d.facets.annotations = vec![Annotation {
        kind: "comment".into(),
        author: None,
        date: None,
        anchor: Some(a("Calc!A1")),
        quoted: None,
        body: vec![txt("check")],
        replies: Vec::new(),
        resolved: None,
    }];
    let embedded = |kind: &str| rezzer_model::Embedded {
        text: None,
        kind: kind.into(),
        name: "x".into(),
        detail: None,
        target: None,
    };
    d.facets.embedded = vec![
        embedded("external-workbook"),
        embedded("add-in"),
        embedded("macro"),
    ];
    d.facets.graphs.push(Graph {
        id: "dependencies".into(),
        kind: "dependency".into(),
        nodes: vec![],
        edges: vec![],
    });
    enrich(&mut d, &only(&[]));
    let facts: Vec<(String, String)> = d.overview.expect("overview").facts;
    let facts: Vec<(&str, &str)> = facts
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        facts,
        vec![
            ("Sheets", "4 (hidden: Old, Secret)"),
            ("Formulas", "3"),
            ("Patterns", "1"),
            ("Parameters", "1"),
            ("Results", "1"),
            ("Names", "2"),
            ("Comments", "1"),
            ("External links", "2"),
            ("Embedded", "3"),
        ]
    );
}

#[test]
fn pages_fact_and_no_page_parts() {
    use rezzer_model::{Embedded, FormField, Signature};
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    let page = |n: u32| Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(a(&format!("p{n}"))),
        blocks: vec![para("text", Some(&format!("p{n}:b1")))],
    };
    d.body = vec![
        Block::Section {
            kind: SectionKind::Other,
            title: Some("Outline".into()),
            anchor: Some(a("outline")),
            blocks: vec![para("Intro, page 1", None)],
        },
        page(1),
        page(2),
        page(3),
    ];
    d.facets.fields = vec![FormField {
        anchor: a("field:Name"),
        name: "Name".into(),
        label: None,
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: None,
        role: Some(Role::Input),
        format: None,
        calc_order: None,
        actions: Vec::new(),
        flags: Vec::new(),
        options: Vec::new(),
        pages: vec![1],
        group: None,
    }];
    d.facets.signatures = vec![Signature {
        anchor: None,
        kind: "usage-rights".into(),
        signer: None,
        date: None,
        reason: None,
        location: None,
        sub_filter: None,
        covers_whole_file: true,
        later_revisions: 0,
    }];
    let script = |name: &str| Embedded {
        kind: "script".into(),
        name: name.into(),
        detail: Some("javascript".into()),
        target: None,
        text: Some("x".into()),
    };
    d.facets.embedded = vec![script("document"), script("open")];
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    let names: Vec<&str> = o.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Outline"]);
    let fact = |label: &str| {
        o.facts
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(fact("Pages"), Some("3"));
    assert_eq!(fact("Form fields"), Some("1"));
    assert_eq!(fact("Signatures"), Some("1"));
    assert_eq!(fact("Scripts"), Some("2"));
    // Scripts are not counted again as embedded objects.
    assert_eq!(fact("Embedded"), None);
    assert_eq!(o.facts[0].0, "Pages");
    // A document without pages, fields, signatures or scripts has none of these facts.
    let mut plain = doc();
    plain.body = vec![para("x", None)];
    enrich(&mut plain, &only(&[]));
    let facts = plain.overview.map(|o| o.facts).unwrap_or_default();
    for label in ["Pages", "Form fields", "Signatures", "Scripts"] {
        assert!(facts.iter().all(|(l, _)| l != label), "{facts:?}");
    }
}

#[test]
fn form_field_anchors_and_their_parents_resolve() {
    use rezzer_model::FormField;
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.facets.fields = vec![FormField {
        anchor: a("field:items.0"),
        name: "items.0".into(),
        label: None,
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: None,
        role: Some(Role::Result),
        format: None,
        calc_order: None,
        actions: Vec::new(),
        flags: Vec::new(),
        options: Vec::new(),
        pages: Vec::new(),
        group: None,
    }];
    let mut f = formula(
        "field:items.0",
        &["field:items", "field:items.0", "field:other"],
    );
    f.dialect = "pdf-js".into();
    d.facets.formulas = vec![f];
    enrich(&mut d, &only(&[]));
    let missing: Vec<&str> = d.losses.iter().map(|l| l.what.as_str()).collect();
    assert_eq!(missing, ["reference to field:other not found"]);
}

#[test]
fn deep_dotted_field_names_resolve_quickly() {
    use rezzer_model::FormField;
    // One field whose full name is about 1 MB of `a.` parts, read by a formula that names it
    // and many of its parents.
    let name = "a.".repeat(500_000) + "z";
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.facets.fields = vec![FormField {
        anchor: a(&format!("field:{name}")),
        name: name.clone(),
        label: None,
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: None,
        role: Some(Role::Input),
        format: None,
        calc_order: None,
        actions: Vec::new(),
        flags: Vec::new(),
        options: Vec::new(),
        pages: Vec::new(),
        group: None,
    }];
    let refs: Vec<String> = (1..200)
        .map(|k| format!("field:{}", &name[..name.len() - 2 * k - 2]))
        .chain([format!("field:{name}")])
        .collect();
    let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
    let mut f = formula(&format!("field:{name}"), &refs);
    f.dialect = "pdf-js".into();
    d.facets.formulas = vec![f];
    // Every parent is found by a search in the sorted field names. Taking each of the 500,000
    // parents of the name as an anchor of its own would copy about 250 GB, which does not
    // end in any time, so the end of the call is the proof; the empty losses show every
    // reference resolved. The wall time is only a safety stop (the whole test took 143 ms on
    // 2026-10-27, load average 37).
    let start = Instant::now();
    enrich(&mut d, &only(&[]));
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    assert!(d.losses.is_empty(), "{:?}", d.losses.len());
}

#[test]
fn references_to_fields_the_form_did_not_keep_are_said_once() {
    let mut d = doc();
    d.source.format = FormatId::Pdf;
    d.losses.push(Loss {
        location: "form".into(),
        what: "5 of 9 form fields are not kept, from field \"e\" on: room".into(),
        why: LossReason::Limit,
        severity: Severity::Warning,
    });
    let mut f = formula("field:a", &["field:e", "field:f"]);
    f.dialect = "pdf-js".into();
    let mut g = formula("field:b", &["field:g"]);
    g.dialect = "pdf-js".into();
    d.facets.formulas = vec![f, g];
    enrich(&mut d, &only(&[]));
    let said: Vec<&str> = d.losses[1..].iter().map(|l| l.what.as_str()).collect();
    assert_eq!(
        said,
        [
            "5 references point at form fields that were not kept (the form was cut), the first from field:a"
        ]
    );
}

/// A sheet table with a layout of this kind.
fn region(name: &str, kind: rezzer_model::LayoutKind, rows: usize, cols: usize) -> Block {
    let Block::Section { mut blocks, .. } = sheet(name, rows, cols) else {
        unreachable!()
    };
    let mut table = blocks.remove(0);
    if let Block::Table { layout, .. } = &mut table {
        *layout = Some(Box::new(rezzer_model::TableLayout {
            kind,
            key: format!("{name}!A1"),
            range: "A1".into(),
            data: None,
            header_rows: Vec::new(),
            header_paths: Vec::new(),
            label_cols: 0,
            total_columns: Vec::new(),
            certainty: rezzer_model::Certainty::Rule,
            found_by: Vec::new(),
            unsure: Vec::new(),
            rows: Vec::new(),
            hidden_header: false,
        }));
    }
    table
}

#[test]
fn reader_totals_count_the_rows_of_every_region() {
    use rezzer_model::LayoutKind;
    // A CSV split into two tables by a blank line: every region's data rows are shown.
    let two = || Block::Section {
        kind: SectionKind::Sheet,
        title: Some("data".into()),
        anchor: Some(a("data")),
        blocks: vec![
            region("data", LayoutKind::Table, 4, 2),
            region("data", LayoutKind::Table, 5, 2),
        ],
    };
    let mut d = doc();
    d.body.push(two());
    custom_number(&mut d, "rows", 7.0);
    custom_number(&mut d, "columns", 2.0);
    enrich(&mut d, &only(&[]));
    assert_eq!(
        d.overview.unwrap().parts[0].size,
        "7 rows x 2 columns, 2 regions"
    );
    // Rows the reader did not show are still noted.
    let mut d = doc();
    d.body.push(two());
    custom_number(&mut d, "rows", 10.0);
    custom_number(&mut d, "columns", 2.0);
    enrich(&mut d, &only(&[]));
    assert_eq!(
        d.overview.unwrap().parts[0].size,
        "10 rows x 2 columns (7 shown), 2 regions"
    );
}

#[test]
fn sheet_size_counts_regions() {
    use rezzer_model::LayoutKind;
    let mut d = doc();
    // A title, a list of pairs, then the first table: its data rows and columns, and the
    // regions counted.
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Report".into()),
        anchor: Some(a("Report")),
        blocks: vec![
            region("Report", LayoutKind::Title, 0, 0),
            region("Report", LayoutKind::KeyValue, 5, 2),
            region("Report", LayoutKind::Table, 8, 3),
            region("Report", LayoutKind::Table, 20, 9),
        ],
    });
    // One table region only: the size as before, no region count.
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Data".into()),
        anchor: Some(a("Data")),
        blocks: vec![region("Data", LayoutKind::Table, 4, 2)],
    });
    // No table region: the regions are counted.
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("Notes".into()),
        anchor: Some(a("Notes")),
        blocks: vec![
            region("Notes", LayoutKind::Text, 3, 1),
            region("Notes", LayoutKind::KeyValue, 2, 2),
        ],
    });
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    assert_eq!(o.parts[0].size, "7 rows x 3 columns, 4 regions");
    assert_eq!(o.parts[1].size, "3 rows x 2 columns");
    assert_eq!(o.parts[2].size, "2 regions");
}

#[test]
fn not_read_counts_every_loss_but_uncertain_ones() {
    let mut d = doc();
    d.body.push(sheet("Data", 3, 2));
    let loss = |why, severity| Loss {
        location: "Data!A1:B3".into(),
        what: "w".into(),
        why,
        severity,
    };
    // An unsure region is read, only not sure: listed, not counted as not read. A feature a
    // reader does not read counts at any severity.
    d.losses.push(loss(LossReason::Uncertain, Severity::Info));
    d.losses
        .push(loss(LossReason::Uncertain, Severity::Warning));
    d.losses.push(loss(LossReason::Unsupported, Severity::Info));
    d.losses.push(loss(LossReason::Damaged, Severity::Info));
    d.losses.push(loss(LossReason::Limit, Severity::Warning));
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    let not_read = o
        .facts
        .iter()
        .find(|(k, _)| k == "Not read")
        .map(|(_, v)| v.as_str());
    assert_eq!(not_read, Some("3"));
    assert_eq!(d.losses.len(), 5, "every loss stays listed");

    let mut d = doc();
    d.body.push(sheet("Data", 3, 2));
    d.losses.push(loss(LossReason::Uncertain, Severity::Info));
    enrich(&mut d, &only(&[]));
    let o = d.overview.expect("overview");
    assert!(
        !o.facts.iter().any(|(k, _)| k == "Not read"),
        "{:?}",
        o.facts
    );
}

#[test]
fn generated_sheet_headings_are_not_sampled_for_the_language() {
    // A sheet whose only English words are the region headings Rezzer generates (no anchor).
    let mut blocks = Vec::new();
    for i in 0..40 {
        blocks.push(Block::Heading {
            level: 3,
            inlines: vec![txt(&format!("Label and value pairs A{i}:B{i}"))],
            anchor: None,
        });
        blocks.push(Block::Heading {
            level: 3,
            inlines: vec![txt(&format!("Table with the rows of the text A{i}:C{i}"))],
            anchor: None,
        });
    }
    let mut d = doc();
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("S".into()),
        anchor: Some(a("S")),
        blocks: blocks.clone(),
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language, None);
    // A sheet section inside another section: its generated headings are left out too.
    let mut d = doc();
    d.body.push(Block::Section {
        kind: SectionKind::Part,
        title: Some("P".into()),
        anchor: None,
        blocks: vec![Block::Section {
            kind: SectionKind::Sheet,
            title: Some("S".into()),
            anchor: Some(a("S")),
            blocks: blocks.clone(),
        }],
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language, None);
    // The same headings in a chapter are the author's text.
    let mut d = doc();
    d.body.push(Block::Section {
        kind: SectionKind::Chapter,
        title: Some("C".into()),
        anchor: None,
        blocks,
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language.as_deref(), Some("en"));
    // Author text with an anchor in a sheet, such as a caption name or a caption row, counts.
    let mut d = doc();
    d.body.push(Block::Section {
        kind: SectionKind::Sheet,
        title: Some("S".into()),
        anchor: Some(a("S")),
        blocks: vec![Block::Heading {
            level: 3,
            inlines: vec![txt(GERMAN)],
            anchor: Some(a("name:Prices")),
        }],
    });
    enrich(&mut d, &only(&[]));
    assert_eq!(d.properties.language.as_deref(), Some("de"));
}

// The facts of a web page (spec 19.2): the `page` facet in the Overview.

fn field_mark(anchor: &str) -> Block {
    Block::Paragraph {
        inlines: vec![Inline::AnchorMark { anchor: a(anchor) }],
        role: None,
        anchor: None,
    }
}

fn form_field(anchor: &str) -> rezzer_model::FormField {
    rezzer_model::FormField {
        anchor: a(anchor),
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

fn landmark(kind: &str, characters: u64, moved: bool) -> Landmark {
    Landmark {
        kind: kind.into(),
        moved,
        characters,
        ..Landmark::default()
    }
}

fn list(ordered: bool, items: Vec<Vec<Block>>) -> Block {
    Block::List {
        ordered,
        start: None,
        items,
        anchor: None,
    }
}

fn code(lang: Option<&str>) -> Block {
    Block::Code {
        lang: lang.map(str::to_string),
        text: "x".into(),
        anchor: None,
    }
}

fn data_table() -> Block {
    Block::Table {
        caption: None,
        header_rows: 1,
        role: None,
        rows: vec![vec![Cell::new(vec![txt("x")])]],
        alignments: vec![],
        anchor: None,
        layout: None,
    }
}

fn image_asset(id: &str, needs_vision: bool) -> Asset {
    Asset {
        id: id.into(),
        path: None,
        sha256: "00".into(),
        mime: "image/png".into(),
        caption: None,
        alt: None,
        needs_vision,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }
}

fn required(mut f: rezzer_model::FormField) -> rezzer_model::FormField {
    f.flags.push("required".into());
    f
}

fn form_entry(name: &str) -> rezzer_model::Embedded {
    rezzer_model::Embedded {
        text: None,
        kind: "form".into(),
        name: name.into(),
        detail: None,
        target: None,
    }
}

/// A page with every fact of the Overview list: a main region of two paragraphs and a
/// paragraph holding only a field mark, and the moved chrome with a search field.
fn html_doc() -> Document {
    let mut d = doc();
    d.source.format = FormatId::Html;
    d.source.name = "p.html".into();
    d.source.encoding = Some("windows-1252".into());
    let heading = |level: u8| Block::Heading {
        level,
        inlines: vec![txt("H")],
        anchor: None,
    };
    d.body = vec![
        heading(1),
        para("One.", None),
        heading(2),
        heading(2),
        para("Two.", None),
        field_mark("field:form1/q"),
        data_table(),
        list(false, vec![vec![list(true, vec![Vec::new()])]]),
        code(Some("rust")),
        code(Some("rust")),
        code(None),
        Block::Section {
            kind: SectionKind::Other,
            title: Some("Outside the main content".into()),
            anchor: Some(a("h:outside-the-main-content")),
            blocks: vec![
                heading(3),
                para("Menu", None),
                field_mark("field:form2/s"),
                data_table(),
                list(false, vec![vec![para("Home", None)]]),
                code(Some("sh")),
            ],
        },
    ];
    d.facets.fields = vec![
        required(form_field("field:form1/q")),
        form_field("field:form1/n"),
        required(form_field("field:form2/s")),
    ];
    d.facets.embedded = vec![form_entry("search"), form_entry("order")];
    d.assets = vec![image_asset("p1", true), image_asset("p2", false)];
    let entity = |types: &[&str], props: Vec<EntityProperty>| Entity {
        types: types.iter().map(|t| (*t).to_string()).collect(),
        source: "json-ld".into(),
        properties: props,
        ..Entity::default()
    };
    let prop = |k: &str, v: &str| EntityProperty {
        key: k.into(),
        value: v.into(),
        ..EntityProperty::default()
    };
    d.facets.page = Some(Page {
        parser: "html".into(),
        doctype: Some("html".into()),
        encoding_from: "meta".into(),
        declared_encoding: Some("windows-1252".into()),
        canonical: Some("https://example.com/a".into()),
        source_url: Some(SourceUrl {
            url: "https://example.com/a?x=1".into(),
            from: "saved-from comment".into(),
        }),
        saved: Some(SavedBy {
            tool: Some("SingleFile".into()),
            date: Some("2026-03-04T05:06:07Z".into()),
            date_written: Some("Wed Mar 04 2026".into()),
        }),
        refresh: Some(Refresh {
            seconds: 5,
            target: Some("https://example.com/b".into()),
        }),
        dates: vec![
            PageDate {
                key: "published".into(),
                value: "2026-10-01".into(),
                source: "article:published_time".into(),
            },
            PageDate {
                key: "published".into(),
                value: "2026-09-30".into(),
                source: "json-ld".into(),
            },
            PageDate {
                key: "modified".into(),
                value: "2026-10-02".into(),
                source: "article:modified_time".into(),
            },
        ],
        entities: vec![
            Entity {
                name: Some("The Code".into()),
                ..entity(
                    &["Article"],
                    vec![EntityProperty {
                        key: "publisher".into(),
                        entity: Some(1),
                        ..EntityProperty::default()
                    }],
                )
            },
            Entity {
                name: Some("DfT".into()),
                ..entity(&["Organization"], Vec::new())
            },
            entity(
                &["Organization"],
                vec![prop("@context", "https://example.org/ctx")],
            ),
        ],
        main_entity: Some(0),
        meta: vec![
            ("generator".into(), "Hugo 0.120".into()),
            ("robots".into(), "noindex".into()),
        ],
        open_graph: vec![("og:site_name".into(), "Example".into())],
        landmarks: vec![
            Landmark {
                anchor: Some(a("chrome:outside")),
                section: Some(a("h:outside-the-main-content")),
                ..landmark("outside", 2_100, true)
            },
            landmark("header", 600, true),
            landmark("main", 18_400, false),
            landmark("navigation", 1_000, true),
            landmark("navigation", 400, true),
            landmark("footer", 100, true),
        ],
        links: vec![
            HeadLink {
                rel: "alternate".into(),
                href: "/feed.xml".into(),
                resolved: Some("https://example.com/feed.xml".into()),
                media_type: Some("application/rss+xml".into()),
                title: Some("News".into()),
                ..HeadLink::default()
            },
            HeadLink {
                rel: "alternate".into(),
                href: "https://example.de/a".into(),
                hreflang: Some("de".into()),
                ..HeadLink::default()
            },
            // No web address: a file path, a script stub, an unresolved path.
            HeadLink {
                rel: "alternate".into(),
                href: "file:///Users/alice/feed.xml".into(),
                media_type: Some("application/rss+xml".into()),
                ..HeadLink::default()
            },
            HeadLink {
                rel: "alternate".into(),
                href: "file:///Users/alice/fr.html".into(),
                hreflang: Some("fr".into()),
                ..HeadLink::default()
            },
            HeadLink {
                rel: "alternate".into(),
                href: "javascript:alert(1)".into(),
                hreflang: Some("x-default".into()),
                ..HeadLink::default()
            },
            HeadLink {
                rel: "alternate".into(),
                href: "/en".into(),
                resolved: Some("https://example.com/en".into()),
                hreflang: Some("en".into()),
                ..HeadLink::default()
            },
        ],
        link_stats: LinkStats {
            internal: 40,
            external: 3,
            broken: 1,
            broken_first: vec!["#gone".into()],
            by_scheme: vec![("https".into(), 3)],
            top_hosts: vec![("b.org".into(), 1), ("a.org".into(), 2)],
        },
        pictures: vec![
            PictureNote {
                target: "https://example.com/a.png".into(),
                kind: "remote".into(),
                ..PictureNote::default()
            },
            PictureNote {
                target: "svg".into(),
                kind: "svg".into(),
                decorative: vec!["aria-hidden".into()],
                ..PictureNote::default()
            },
        ],
        counts: PageCounts {
            scripts: 7,
            data_blocks: 2,
            largest_data_block: Some(("__NEXT_DATA__".into(), 240_000)),
            handlers: 3,
            comments: 14,
            templates: 8,
            layout_tables: 1,
            figures: 2,
            frames: 1,
            withheld: 2,
            custom_elements: vec![("app-root".into(), 1), ("cookie-consent".into(), 2)],
            ..PageCounts::default()
        },
        ..Page::default()
    });
    d
}

fn facts_of(d: &Document) -> Vec<(String, String)> {
    d.overview.as_ref().expect("overview").facts.clone()
}

fn fact<'a>(facts: &'a [(String, String)], key: &str) -> Option<&'a str> {
    facts
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[test]
fn overview_html_facts_in_order() {
    let mut d = html_doc();
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    let keys: Vec<&str> = facts.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "Main content",
            "Moved after it",
            "Headings",
            "Tables",
            "Lists",
            "Figures",
            "Code blocks",
            "Encoding",
            "Parser",
            "Site name",
            "Source address",
            "Canonical address",
            "Saved",
            "Generator",
            "Robots",
            "Redirect",
            "Published",
            "Modified",
            "Entities",
            "Main entity",
            "JSON-LD context",
            "Links",
            "Top hosts",
            "Feeds",
            "Alternates",
            "Pictures",
            "Scripts",
            "Data blocks",
            "Frames",
            "Templates",
            "Custom elements",
            "Source comments",
            "Forms",
            "Form fields",
            "Required fields",
            "Withheld values",
        ],
        "{facts:#?}"
    );
    let v = |k: &str| fact(&facts, k).unwrap();
    // The paragraph holding only a field mark is no paragraph; the chrome's are not counted.
    assert_eq!(
        v("Main content"),
        "the main region (18,400 characters, 2 paragraphs)"
    );
    assert_eq!(
        v("Moved after it"),
        "1 header, 2 navigation regions, 1 footer (2,100 characters)"
    );
    // Only the main content's headings, by level.
    assert_eq!(v("Headings"), "3 (h1 1, h2 2)");
    // The main content's tables, lists and code blocks, as the headings; the chrome's
    // are not counted. Layout tables and figures leave no block, so the reader counts them in
    // the whole page, and the line says so.
    assert_eq!(
        v("Tables"),
        "1 data table, 1 layout table in the whole page (unwrapped, read as text)"
    );
    assert_eq!(v("Lists"), "2 (1 unordered, 1 numbered)");
    assert_eq!(v("Figures"), "2 in the whole page");
    assert_eq!(v("Code blocks"), "3 (rust 2, no language 1)");
    assert_eq!(v("Site name"), "Example");
    assert_eq!(v("Generator"), "Hugo 0.120");
    assert_eq!(v("Robots"), "noindex");
    assert_eq!(v("Main entity"), "Article: The Code, publisher DfT");
    // Only web addresses: no file path, no script stub; a resolved one as resolved.
    assert_eq!(
        v("Alternates"),
        "de https://example.de/a, en https://example.com/en"
    );
    assert_eq!(v("Encoding"), "windows-1252 (meta)");
    assert_eq!(v("Parser"), "html, doctype html");
    assert_eq!(
        v("Source address"),
        "https://example.com/a?x=1 (saved-from comment)"
    );
    assert_eq!(v("Canonical address"), "https://example.com/a");
    assert_eq!(v("Saved"), "2026-03-04T05:06:07Z by SingleFile");
    assert_eq!(v("Redirect"), "to https://example.com/b after 5 seconds");
    // Every source when they disagree.
    assert_eq!(
        v("Published"),
        "2026-10-01 (article:published_time); 2026-09-30 (json-ld)"
    );
    assert_eq!(v("Modified"), "2026-10-02 (article:modified_time)");
    assert_eq!(v("Entities"), "3 (Article 1, Organization 2)");
    assert_eq!(
        v("JSON-LD context"),
        "https://example.org/ctx not resolved; keys as written"
    );
    assert_eq!(v("Links"), "40 internal, 3 external, 1 broken (#gone)");
    // By count, then by host.
    assert_eq!(v("Top hosts"), "a.org 2, b.org 1");
    assert_eq!(
        v("Feeds"),
        "https://example.com/feed.xml (application/rss+xml, \"News\")"
    );
    assert_eq!(
        v("Pictures"),
        "2 (1 remote, 1 inline SVG); 2 carried, 1 needs vision; 1 decorative"
    );
    assert_eq!(v("Scripts"), "7, not run; 3 event handler attributes");
    assert_eq!(
        v("Data blocks"),
        "2; the largest listed, __NEXT_DATA__ (240,000 bytes), may hold content a script would \
         show"
    );
    assert_eq!(v("Frames"), "1");
    assert_eq!(v("Templates"), "8, not shown");
    assert_eq!(
        v("Custom elements"),
        "3 hold no content in the file (app-root, cookie-consent); scripts would build it"
    );
    assert_eq!(v("Source comments"), "14, not shown");
    assert_eq!(v("Withheld values"), "2, not shown");
    assert_eq!(v("Forms"), "2");
    // The facet counts every field; the main content holds two of them (q and its form's n).
    assert_eq!(v("Form fields"), "3 (2 in the main content)");
    assert_eq!(v("Required fields"), "2 (1 in the main content)");
    // No generic line repeats a page fact.
    for gone in ["Images", "Embedded", "Last changed"] {
        assert_eq!(fact(&facts, gone), None, "{gone}");
    }
}

#[test]
fn overview_html_facts_leave_out_what_is_empty() {
    let mut d = html_doc();
    d.facets.page = Some(Page {
        parser: "html".into(),
        ..Page::default()
    });
    d.body = vec![para("One.", None)];
    d.facets.fields.clear();
    d.facets.embedded.clear();
    d.assets.clear();
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(
        facts,
        [
            (
                "Main content".to_string(),
                "the whole page, nothing moved (1 paragraph)".to_string()
            ),
            ("Encoding".to_string(), "windows-1252".to_string()),
            (
                "Parser".to_string(),
                "html, no doctype (quirks mode)".to_string()
            ),
        ]
    );
}

#[test]
fn overview_dates_that_agree_are_one_value_with_its_sources() {
    let mut d = html_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.dates = vec![
        PageDate {
            key: "published".into(),
            value: "2026-10-01".into(),
            source: "json-ld".into(),
        },
        PageDate {
            key: "published".into(),
            value: "2026-10-01".into(),
            source: "microdata".into(),
        },
    ];
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(
        fact(&facts, "Published"),
        Some("2026-10-01 (json-ld, microdata)")
    );
    assert_eq!(fact(&facts, "Modified"), None);
}

#[test]
fn overview_data_block_named_only_over_100_kb() {
    let at = |bytes: u64| {
        let mut d = html_doc();
        d.facets.page.as_mut().unwrap().counts.largest_data_block = Some(("big".into(), bytes));
        enrich(&mut d, &only(&["language"]));
        fact(&facts_of(&d), "Data blocks").unwrap().to_string()
    };
    assert_eq!(at(100_000), "2");
    assert_eq!(
        at(100_001),
        "2; the largest listed, big (100,001 bytes), may hold content a script would show"
    );
}

#[test]
fn overview_lists_stop_at_ten_names() {
    let mut d = html_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.link_stats.top_hosts = (0..11).map(|i| (format!("h{i:02}.org"), 1)).collect();
    page.counts.custom_elements = (0..11).map(|i| (format!("x-e{i:02}"), 1)).collect();
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    let hosts = fact(&facts, "Top hosts").unwrap();
    assert!(hosts.ends_with("h09.org 1"), "{hosts}");
    assert!(!hosts.contains("h10"), "{hosts}");
    let custom = fact(&facts, "Custom elements").unwrap();
    assert!(custom.contains("x-e09, and 1 more)"), "{custom}");
    // Ten fit whole.
    let mut d = html_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.link_stats.top_hosts = (0..10).map(|i| (format!("h{i:02}.org"), 1)).collect();
    page.counts.custom_elements = (0..10).map(|i| (format!("x-e{i:02}"), 1)).collect();
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert!(fact(&facts, "Top hosts").unwrap().ends_with("h09.org 1"));
    let custom = fact(&facts, "Custom elements").unwrap();
    assert!(custom.contains("x-e09)"), "{custom}");
}

#[test]
fn overview_without_page_facet_has_no_page_facts() {
    let mut d = html_doc();
    d.facets.page = None;
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(fact(&facts, "Main content"), None);
    // Without the page the generic count stands, every field counted, and no page fact.
    assert_eq!(fact(&facts, "Form fields"), Some("3"));
    for gone in [
        "Forms",
        "Required fields",
        "Lists",
        "Code blocks",
        "Figures",
    ] {
        assert_eq!(fact(&facts, gone), None, "{gone}");
    }
}

/// The page facts' work grows linearly in each thing the page holds, one at a time so no
/// part hides behind another: dates, entities (with contexts and references), hosts, form
/// fields (required ones too) with their marks in the main content and the chrome, pictures,
/// feeds and alternates, landmarks, structure (tables, lists, code blocks by language in the
/// main content and the chrome), forms, extracted pictures, custom elements, meta pairs. Steps are enrich's and the model's (the shared
/// main content walk), at two sizes.
#[test]
fn overview_page_facts_work_grows_linearly() {
    type Grow = fn(&mut Document, usize);
    let grows: [(&str, Grow); 12] = [
        ("dates", |d, n| {
            d.facets.page.as_mut().unwrap().dates = (0..n)
                .map(|i| PageDate {
                    key: "published".into(),
                    value: format!("2026-01-{:02}", i % 28 + 1),
                    source: format!("s{i}"),
                })
                .collect();
        }),
        ("entities", |d, n| {
            let page = d.facets.page.as_mut().unwrap();
            page.entities = (0..n)
                .map(|i| Entity {
                    types: vec![format!("T{i}")],
                    source: "json-ld".into(),
                    properties: vec![
                        EntityProperty {
                            key: "@context".into(),
                            value: format!("https://ctx{i}.example/"),
                            ..EntityProperty::default()
                        },
                        EntityProperty {
                            key: "publisher".into(),
                            entity: Some(0),
                            ..EntityProperty::default()
                        },
                    ],
                    ..Entity::default()
                })
                .collect();
            page.main_entity = Some(0);
        }),
        ("hosts", |d, n| {
            d.facets.page.as_mut().unwrap().link_stats.top_hosts =
                (0..n).map(|i| (format!("h{i}.org"), 1)).collect();
        }),
        ("fields", |d, n| {
            let mut main: Vec<Block> = (0..n)
                .map(|i| field_mark(&format!("field:form1/m{i}")))
                .collect();
            let chrome: Vec<Block> = (0..n)
                .map(|i| field_mark(&format!("field:form2/c{i}")))
                .collect();
            main.push(Block::Section {
                kind: SectionKind::Other,
                title: Some("Outside the main content".into()),
                anchor: Some(a("h:outside-the-main-content")),
                blocks: chrome,
            });
            d.body = main;
            d.facets.fields = (0..n)
                .flat_map(|i| {
                    [
                        required(form_field(&format!("field:form1/m{i}"))),
                        required(form_field(&format!("field:form2/c{i}"))),
                        form_field(&format!("field:form2/h{i}")),
                    ]
                })
                .collect();
        }),
        ("pictures", |d, n| {
            d.facets.page.as_mut().unwrap().pictures = (0..n)
                .map(|i| PictureNote {
                    target: format!("https://e.org/{i}.png"),
                    kind: if i % 2 == 0 { "remote" } else { "odd" }.into(),
                    ..PictureNote::default()
                })
                .collect();
        }),
        ("head links", |d, n| {
            d.facets.page.as_mut().unwrap().links = (0..n)
                .map(|i| HeadLink {
                    rel: "alternate".into(),
                    href: format!("https://e.org/{i}"),
                    media_type: (i % 2 == 0).then(|| "application/rss+xml".into()),
                    hreflang: (i % 2 == 1).then(|| "de".into()),
                    ..HeadLink::default()
                })
                .collect();
        }),
        ("landmarks", |d, n| {
            let page = d.facets.page.as_mut().unwrap();
            page.landmarks
                .extend((0..n).map(|i| landmark(&format!("k{i}"), 1, true)));
        }),
        ("custom elements", |d, n| {
            d.facets.page.as_mut().unwrap().counts.custom_elements =
                (0..n).map(|i| (format!("x-e{i}"), 1)).collect();
        }),
        ("structure", |d, n| {
            let mut main: Vec<Block> = (0..n)
                .flat_map(|i| {
                    [
                        data_table(),
                        list(i % 2 == 0, vec![vec![list(true, Vec::new())]]),
                        code(Some(&format!("lang{i}"))),
                        code(None),
                    ]
                })
                .collect();
            main.push(Block::Section {
                kind: SectionKind::Other,
                title: None,
                anchor: Some(a("h:outside-the-main-content")),
                blocks: (0..n)
                    .flat_map(|_| [data_table(), code(Some("sh"))])
                    .collect(),
            });
            d.body = main;
        }),
        ("forms", |d, n| {
            d.facets.embedded = (0..n).map(|i| form_entry(&format!("f{i}"))).collect();
        }),
        ("assets", |d, n| {
            d.assets = (0..n)
                .map(|i| image_asset(&format!("a{i}"), i % 2 == 0))
                .collect();
        }),
        ("meta", |d, n| {
            let page = d.facets.page.as_mut().unwrap();
            page.meta = (0..n).map(|i| (format!("m{i}"), "v".into())).collect();
            page.open_graph = (0..n).map(|i| (format!("og:x{i}"), "v".into())).collect();
        }),
    ];
    let steps = |grow: Grow, n: usize| {
        let mut d = html_doc();
        grow(&mut d, n);
        let before = rezzer_enrich::work_steps().zip(rezzer_model::work_steps());
        enrich(&mut d, &only(&["language"]));
        let after = rezzer_enrich::work_steps().zip(rezzer_model::work_steps());
        before
            .zip(after)
            .map(|((e0, m0), (e1, m1))| (e1 - e0) + (m1 - m0))
    };
    for (what, grow) in grows {
        // The fixed part of the page is measured at size 0 and taken off.
        let (Some(base), Some(small), Some(big)) =
            (steps(grow, 0), steps(grow, 1_000), steps(grow, 4_000))
        else {
            continue;
        };
        let (small, big) = (small.saturating_sub(base), big.saturating_sub(base));
        // Four times the input takes about four times the steps, never sixteen.
        assert!(small > 0, "{what}: no steps counted");
        assert!(big <= small * 5, "{what}: {small} then {big}");
        assert!(big >= small * 3, "{what}: {small} then {big}");
    }
}

/// When the chrome moved but the facet names no main landmark, the main content is still the
/// main region (never "nothing moved" beside a list of moved regions), without a character
/// count.
#[test]
fn overview_main_content_agrees_with_what_moved() {
    let mut d = html_doc();
    d.facets
        .page
        .as_mut()
        .unwrap()
        .landmarks
        .retain(|l| l.kind != "main");
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(
        fact(&facts, "Main content"),
        Some("the main region (2 paragraphs)")
    );
    assert!(fact(&facts, "Moved after it").is_some());
}

/// A page's entities graph is counted in its Entities fact, not again as a graph.
#[test]
fn overview_page_counts_no_entities_graph() {
    let mut d = html_doc();
    d.facets.graphs.push(Graph {
        id: "entities".into(),
        kind: "entity".into(),
        nodes: Vec::new(),
        edges: Vec::new(),
    });
    enrich(&mut d, &only(&["language"]));
    assert_eq!(fact(&facts_of(&d), "Graphs"), None);
    // Without the page facet it is a graph like any other.
    d.facets.page = None;
    enrich(&mut d, &only(&["language"]));
    assert_eq!(fact(&facts_of(&d), "Graphs"), Some("1"));
}

/// A save date that could not be read as one is shown as the record wrote it, and says so.
#[test]
fn overview_saved_date_as_written_says_so() {
    let mut d = html_doc();
    d.facets.page.as_mut().unwrap().saved = Some(SavedBy {
        tool: Some("SingleFile".into()),
        date: None,
        date_written: Some("Mon Feb 30 2025".into()),
    });
    enrich(&mut d, &only(&["language"]));
    assert_eq!(
        fact(&facts_of(&d), "Saved"),
        Some("Mon Feb 30 2025 (as written, not read as a date) by SingleFile")
    );
}

/// One picture at several places of the body is counted once among the distinct pictures.
#[test]
fn overview_pictures_say_how_many_are_distinct() {
    let mut d = html_doc();
    d.assets.push(Asset {
        id: "img1".into(),
        path: None,
        sha256: "00".into(),
        mime: "image/png".into(),
        caption: None,
        alt: None,
        needs_vision: false,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    });
    let media = Block::Media {
        asset: "img1".into(),
        alt: None,
        anchor: None,
    };
    d.body.insert(0, media.clone());
    d.body.insert(0, media);
    enrich(&mut d, &only(&["language"]));
    assert_eq!(
        fact(&facts_of(&d), "Pictures"),
        Some("2 (1 remote, 1 inline SVG), 1 distinct; 3 carried, 1 needs vision; 1 decorative")
    );
    // Every place its own picture: no distinct count.
    let mut d = html_doc();
    enrich(&mut d, &only(&["language"]));
    assert_eq!(
        fact(&facts_of(&d), "Pictures"),
        Some("2 (1 remote, 1 inline SVG); 2 carried, 1 needs vision; 1 decorative")
    );
}

/// Pictures from parts are named by what holds the parts: an archive for MHTML, the mail for
/// a mail, never an archive for a mail.
#[test]
fn overview_part_pictures_name_what_holds_them() {
    let said = |format: FormatId| {
        let mut d = html_doc();
        d.source.format = format;
        let page = d.facets.page.as_mut().unwrap();
        page.pictures = vec![
            PictureNote {
                target: "cid:a".into(),
                kind: "part".into(),
                ..PictureNote::default()
            },
            PictureNote {
                target: "cid:b".into(),
                kind: "part-missing".into(),
                ..PictureNote::default()
            },
        ];
        enrich(&mut d, &only(&["language"]));
        fact(&facts_of(&d), "Pictures").map(str::to_string)
    };
    assert_eq!(
        said(FormatId::Mhtml).as_deref(),
        Some("2 (1 from the archive, 1 missing from the archive); 2 carried, 1 needs vision")
    );
    for mail in [FormatId::Eml, FormatId::Emlx, FormatId::Mbox] {
        assert_eq!(
            said(mail).as_deref(),
            Some("2 (1 from the mail, 1 missing from the mail); 2 carried, 1 needs vision"),
            "{mail:?}"
        );
    }
    // A page read on its own names no archive and no mail.
    let html = said(FormatId::Html).unwrap();
    assert!(
        html.starts_with("2 (1 from the file that holds the page, "),
        "{html}"
    );
}

/// The main entity is named by its types and name; without the index there is no line.
#[test]
fn overview_main_entity_only_when_the_page_names_one() {
    let mut d = html_doc();
    d.facets.page.as_mut().unwrap().main_entity = None;
    enrich(&mut d, &only(&["language"]));
    assert_eq!(fact(&facts_of(&d), "Main entity"), None);
    // An index past the list names nothing.
    let mut d = html_doc();
    d.facets.page.as_mut().unwrap().main_entity = Some(99);
    enrich(&mut d, &only(&["language"]));
    assert_eq!(fact(&facts_of(&d), "Main entity"), None);
}

/// Feeds and alternates list only web addresses (an absolute http(s) address, or one the
/// reader resolved against a web base): a file path names a folder on the machine that saved
/// the page, and a script stub or an unresolved path goes nowhere. With none left, no line.
#[test]
fn overview_feeds_and_alternates_list_only_web_addresses() {
    let link = |href: &str, resolved: Option<&str>, feed: bool, lang: Option<&str>| HeadLink {
        rel: "alternate".into(),
        href: href.into(),
        resolved: resolved.map(str::to_string),
        media_type: feed.then(|| "application/atom+xml".into()),
        hreflang: lang.map(str::to_string),
        ..HeadLink::default()
    };
    let not_web = |feed: bool, lang: Option<&str>| {
        vec![
            link("file:///Users/alice/x.xml", None, feed, lang),
            link("javascript:alert(1)", None, feed, lang),
            link("data:text/html,hi", None, feed, lang),
            link("/unresolved", None, feed, lang),
            link("//cdn.example/p", None, feed, lang),
            link("https:evil.example/x", None, feed, lang),
            // Resolved against a file base: still a file path.
            link("x.xml", Some("file:///Users/alice/x.xml"), feed, lang),
        ]
    };
    let mut d = html_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.links = not_web(true, None);
    page.links.extend(not_web(false, Some("fr")));
    page.links
        .push(link("https://ok.example/f.xml", None, true, None));
    page.links.push(link(
        "f2.xml",
        Some("https://ok.example/d/f2.xml"),
        true,
        None,
    ));
    page.links
        .push(link("https://ok.example/de", None, false, Some("de")));
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(
        fact(&facts, "Feeds"),
        Some(
            "https://ok.example/f.xml (application/atom+xml), https://ok.example/d/f2.xml \
             (application/atom+xml)"
        )
    );
    assert_eq!(fact(&facts, "Alternates"), Some("de https://ok.example/de"));
    for (_, v) in &facts {
        for bad in ["alice", "javascript", "data:", "unresolved", "evil", "cdn"] {
            assert!(!v.contains(bad), "{bad} in {v}");
        }
    }
    // Only addresses that are no web address: no line at all.
    let mut d = html_doc();
    let page = d.facets.page.as_mut().unwrap();
    page.links = not_web(true, None);
    page.links.extend(not_web(false, Some("fr")));
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(fact(&facts, "Feeds"), None);
    assert_eq!(fact(&facts, "Alternates"), None);
}

/// The main entity's author and publisher come only from schema.org keys: a full schema.org
/// address (any case, http or https), or a bare key of a schema.org entity (microdata of a
/// schema.org type, JSON-LD without a context of another vocabulary). Another vocabulary's
/// `author` is not schema.org's.
#[test]
fn overview_main_entity_names_only_schema_org_author_and_publisher() {
    let named = |name: &str| Entity {
        types: vec!["Person".into()],
        name: Some(name.into()),
        source: "json-ld".into(),
        ..Entity::default()
    };
    let refers = |key: &str, to: u32| EntityProperty {
        key: key.into(),
        entity: Some(to),
        ..EntityProperty::default()
    };
    let main = |source: &str, props: Vec<EntityProperty>| Entity {
        types: vec!["Article".into()],
        type_addresses: if source == "microdata" {
            vec!["https://schema.org/Article".into()]
        } else {
            Vec::new()
        },
        name: Some("A".into()),
        source: source.into(),
        properties: props,
        ..Entity::default()
    };
    let line = |main_entity: Entity| {
        let mut d = html_doc();
        let page = d.facets.page.as_mut().unwrap();
        page.entities = vec![main_entity, named("Ann"), named("Pub")];
        page.main_entity = Some(0);
        enrich(&mut d, &only(&["language"]));
        fact(&facts_of(&d), "Main entity").map(str::to_string)
    };
    // Full schema.org addresses, any case.
    assert_eq!(
        line(main(
            "json-ld",
            vec![
                refers("https://schema.org/author", 1),
                refers("HTTP://Schema.org/publisher", 2),
            ]
        ))
        .as_deref(),
        Some("Article: A, author Ann, publisher Pub")
    );
    // Another vocabulary's address with the same last part names no author.
    assert_eq!(
        line(main(
            "json-ld",
            vec![
                refers("https://example.org/vocab/author", 1),
                refers("https://schema.org.evil/publisher", 2),
            ]
        ))
        .as_deref(),
        Some("Article: A")
    );
    // A bare key of a JSON-LD entity whose context is another vocabulary.
    let mut other = main("json-ld", vec![refers("author", 1)]);
    other.properties.insert(
        0,
        EntityProperty {
            key: "@context".into(),
            value: "https://example.org/vocab".into(),
            ..EntityProperty::default()
        },
    );
    assert_eq!(line(other).as_deref(), Some("Article: A"));
    // Bare keys of a schema.org JSON-LD entity and of a schema.org microdata item.
    assert_eq!(
        line(main("json-ld", vec![refers("author", 1)])).as_deref(),
        Some("Article: A, author Ann")
    );
    assert_eq!(
        line(main("microdata", vec![refers("publisher", 2)])).as_deref(),
        Some("Article: A, publisher Pub")
    );
    // A microdata item of another vocabulary.
    let mut foreign = main("microdata", vec![refers("author", 1)]);
    foreign.type_addresses = vec!["https://example.org/vocab/Article".into()];
    assert_eq!(line(foreign).as_deref(), Some("Article: A"));
    // A JSON-LD entity the reader marked as of another vocabulary (probe p15: an inline
    // context it did not read): its bare keys are not schema.org's.
    let mut marked = main("json-ld", vec![refers("author", 1)]);
    marked.foreign_context = true;
    assert_eq!(line(marked).as_deref(), Some("Article: A"));
}

/// Code blocks without a language say "no language" only when the page has no code block
/// whose class Rezzer did not read (a `brush:` class, spec 8.3); else "language not read",
/// which is true of both.
#[test]
fn overview_code_blocks_say_when_a_language_was_not_read() {
    let mut d = html_doc();
    d.facets.page.as_mut().unwrap().counts.code_language_unread = 1;
    enrich(&mut d, &only(&["language"]));
    assert_eq!(
        fact(&facts_of(&d), "Code blocks"),
        Some("3 (rust 2, language not read 1)")
    );
}

/// The structure counts stop at what holds something: a page without lists, figures or code
/// blocks has no such line, and a page of only unordered lists says so without a breakdown.
#[test]
fn overview_structure_lines_only_when_there_is_something() {
    let mut d = html_doc();
    d.body = vec![para("One.", None), list(false, vec![Vec::new()])];
    d.facets.page.as_mut().unwrap().counts.figures = 0;
    d.facets.page.as_mut().unwrap().counts.layout_tables = 0;
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(fact(&facts, "Lists"), Some("1 unordered"));
    for gone in ["Tables", "Figures", "Code blocks", "Headings"] {
        assert_eq!(fact(&facts, gone), None, "{gone}");
    }
    // Forms without fields, and fields none of which is required.
    let mut d = html_doc();
    d.facets.fields.iter_mut().for_each(|f| f.flags.clear());
    enrich(&mut d, &only(&["language"]));
    let facts = facts_of(&d);
    assert_eq!(fact(&facts, "Required fields"), None);
    assert_eq!(fact(&facts, "Forms"), Some("2"));
    // Pictures carried but none listed in the facet: still said.
    let mut d = html_doc();
    d.facets.page.as_mut().unwrap().pictures.clear();
    enrich(&mut d, &only(&["language"]));
    assert_eq!(
        fact(&facts_of(&d), "Pictures"),
        Some("2 carried, 1 needs vision")
    );
}
