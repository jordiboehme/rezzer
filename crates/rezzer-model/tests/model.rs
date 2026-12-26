// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;

use rezzer_model::{
    Align, Anchor, Annotation, Asset, Barcode, Block, Bytes, CalloutKind, Cell, Certainty,
    Completeness, Confidence, Detection, Document, Edge, Embedded, Event, Evidence, FieldAction,
    FileFacts, FormField, FormatId, Formula, FormulaKind, FoundDate, Graph, Inline, LayoutKind,
    Loss, LossReason, MODEL_VERSION, Node, OutlineEntry, Parameter, Properties, ReadOptions,
    ReaderInfo, Role, RowKind, RowNote, Rule, SectionKind, Severity, Signature, Source, SourceInfo,
    StatusColor, TableLayout, TaskState, Value,
};
use rezzer_model::{
    AttachmentFacts, DocLink, MailAddress, MailAttachment, MailCopies, MailFacts, MailRef,
};
use rezzer_model::{BoxKind, Geometry, MAX_BOXES_PER_PAGE, PlacedBox};
use rezzer_model::{
    Entity, EntityProperty, HeadLink, Landmark, LinkStats, MhtmlFacts, Page, PageCounts, PageDate,
    PageLink, PictureNote, Refresh, SavedBy, SourceUrl, TableNote,
};

fn src() -> SourceInfo {
    SourceInfo {
        path: Some("/tmp/a.xlsx".into()),
        name: "a.xlsx".into(),
        sha256: "00".repeat(32),
        size: 42,
        format: FormatId::Xlsx,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "zip with xl/workbook.xml".into(),
        },
        modified: Some("2026-10-19T10:00:00Z".into()),
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: Some(ReaderInfo {
            id: "xlsx".into(),
            version: "0.1.0".into(),
        }),
    }
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        emphasis: false,
        strong: true,
        strike: false,
        mark: None,
        no_label: false,
    }
}

fn full_document() -> Document {
    let mut doc = Document::new(src());
    doc.properties = Properties {
        facts: Default::default(),
        title_from: Some("largest heading in the top third of page 1".into()),
        document_date: Some(FoundDate {
            date: "2026-02-01".into(),
            from: "date label Datum on page 1".into(),
        }),
        title: Some("Costs".into()),
        description: Some("Quarterly costs".into()),
        authors: vec!["Ada".into()],
        created: Some(Value::DateTime {
            value: "2026-01-01T00:00:00Z".into(),
        }),
        modified: Some(Value::Date {
            value: "2026-02-01".into(),
        }),
        language: Some("en".into()),
        keywords: vec!["budget".into()],
        custom: BTreeMap::from([
            (
                "weight".to_string(),
                Value::Number {
                    value: 1.5,
                    unit: Some("kg".into()),
                },
            ),
            ("share".to_string(), Value::Percent { value: 0.25 }),
            ("final".to_string(), Value::Bool { value: true }),
            (
                "tags".to_string(),
                Value::List {
                    value: vec![Value::Text { value: "a".into() }],
                },
            ),
        ]),
    };
    let anchor = Some(Anchor("Costs!C12".into()));
    doc.body = vec![
        Block::Section {
            kind: SectionKind::Sheet,
            title: Some("Costs".into()),
            anchor: Some(Anchor("sheet:Costs".into())),
            blocks: vec![Block::Heading {
                level: 2,
                inlines: vec![text("Intro")],
                anchor: Some(Anchor("h:intro".into())),
            }],
        },
        Block::Paragraph {
            inlines: vec![
                text("see"),
                Inline::Code { text: "x".into() },
                Inline::Link {
                    target: "https://example.org".into(),
                    title: Some("Example".into()),
                    internal: false,
                    wiki: false,
                    inlines: vec![text("here")],
                },
                Inline::FootnoteRef { id: "1".into() },
                Inline::Math {
                    latex: "x^2".into(),
                },
                Inline::Status {
                    text: "Done".into(),
                    color: StatusColor::Green,
                },
                Inline::AnchorMark {
                    anchor: Anchor("p4".into()),
                },
            ],
            role: Some("caption".into()),
            anchor: None,
        },
        Block::List {
            ordered: true,
            start: None,
            items: vec![vec![Block::Paragraph {
                inlines: vec![text("one")],
                role: None,
                anchor: None,
            }]],
            anchor: Some(Anchor("list:1".into())),
        },
        Block::Table {
            caption: Some("Totals".into()),
            header_rows: 1,
            role: Some("summary".into()),
            rows: vec![vec![Cell {
                inlines: vec![text("12")],
                row_span: 1,
                col_span: 2,
                anchor: anchor.clone(),
                media: Vec::new(),
            }]],
            alignments: vec![Align::Right],
            anchor: Some(Anchor("table:1".into())),
            layout: None,
        },
        Block::Table {
            caption: Some("Sales".into()),
            header_rows: 1,
            role: None,
            rows: vec![vec![Cell::new(vec![text("Region")])]],
            alignments: Vec::new(),
            anchor: Some(Anchor("Costs!A3:F68".into())),
            layout: Some(Box::new(TableLayout {
                kind: LayoutKind::Table,
                key: "table:Sales".into(),
                range: "A1:F68".into(),
                data: Some("A5:F62".into()),
                header_rows: vec![3, 4],
                header_paths: vec!["Region".into(), "Population / 2021".into()],
                label_cols: 1,
                total_columns: vec![6],
                certainty: Certainty::Unsure,
                found_by: vec![
                    Evidence::ListObject {
                        name: "Sales".into(),
                    },
                    Evidence::DatabaseRange { name: "db".into() },
                    Evidence::Pivot {
                        name: "PivotTable1".into(),
                    },
                    Evidence::Autofilter,
                    Evidence::PrintTitles,
                    Evidence::FrozenPanes,
                    Evidence::DefinedName {
                        name: "_NST01".into(),
                    },
                    Evidence::Rule {
                        id: "H1".into(),
                        detail: "header by type change".into(),
                    },
                ],
                unsure: vec!["H1 and H2 disagree".into()],
                rows: vec![
                    RowNote {
                        row: 5,
                        kind: RowKind::Group,
                        level: Some(1),
                        parent: None,
                        why: "label row before data".into(),
                    },
                    RowNote {
                        row: 6,
                        kind: RowKind::Data,
                        level: Some(2),
                        parent: Some(5),
                        why: String::new(),
                    },
                    RowNote {
                        row: 7,
                        kind: RowKind::Subtotal,
                        level: None,
                        parent: None,
                        why: "SUBTOTAL".into(),
                    },
                    RowNote {
                        row: 8,
                        kind: RowKind::Total,
                        level: None,
                        parent: None,
                        why: "SUM over all groups".into(),
                    },
                    RowNote {
                        row: 9,
                        kind: RowKind::Blank,
                        level: None,
                        parent: None,
                        why: String::new(),
                    },
                ],
                hidden_header: true,
            })),
        },
        Block::Code {
            lang: Some("rust".into()),
            text: "fn main() {}".into(),
            anchor: Some(Anchor("code:1".into())),
        },
        Block::Quote {
            blocks: vec![Block::Paragraph {
                inlines: vec![text("quoted")],
                role: None,
                anchor: None,
            }],
            cite: None,
            kind: None,
            anchor: None,
        },
        Block::Math {
            latex: "\\frac{a}{b}".into(),
            source_kind: "omml".into(),
            anchor: Some(Anchor("eq:1".into())),
        },
        Block::Media {
            asset: "img1".into(),
            alt: None,
            anchor: Some(Anchor("fig:1".into())),
            place: None,
        },
        Block::Callout {
            kind: CalloutKind::Warning,
            title: Some("Careful".into()),
            folded: Some(true),
            blocks: vec![],
            anchor: None,
        },
        Block::Rule { anchor: None },
        Block::Task {
            state: TaskState::Cancelled,
            inlines: vec![text("todo")],
            anchor: Some(Anchor("task:1".into())),
        },
    ];
    doc.facets.formulas.push(Formula {
        anchor: Anchor("Costs!C12".into()),
        expression: "=SUM(C1:C11)".into(),
        dialect: "excel".into(),
        references: vec![Anchor("Costs!C1:C11".into())],
        cached: Some(Value::Number {
            value: 12.0,
            unit: None,
        }),
        role: Some(Role::Result),
        pattern: Some("g1".into()),
        latex: Some("\\sum C".into()),
        note: Some("holds 11 of 11 rows".into()),
        kind: Some(FormulaKind::Spill),
        range: Some(Anchor("Costs!C12:C14".into())),
        original: Some("of:=SUM([.C1:.C11])".into()),
    });
    doc.facets.parameters.push(Parameter {
        anchor: Anchor("Costs!B2".into()),
        name: Some("rate".into()),
        label: Some("Costs / Rate (EUR/h)".into()),
        value: Some(Value::Number {
            value: 80.0,
            unit: Some("EUR/h".into()),
        }),
        unit: Some("EUR/h".into()),
        unit_source: Some("label".into()),
        read_by: 3,
        path: vec!["Costs".into(), "Rate (EUR/h)".into()],
    });
    doc.facets.rules.push(Rule {
        kind: "validation".into(),
        anchor: Anchor("Costs!B2:B9".into()),
        detail: "whole number between 1 and 10".into(),
        formulas: vec!["1".into(), "10".into()],
        message: Some("Enter 1 to 10".into()),
    });
    doc.facets.graphs.push(Graph {
        id: "deps".into(),
        kind: "dependency".into(),
        nodes: vec![Node {
            id: "n1".into(),
            label: "C12".into(),
            kind: Some("cell".into()),
            anchor: anchor.clone(),
        }],
        edges: vec![Edge {
            from: "n1".into(),
            to: "n2".into(),
            kind: "references".into(),
            anchor: Some(Anchor("Costs!C12".into())),
        }],
    });
    doc.facets.timeline.push(Event {
        time: Some("2026-03-01".into()),
        actor: Some("Ada".into()),
        kind: "revision".into(),
        anchor: anchor.clone(),
        text: Some("changed".into()),
    });
    doc.facets.annotations.push(Annotation {
        kind: "comment".into(),
        author: Some("Bob".into()),
        date: Some("2026-03-02".into()),
        anchor: anchor.clone(),
        quoted: Some("12".into()),
        body: vec![text("Check this")],
        replies: vec![Annotation {
            kind: "comment".into(),
            author: Some("Ada".into()),
            date: None,
            anchor: None,
            quoted: None,
            body: vec![text("Ok")],
            replies: vec![],
            resolved: None,
        }],
        resolved: Some(false),
    });
    doc.facets.embedded.push(Embedded {
        kind: "macro".into(),
        name: "Module1".into(),
        detail: Some("vba, 120 bytes".into()),
        target: None,
        text: Some("app.alert(1)".into()),
    });
    doc.facets.fields.push(FormField {
        anchor: Anchor("field:total".into()),
        name: "total".into(),
        label: Some("Total".into()),
        printed_label: None,
        display: None,
        kind: "text".into(),
        value: Some(Value::Text { value: "10".into() }),
        role: Some(Role::Result),
        format: Some("number, 2 decimals".into()),
        calc_order: Some(1),
        actions: vec![FieldAction {
            trigger: "calculate".into(),
            script: "event.value = a + b".into(),
            words: Some("sum of a and b".into()),
        }],
        flags: vec!["read-only".into()],
        options: vec!["x".into()],
        pages: vec![1, 2],
        group: None,
    });
    doc.facets.signatures.push(Signature {
        anchor: Some(Anchor("field:sig".into())),
        kind: "field".into(),
        signer: Some("Ada".into()),
        date: Some("2026-01-01".into()),
        reason: Some("approval".into()),
        location: Some("Berlin".into()),
        sub_filter: Some("adbe.pkcs7.detached".into()),
        covers_whole_file: true,
        later_revisions: 2,
    });
    doc.properties.facts = FileFacts {
        pages: Some(3),
        tagged: Some(true),
        encrypted: Some(false),
        signed: Some(true),
        signatures: Some(1),
        revisions: Some(2),
        form_fields: Some(1),
        has_javascript: Some(true),
        layers: Some(2),
    };
    doc.assets.push(Asset {
        id: "img1".into(),
        path: Some("assets/img1.png".into()),
        sha256: "11".repeat(32),
        mime: "image/png".into(),
        caption: Some("Chart".into()),
        alt: None,
        needs_vision: true,
        ..Asset::default()
    });
    doc.losses.push(Loss {
        location: "Costs!D1".into(),
        what: "chart".into(),
        why: LossReason::NotImplemented,
        severity: Severity::Warning,
    });
    doc
}

#[test]
fn document_roundtrips_through_json() {
    let doc = full_document();
    let json = serde_json::to_string(&doc).unwrap();
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(doc, back);
    // The layout's tags and field names as spec 12.1 writes them.
    for key in [
        r#""layout":{"kind":"table","key":"table:Sales","range":"A1:F68","data":"A5:F62""#,
        r#""header_rows":[3,4]"#,
        r#""label_cols":1"#,
        r#""total_columns":[6]"#,
        r#""certainty":"unsure""#,
        r#"{"kind":"list_object","name":"Sales"}"#,
        r#"{"kind":"database_range","name":"db"}"#,
        r#"{"kind":"pivot","name":"PivotTable1"}"#,
        r#"{"kind":"autofilter"}"#,
        r#"{"kind":"print_titles"}"#,
        r#"{"kind":"frozen_panes"}"#,
        r#"{"kind":"defined_name","name":"_NST01"}"#,
        r#"{"kind":"rule","id":"H1","detail":"header by type change"}"#,
        r#"{"row":5,"kind":"group","level":1,"why":"label row before data"}"#,
        r#"{"row":6,"kind":"data","level":2,"parent":5}"#,
        r#""kind":"subtotal""#,
        r#""kind":"total""#,
        r#""kind":"blank""#,
        r#""hidden_header":true"#,
    ] {
        assert!(json.contains(key), "{key} missing in {json}");
    }
    // The first table has no layout, and no key for it.
    assert_eq!(json.matches("\"layout\"").count(), 1, "{json}");
}

#[test]
fn layout_kinds_serialize_snake_case() {
    let kinds = [
        (LayoutKind::Table, "table"),
        (LayoutKind::KeyValue, "key_value"),
        (LayoutKind::Title, "title"),
        (LayoutKind::Text, "text"),
        (LayoutKind::Grid, "grid"),
    ];
    for (kind, name) in kinds {
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{name}\""));
    }
    for (c, name) in [
        (Certainty::Exact, "exact"),
        (Certainty::Rule, "rule"),
        (Certainty::Unsure, "unsure"),
    ] {
        assert_eq!(serde_json::to_string(&c).unwrap(), format!("\"{name}\""));
    }
}

#[test]
fn minimal_layout_json_reads_and_skips_empty_fields() {
    let json = r#"{"kind":"grid","key":"'S'!B2","range":"B2:C3","certainty":"rule"}"#;
    let layout: TableLayout = serde_json::from_str(json).unwrap();
    assert_eq!(layout.kind, LayoutKind::Grid);
    assert_eq!(layout.data, None);
    assert!(layout.header_rows.is_empty() && layout.found_by.is_empty() && layout.rows.is_empty());
    assert_eq!(layout.label_cols, 0);
    assert!(layout.total_columns.is_empty());
    assert!(!layout.hidden_header);
    let back = serde_json::to_string(&layout).unwrap();
    for key in [
        "data",
        "header_rows",
        "header_paths",
        "total_columns",
        "found_by",
        "unsure",
        "\"rows\"",
        "hidden_header",
    ] {
        assert!(!back.contains(key), "{key} leaked into {back}");
    }
}

#[test]
fn model_version_is_1() {
    assert_eq!(MODEL_VERSION, 1);
    assert_eq!(Document::new(src()).model_version, 1);
}

#[test]
fn format_ids_serialize_snake_case() {
    assert_eq!(
        serde_json::to_string(&FormatId::ThreeMf).unwrap(),
        "\"three_mf\""
    );
    assert_eq!(
        serde_json::to_string(&FormatId::KicadPcb).unwrap(),
        "\"kicad_pcb\""
    );
    assert_eq!(
        serde_json::to_string(&FormatId::PostScript).unwrap(),
        "\"post_script\""
    );
}

#[test]
fn outline_roundtrips() {
    let mut doc = Document::new(src());
    doc.facets.outline = vec![
        OutlineEntry {
            level: 1,
            title: "Intro".into(),
            page: Some(3),
        },
        OutlineEntry {
            level: 2,
            title: "Web site".into(),
            page: None,
        },
    ];
    let json = serde_json::to_string(&doc).unwrap();
    assert!(
        json.contains(
            r#""outline":[{"level":1,"title":"Intro","page":3},{"level":2,"title":"Web site"}]"#
        ),
        "{json}"
    );
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(doc, back);
    // An empty outline is left out, and a model without the key reads as empty.
    doc.facets.outline.clear();
    let json = serde_json::to_string(&doc).unwrap();
    assert!(!json.contains("outline"), "{json}");
    let back: Document = serde_json::from_str(&json).unwrap();
    assert!(back.facets.outline.is_empty());
}

#[test]
fn json_schema_generates() {
    let schema = schemars::schema_for!(Document);
    let value = serde_json::to_value(&schema).unwrap();
    assert!(value.is_object());
    assert!(value["properties"]["facets"].is_object());
}

#[test]
fn serde_shapes_are_tagged_snake_case() {
    let v = serde_json::to_value(Value::Number {
        value: 2.0,
        unit: None,
    })
    .unwrap();
    assert_eq!(v["type"], "number");
    assert_eq!(v["value"], 2.0);
    let v = serde_json::to_value(Value::DateTime { value: "x".into() }).unwrap();
    assert_eq!(v["type"], "date_time");
    let b = serde_json::to_value(Block::Media {
        asset: "a".into(),
        alt: None,
        anchor: None,
        place: None,
    })
    .unwrap();
    assert_eq!(b["type"], "media");
    let i = serde_json::to_value(Inline::FootnoteRef { id: "1".into() }).unwrap();
    assert_eq!(i["type"], "footnote_ref");
    assert_eq!(
        serde_json::to_value(Anchor("p4".into())).unwrap(),
        serde_json::json!("p4")
    );
    assert_eq!(
        serde_json::to_value(LossReason::NotImplemented).unwrap(),
        "not_implemented"
    );
    assert_eq!(
        serde_json::to_value(LossReason::Uncertain).unwrap(),
        "uncertain"
    );
    assert_eq!(
        serde_json::to_value(LossReason::Internal).unwrap(),
        "internal"
    );
    assert_eq!(
        serde_json::to_value(Completeness::Partial).unwrap(),
        "partial"
    );
}

#[test]
fn source_exposes_bytes() {
    let src = Source {
        path: None,
        name: "a.txt".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(b"hello".to_vec())),
        sha256: String::new(),
        size: 5,
        format: FormatId::Text,
        detection: Detection {
            confidence: Confidence::Guess,
            evidence: "utf-8".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    assert_eq!(src.bytes(), b"hello");
    assert!(format!("{src:?}").contains("5 bytes"));
}

#[test]
fn minimal_document_json_deserializes() {
    let json = r#"{
        "model_version": 1,
        "source": {
            "name": "a.txt",
            "sha256": "00",
            "size": 0,
            "format": "text",
            "detection": {"confidence": "guess", "evidence": "utf-8"}
        }
    }"#;
    let doc: Document = serde_json::from_str(json).unwrap();
    let expected = Document::new(SourceInfo {
        path: None,
        name: "a.txt".into(),
        sha256: "00".into(),
        size: 0,
        format: FormatId::Text,
        detection: Detection {
            confidence: Confidence::Guess,
            evidence: "utf-8".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: None,
    });
    assert_eq!(doc, expected);
}

#[test]
fn empty_fields_are_left_out_of_json() {
    let v = serde_json::to_value(Document::new(src())).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["facets", "model_version", "properties", "source"]);
    assert_eq!(v["properties"], serde_json::json!({}));
    assert_eq!(v["facets"], serde_json::json!({}));
    assert!(v["source"].get("encoding").is_none());
    let t = serde_json::to_value(Inline::Text {
        text: "a".into(),
        emphasis: false,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    })
    .unwrap();
    assert_eq!(t, serde_json::json!({"type": "text", "text": "a"}));
}

#[test]
fn value_number_keeps_non_finite_as_text() {
    assert_eq!(
        Value::number(2.5, Some("m".into())),
        Value::Number {
            value: 2.5,
            unit: Some("m".into())
        }
    );
    assert_eq!(
        Value::number(f64::NAN, None),
        Value::Text {
            value: "NaN".into()
        }
    );
    assert_eq!(
        Value::number(f64::INFINITY, None),
        Value::Text {
            value: "inf".into()
        }
    );
    assert_eq!(
        Value::number(f64::NEG_INFINITY, Some("m".into())),
        Value::Text {
            value: "-inf".into()
        }
    );
    assert_eq!(Value::percent(0.5), Value::Percent { value: 0.5 });
    assert_eq!(
        Value::percent(f64::NAN),
        Value::Text {
            value: "NaN".into()
        }
    );
}

#[test]
fn cell_spans_default_to_one() {
    let cell: Cell = serde_json::from_str(r#"{"inlines": []}"#).unwrap();
    assert_eq!(cell, Cell::new(vec![]));
    assert_eq!((cell.row_span, cell.col_span, cell.anchor), (1, 1, None));
}

#[test]
fn mapped_bytes_expose_the_file() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"mapped data").unwrap();
    file.flush().unwrap();
    // SAFETY: the temp file is private to this test and not changed while mapped.
    let map = unsafe { memmap2::Mmap::map(file.as_file()).unwrap() };
    let bytes = Bytes::Mapped(Arc::new(map));
    assert_eq!(bytes.as_slice(), b"mapped data");
    assert_eq!(format!("{bytes:?}"), "Bytes::Mapped(11 bytes)");
}

#[test]
fn read_options_debug_hides_password() {
    let opts = ReadOptions {
        password: Some("secret".into()),
        extract_assets: true,
        geometry: true,
        vision: Some(rezzer_model::VisionSelection::All),
    };
    let debug = format!("{opts:?}");
    assert!(!debug.contains("secret"));
    assert!(debug.contains("redacted"));
    assert!(debug.contains("extract_assets: true"));
    assert!(debug.contains("geometry: true"));
    assert!(debug.contains("vision: Some(All)"));
}

#[test]
fn empty_file_facts_are_skipped() {
    assert!(FileFacts::default().is_empty());
    let v = serde_json::to_value(Properties::default()).unwrap();
    assert!(v.get("facts").is_none());
}

#[test]
fn plain_fields_default_when_missing() {
    let t: Block = serde_json::from_str(r#"{"type":"table"}"#).unwrap();
    assert!(matches!(t, Block::Table { header_rows: 0, .. }));
    let l: Block = serde_json::from_str(r#"{"type":"list"}"#).unwrap();
    assert!(matches!(l, Block::List { ordered: false, .. }));
    let a: Asset = serde_json::from_str(r#"{"id":"a","sha256":"00","mime":"image/png"}"#).unwrap();
    assert!(!a.needs_vision);
    let p: Parameter = serde_json::from_str(r#"{"anchor":"S!A1"}"#).unwrap();
    assert_eq!(p.read_by, 0);
    let i: Inline = serde_json::from_str(r#"{"type":"link","target":"x"}"#).unwrap();
    assert!(matches!(
        i,
        Inline::Link {
            internal: false,
            ..
        }
    ));
}

#[test]
fn wiki_flag_is_skipped_when_false_and_read_back() {
    let link = |wiki| Inline::Link {
        target: "note".into(),
        title: None,
        internal: true,
        wiki,
        inlines: Vec::new(),
    };
    let plain = serde_json::to_string(&link(false)).unwrap();
    assert!(!plain.contains("wiki"), "{plain}");
    let wiki = serde_json::to_string(&link(true)).unwrap();
    assert!(wiki.contains("\"wiki\":true"), "{wiki}");
    assert_eq!(serde_json::from_str::<Inline>(&wiki).unwrap(), link(true));
    assert_eq!(serde_json::from_str::<Inline>(&plain).unwrap(), link(false));
}

#[test]
fn source_info_copies_the_source_fields() {
    let src = Source {
        path: Some(std::path::PathBuf::from("/data/a.txt")),
        name: "a.txt".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(b"hello".to_vec())),
        sha256: "abc".into(),
        size: 5,
        format: FormatId::Text,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "utf-8".into(),
        },
        modified: Some("2026-10-19T00:00:00Z".into()),
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    let info = rezzer_model::source_info(&src);
    assert_eq!(info.path.as_deref(), Some("/data/a.txt"));
    assert_eq!(info.name, "a.txt");
    assert_eq!(info.sha256, "abc");
    assert_eq!(info.size, 5);
    assert_eq!(info.format, FormatId::Text);
    assert_eq!(info.detection.evidence, "utf-8");
    assert_eq!(info.modified.as_deref(), Some("2026-10-19T00:00:00Z"));
    assert_eq!(info.encoding, None);
    assert_eq!(info.reader, None);
}

#[test]
fn images_rules_and_alignment_round_trip() {
    let img = Inline::Image {
        target: "a.png".into(),
        alt: "A".into(),
        title: None,
    };
    let j = serde_json::to_value(&img).unwrap();
    assert_eq!(
        j,
        serde_json::json!({"type": "image", "target": "a.png", "alt": "A"})
    );
    assert_eq!(serde_json::from_value::<Inline>(j).unwrap(), img);
    assert_eq!(
        serde_json::to_value(Inline::LineBreak).unwrap(),
        serde_json::json!({"type": "line_break"})
    );
    let r: Block = serde_json::from_str(r#"{"type":"rule"}"#).unwrap();
    assert_eq!(r, Block::Rule { anchor: None });
    let t: Block =
        serde_json::from_str(r#"{"type":"table","alignments":["left","none"]}"#).unwrap();
    assert!(
        matches!(&t, Block::Table { alignments, .. } if alignments == &[Align::Left, Align::None])
    );
    let s: Inline = serde_json::from_str(r#"{"type":"text","text":"x","strike":true}"#).unwrap();
    assert!(matches!(s, Inline::Text { strike: true, .. }));
}

#[test]
fn formula_note_is_optional() {
    let json = r#"{"anchor":"A1","expression":"=1","dialect":"excel"}"#;
    let f: Formula = serde_json::from_str(json).expect("formula without note");
    assert_eq!(f.note, None);
    let back = serde_json::to_string(&f).unwrap();
    assert!(!back.contains("note"), "{back}");
    let with = Formula {
        note: Some("seen in data".into()),
        ..f
    };
    let back = serde_json::to_string(&with).unwrap();
    assert!(back.contains(r#""note":"seen in data""#), "{back}");
}

#[test]
fn shared_helpers() {
    use rezzer_model::{column_letter, plain_text};
    assert_eq!(
        Inline::plain("a"),
        Inline::Text {
            text: "a".into(),
            emphasis: false,
            strong: false,
            strike: false,
            mark: None,
            no_label: false,
        }
    );
    assert_eq!(
        Block::paragraph(vec![Inline::plain("a")]),
        Block::Paragraph {
            inlines: vec![Inline::plain("a")],
            role: None,
            anchor: None,
        }
    );
    for (i, l) in [(0, "A"), (25, "Z"), (26, "AA"), (701, "ZZ"), (702, "AAA")] {
        assert_eq!(column_letter(i), l);
    }
    let list = vec![
        Inline::plain("a"),
        Inline::LineBreak,
        Inline::Link {
            target: "x".into(),
            title: None,
            internal: false,
            wiki: false,
            inlines: vec![Inline::Code { text: "b".into() }],
        },
        Inline::Status {
            text: "c".into(),
            color: rezzer_model::StatusColor::Red,
        },
        Inline::FootnoteRef { id: "1".into() },
    ];
    assert_eq!(plain_text(&list), "a bc");
}

#[test]
fn parameter_path_roundtrips() {
    let with_path = Parameter {
        anchor: Anchor("Lining!C7".into()),
        name: None,
        label: Some("Lining / Loads / Dead".into()),
        value: None,
        unit: None,
        unit_source: None,
        read_by: 1,
        path: vec!["Lining".into(), "Loads".into(), "Dead".into()],
    };
    let json = serde_json::to_value(&with_path).unwrap();
    assert_eq!(json["path"], serde_json::json!(["Lining", "Loads", "Dead"]));
    let back: Parameter = serde_json::from_value(json).unwrap();
    assert_eq!(back, with_path);
    // An empty path is left out, and JSON without one still reads.
    let bare = Parameter {
        path: Vec::new(),
        ..with_path
    };
    let json = serde_json::to_string(&bare).unwrap();
    assert!(!json.contains("path"), "{json}");
    let old: Parameter =
        serde_json::from_str(r#"{"anchor":"S!B2","label":"Span","read_by":2}"#).unwrap();
    assert!(old.path.is_empty());
    assert_eq!(old.label.as_deref(), Some("Span"));
}

#[test]
fn old_json_without_new_fields_still_reads() {
    let json = include_str!("fixtures/plan1-document.json");
    let doc: Document = serde_json::from_str(json).expect("plan 1 document reads");
    let f = &doc.facets.formulas[0];
    assert_eq!(f.kind, None);
    assert_eq!(f.range, None);
    assert_eq!(f.original, None);
    assert!(doc.facets.parameters.is_empty());
    assert!(doc.facets.rules.is_empty());
    let back = serde_json::to_string(&doc).unwrap();
    for key in ["parameters", "rules", "original", "\"range\"", "layout"] {
        assert!(!back.contains(key), "{key} leaked into {back}");
    }
}

#[test]
fn formula_kinds_serialize_snake_case() {
    let kinds = [
        (FormulaKind::Cell, "cell"),
        (FormulaKind::Shared, "shared"),
        (FormulaKind::Array, "array"),
        (FormulaKind::Spill, "spill"),
        (FormulaKind::DataTable, "data_table"),
        (FormulaKind::Name, "name"),
        (FormulaKind::Lambda, "lambda"),
    ];
    for (k, name) in kinds {
        assert_eq!(serde_json::to_string(&k).unwrap(), format!("\"{name}\""));
    }
}

#[test]
fn locate_cells_finds_the_area_of_each_point() {
    use rezzer_model::{CellArea, locate_cells};
    let area = |top, left, bottom, right| CellArea {
        top,
        left,
        bottom,
        right,
    };
    // X ends above Z; Y lies left of where the point is; Z starts later with a smaller left.
    let areas = [area(0, 0, 5, 10), area(10, 5, 20, 6), area(25, 0, 60, 9)];
    let points = [(3, 7), (15, 5), (15, 7), (50, 7), (50, 20), (70, 0)];
    assert_eq!(
        locate_cells(&areas, &points),
        [Some(0), Some(1), None, Some(2), None, None]
    );
    assert_eq!(locate_cells(&[], &[(0, 0)]), [None]);
}

#[test]
fn locate_cells_finds_the_holder_past_many_overlapping_areas() {
    use rezzer_model::{CellArea, locate_cells};
    // An outer area A1:CA10 and 65 one-column areas in B, C, ... inside it. A point right of
    // all of them still goes to the outer area.
    let mut areas = vec![CellArea {
        top: 0,
        left: 0,
        bottom: 9,
        right: 78,
    }];
    for col in 1..=65u32 {
        areas.push(CellArea {
            top: 0,
            left: col,
            bottom: 9,
            right: col,
        });
    }
    assert_eq!(locate_cells(&areas, &[(4, 70), (4, 3)]), [Some(0), Some(3)]);
}

#[test]
fn locate_cells_gives_overlapping_areas_to_the_innermost() {
    use rezzer_model::{CellArea, locate_cells};
    let area = |top, left, bottom, right| CellArea {
        top,
        left,
        bottom,
        right,
    };
    // A damaged file: an outer range, an inner one right of its left edge and one with the
    // same left column. A point goes to the smallest area that holds it.
    let areas = [area(0, 0, 20, 10), area(2, 3, 8, 5), area(12, 0, 14, 2)];
    let points = [(4, 4), (4, 7), (13, 1), (16, 1), (30, 0)];
    assert_eq!(
        locate_cells(&areas, &points),
        [Some(1), Some(0), Some(2), Some(0), None]
    );
}

#[test]
fn table_headings_follow_the_heading_nesting() {
    use rezzer_model::table_headings;
    let heading = |level, text: &str, anchor: Option<&str>| Block::Heading {
        level,
        inlines: vec![Inline::plain(text), Inline::Code { text: "x".into() }],
        anchor: anchor.map(|a| Anchor(a.into())),
    };
    let table = |range: &str| Block::Table {
        caption: None,
        header_rows: 0,
        role: None,
        rows: Vec::new(),
        alignments: Vec::new(),
        anchor: None,
        layout: Some(Box::new(TableLayout {
            kind: LayoutKind::Table,
            key: format!("S!{range}"),
            range: range.into(),
            data: None,
            header_rows: Vec::new(),
            header_paths: Vec::new(),
            label_cols: 0,
            total_columns: Vec::new(),
            certainty: Certainty::Rule,
            found_by: Vec::new(),
            unsure: Vec::new(),
            rows: Vec::new(),
            hidden_header: false,
        })),
    };
    let blocks = [
        heading(3, "Lining ", Some("S!A1")),
        table("A1:B2"),
        heading(4, "Loads", Some("S!A3")),
        heading(5, "Table A3:B4", None),
        table("A3:B4"),
        heading(3, "Table D1:E2", None),
        table("D1:E2"),
    ];
    let found = table_headings(&blocks);
    let found: Vec<(&str, Vec<&str>)> = found
        .iter()
        .map(|(r, h)| (*r, h.iter().map(String::as_str).collect()))
        .collect();
    // Code text is kept; a generated heading adds nothing and closes the deeper ones.
    assert_eq!(
        found,
        [
            ("A1:B2", vec!["Lining x"]),
            ("A3:B4", vec!["Lining x", "Loadsx"]),
            ("D1:E2", vec![]),
        ]
    );
}

#[test]
fn source_info_roundtrip_with_file_facts() {
    let src = Source {
        path: Some(std::path::PathBuf::from("/data/a.pdf")),
        name: "a.pdf".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(b"%PDF-1.4\n".to_vec())),
        sha256: "abc".into(),
        size: 9,
        format: FormatId::Pdf,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "%PDF- header".into(),
        },
        modified: Some("2026-10-19T00:00:00Z".into()),
        created: Some("2026-10-18T07:00:00Z".into()),
        downloaded_from: Some("https://example.org/a.pdf".into()),
        file_tags: vec!["Rot".into(), "Projekt".into()],
    };
    let info = rezzer_model::source_info(&src);
    assert_eq!(info.created.as_deref(), Some("2026-10-18T07:00:00Z"));
    assert_eq!(
        info.downloaded_from.as_deref(),
        Some("https://example.org/a.pdf")
    );
    assert_eq!(info.file_tags, ["Rot", "Projekt"]);
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["created"], "2026-10-18T07:00:00Z");
    assert_eq!(json["downloaded_from"], "https://example.org/a.pdf");
    assert_eq!(json["file_tags"], serde_json::json!(["Rot", "Projekt"]));
    let back: SourceInfo = serde_json::from_value(json).unwrap();
    assert_eq!(back, info);
}

#[test]
fn old_json_without_file_facts_reads() {
    let json = include_str!("fixtures/plan1-document.json");
    let doc: Document = serde_json::from_str(json).expect("plan 1 document reads");
    assert_eq!(doc.source.created, None);
    assert_eq!(doc.source.downloaded_from, None);
    assert!(doc.source.file_tags.is_empty());
    let back = serde_json::to_value(&doc).unwrap();
    for key in ["created", "downloaded_from", "file_tags"] {
        assert!(
            back["source"].get(key).is_none(),
            "{key} leaked into {back}"
        );
    }
    assert_eq!(MODEL_VERSION, 1);
}

#[test]
fn barcode_place_roundtrips() {
    let code = Barcode {
        symbology: "Code 128".into(),
        text: Some("0000000001".into()),
        base64: None,
        bytes: 10,
        bounds: Some([40.0, 760.0, 200.0, 780.0]),
        place: Some("top left of the page".into()),
    };
    let json = serde_json::to_value(&code).unwrap();
    assert_eq!(json["place"], "top left of the page");
    assert_eq!(json["box"], serde_json::json!([40.0, 760.0, 200.0, 780.0]));
    let back: Barcode = serde_json::from_value(json).unwrap();
    assert_eq!(back, code);
    // A code without a place writes no key and reads back without one.
    let old = serde_json::json!({"symbology": "QR Code", "text": "x", "bytes": 1});
    let back: Barcode = serde_json::from_value(old).unwrap();
    assert_eq!(back.place, None);
    assert!(serde_json::to_value(&back).unwrap().get("place").is_none());
    assert_eq!(MODEL_VERSION, 1);
}

#[test]
fn found_title_and_date_roundtrip() {
    let doc = full_document();
    let json = serde_json::to_value(&doc).unwrap();
    let p = &json["properties"];
    assert_eq!(
        p["title_from"],
        "largest heading in the top third of page 1"
    );
    assert_eq!(
        p["document_date"],
        serde_json::json!({"date": "2026-02-01", "from": "date label Datum on page 1"})
    );
    let back: Document = serde_json::from_value(json).unwrap();
    assert_eq!(back, doc);
    // Properties without them write no key and read back without them.
    let old: Properties = serde_json::from_value(serde_json::json!({"title": "A"})).unwrap();
    assert_eq!(
        (old.title_from.as_ref(), old.document_date.as_ref()),
        (None, None)
    );
    let written = serde_json::to_value(&old).unwrap();
    assert!(written.get("title_from").is_none() && written.get("document_date").is_none());
    assert_eq!(MODEL_VERSION, 1);
}

#[test]
fn hex_is_lowercase_two_digits_a_byte() {
    assert_eq!(rezzer_model::text::hex(&[]), "");
    assert_eq!(
        rezzer_model::text::hex(&[0x00, 0x0f, 0xa0, 0xff]),
        "000fa0ff"
    );
    // The SHA-256 of "abc".
    let digest: [u8; 32] = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    assert_eq!(
        rezzer_model::text::hex(&digest),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

fn placed(kind: BoxKind, bounds: [f32; 4], anchor: Option<&str>) -> PlacedBox {
    PlacedBox {
        kind,
        bounds,
        anchor: anchor.map(|a| Anchor(a.into())),
    }
}

#[test]
fn geometry_is_not_serialized() {
    let plain = Document::new(src());
    let mut doc = plain.clone();
    let mut geometry = Geometry::default();
    assert!(geometry.add_page(1, [612.0, 792.0]));
    assert!(geometry.push(1, placed(BoxKind::Text, [10.0, 10.0, 100.0, 40.0], None)));
    doc.geometry = Some(Box::new(geometry));
    let json = serde_json::to_string(&doc).unwrap();
    assert!(!json.contains("geometry"), "{json}");
    assert_eq!(json, serde_json::to_string(&plain).unwrap());
    let back: Document = serde_json::from_str(&json).unwrap();
    assert!(back.geometry.is_none());
    assert_eq!(back, plain);
}

#[test]
fn schema_has_no_geometry() {
    let schema = schemars::schema_for!(Document);
    let value = serde_json::to_value(&schema).unwrap();
    assert!(value["properties"].get("geometry").is_none(), "{value}");
    assert!(!value.to_string().contains("geometry"), "{value}");
}

#[test]
fn push_caps_and_rejects_bad_bounds() {
    let mut g = Geometry::default();
    assert!(g.is_empty());
    assert!(!g.add_page(1, [0.0, 792.0]));
    assert!(!g.add_page(1, [f32::NAN, 792.0]));
    assert!(!g.add_page(1, [612.0, f32::INFINITY]));
    assert!(!g.add_page(1, [-1.0, 10.0]));
    assert!(g.add_page(1, [612.0, 792.0]));
    assert!(!g.add_page(1, [612.0, 792.0]), "a page already added");
    let ok = [0.0, 0.0, 10.0, 10.0];
    assert!(!g.push(2, placed(BoxKind::Rule, ok, None)), "unknown page");
    assert!(!g.push(1, placed(BoxKind::Rule, [f32::NAN, 0.0, 1.0, 1.0], None)));
    assert!(!g.push(
        1,
        placed(BoxKind::Rule, [0.0, 0.0, f32::INFINITY, 1.0], None)
    ));
    assert!(!g.push(1, placed(BoxKind::Rule, [5.0, 0.0, 1.0, 1.0], None)));
    assert!(!g.push(1, placed(BoxKind::Rule, [0.0, 5.0, 1.0, 1.0], None)));
    assert_eq!(g.len(), 0);
    // A zero-width box is a valid rule.
    assert!(g.push(1, placed(BoxKind::Rule, [3.0, 0.0, 3.0, 9.0], None)));
    for _ in 1..MAX_BOXES_PER_PAGE {
        assert!(g.push(1, placed(BoxKind::Text, ok, None)));
    }
    assert_eq!(g.len(), MAX_BOXES_PER_PAGE);
    assert!(!g.push(1, placed(BoxKind::Text, ok, None)));
    assert_eq!(g.len(), MAX_BOXES_PER_PAGE);
    // Another page has its own cap.
    assert!(g.add_page(2, [100.0, 100.0]));
    assert!(g.push(2, placed(BoxKind::Heading(2), ok, None)));
    assert_eq!(g.len(), MAX_BOXES_PER_PAGE + 1);
}

#[test]
fn box_of_finds_anchor() {
    let mut g = Geometry::default();
    g.add_page(1, [612.0, 792.0]);
    g.add_page(2, [612.0, 792.0]);
    g.push(1, placed(BoxKind::Text, [0.0, 0.0, 1.0, 1.0], None));
    g.push(1, placed(BoxKind::Table, [0.0, 0.0, 5.0, 5.0], Some("t1")));
    g.push(
        2,
        placed(BoxKind::Picture, [1.0, 1.0, 9.0, 9.0], Some("p1")),
    );
    let t = g.box_of(&Anchor("t1".into())).unwrap();
    assert_eq!(t.kind, BoxKind::Table);
    assert_eq!(
        g.box_of(&Anchor("p1".into())).unwrap().kind,
        BoxKind::Picture
    );
    assert!(g.box_of(&Anchor("nope".into())).is_none());
}

#[test]
fn many_pages_fill_fast() {
    // The work is counted (`work_steps`, debug builds only); time is only a safety stop for a
    // hang, far above any machine.
    let start = std::time::Instant::now();
    let before = rezzer_model::work_steps();
    let mut g = Geometry::default();
    for page in 1..=50_000u32 {
        assert!(g.add_page(page, [100.0, 100.0]));
        for i in 0..3 {
            let x = i as f32;
            assert!(g.push(page, placed(BoxKind::Text, [x, 0.0, x + 1.0, 1.0], None)));
        }
    }
    let filled = rezzer_model::work_steps();
    assert_eq!(g.len(), 150_000);
    assert!(
        !g.add_page(7, [100.0, 100.0]),
        "an earlier page is still known"
    );
    let after = rezzer_model::work_steps();
    let steps = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| b - a);
    if cfg!(debug_assertions) {
        // One step per page added (its check of the last page) and one per box pushed (the
        // last page is its page). A scan of the pages from the front would take billions.
        assert_eq!(steps(before, filled), Some(50_000 + 150_000));
        // An earlier page: the check of the last page, then the scan up to page 7.
        assert_eq!(steps(filled, after), Some(1 + 7));
    } else {
        assert_eq!(after, None);
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(60));
}

#[test]
fn spatial_round_trips_json() {
    use rezzer_model::{SpatialLine, SpatialPiece};
    let block = Block::Spatial {
        lines: vec![SpatialLine {
            pieces: vec![
                SpatialPiece {
                    col: 0,
                    text: "Name".into(),
                    spans: Vec::new(),
                },
                SpatialPiece {
                    col: 12,
                    text: "Betrag".into(),
                    spans: Vec::new(),
                },
            ],
        }],
        links: Vec::new(),
        grid: None,
        anchor: None,
    };
    let v = serde_json::to_value(&block).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"type": "spatial", "lines": [{"pieces": [
            {"col": 0, "text": "Name"}, {"col": 12, "text": "Betrag"}]}]})
    );
    let back: Block = serde_json::from_value(v).unwrap();
    assert_eq!(back, block);
}

#[test]
fn schema_has_spatial() {
    let schema = schemars::schema_for!(Document);
    let text = serde_json::to_string(&schema).unwrap();
    assert!(text.contains("\"spatial\""));
    assert!(text.contains("SpatialPiece"));
}

#[test]
fn region_note_round_trips() {
    use rezzer_model::{RegionAlternative, RegionKind, RegionNote};
    let note = RegionNote {
        anchor: Anchor("p1:t1".into()),
        page: 1,
        kind: RegionKind::Totals,
        bounds: [72.0, 100.25, 523.5, 180.0],
        certainty: Certainty::Rule,
        score: 1000,
        evidence: vec![Evidence::Rule {
            id: "pdf.borderless.totals_under".into(),
            detail: String::new(),
        }],
        alternatives: vec![RegionAlternative {
            kind: RegionKind::LabelValue,
            score: 400,
        }],
    };
    let plain = RegionNote {
        anchor: Anchor("p1:b2".into()),
        kind: RegionKind::Paragraph,
        alternatives: Vec::new(),
        ..note.clone()
    };
    let mut doc = Document::new(src());
    doc.regions = vec![note.clone(), plain.clone()];
    let v = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        v["regions"][0],
        serde_json::json!({
            "anchor": "p1:t1", "page": 1, "kind": "totals",
            "bounds": [72.0, 100.25, 523.5, 180.0], "certainty": "rule", "score": 1000,
            "evidence": [{"kind": "rule", "id": "pdf.borderless.totals_under"}],
            "alternatives": [{"kind": "label_value", "score": 400}]
        })
    );
    // Words of a rule are written; a rule without words writes no `detail`.
    let worded = Evidence::Rule {
        id: "pdf.ruled".into(),
        detail: "Found by: grid".into(),
    };
    assert_eq!(
        serde_json::to_value(&worded).unwrap()["detail"],
        "Found by: grid"
    );
    // No alternatives: the key is left out.
    assert!(v["regions"][1].get("alternatives").is_none(), "{v}");
    let back: Document = serde_json::from_value(v).unwrap();
    assert_eq!(back.regions, vec![note, plain]);
    // A document without regions writes no key, and a model without the key reads as empty.
    let empty = serde_json::to_string(&Document::new(src())).unwrap();
    assert!(!empty.contains("regions"), "{empty}");
    let back: Document = serde_json::from_str(&empty).unwrap();
    assert!(back.regions.is_empty());
    let schema = serde_json::to_string(&schemars::schema_for!(Document)).unwrap();
    assert!(schema.contains("RegionNote"), "{schema}");
}

#[test]
fn region_kinds_are_snake_case() {
    use rezzer_model::RegionKind;
    for (kind, name) in [
        (RegionKind::HeaderBand, "header_band"),
        (RegionKind::FootnoteLegend, "footnote_legend"),
        (RegionKind::LabelValue, "label_value"),
        (RegionKind::Preformatted, "preformatted"),
        (RegionKind::Spatial, "spatial"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), name);
    }
}

/// A cell's pictures go to JSON and back; a cell without one writes no `media` key.
#[test]
fn cell_media_round_trips() {
    use rezzer_model::{Cell, CellMedia, Inline};
    let mut cell = Cell::new(vec![Inline::plain("Kaffeebecher")]);
    let plain = serde_json::to_string(&cell).unwrap();
    assert!(!plain.contains("media"), "{plain}");
    cell.media.push(CellMedia {
        asset: "page-1-pic-1".into(),
        alt: Some("small picture".into()),
        place: None,
    });
    let json = serde_json::to_string(&cell).unwrap();
    assert!(
        json.contains("\"media\":[{\"asset\":\"page-1-pic-1\""),
        "{json}"
    );
    let back: Cell = serde_json::from_str(&json).unwrap();
    assert_eq!(back, cell);
    let old: Cell = serde_json::from_str(&plain).unwrap();
    assert!(old.media.is_empty());
}

#[test]
fn spatial_runs_are_blocks_in_a_row_that_join_at_one_column_of_the_page_grid() {
    use rezzer_model::{SpatialGrid, SpatialLine, SpatialPiece, spatial_runs};
    // A block of one line of two pieces: at the grid column `col`, joining the block before
    // it or not; `None` for a block whose place on the page is not known.
    let spatial = |grid: Option<(u32, bool)>| Block::Spatial {
        lines: vec![SpatialLine {
            pieces: [(0, "a"), (10, "b")]
                .iter()
                .map(|(col, text)| SpatialPiece {
                    col: *col,
                    text: (*text).into(),
                    spans: Vec::new(),
                })
                .collect(),
        }],
        links: Vec::new(),
        grid: grid.map(|(col, joins)| SpatialGrid { col, joins }),
        anchor: None,
    };
    let media = || Block::Media {
        asset: "a".into(),
        alt: None,
        anchor: None,
        place: None,
    };
    let text = || Block::paragraph(vec![Inline::plain("text")]);
    let blocks = vec![
        // 0, 2 and 3 are a run: each joins the one before it at one column, media aside.
        spatial(Some((4, false))),
        media(),
        spatial(Some((4, true))),
        spatial(Some((4, true))),
        // The same column, but it does not join: a block alone is no run.
        spatial(Some((4, false))),
        text(),
        // The same piece columns without a grid: the place is not known, so no run. A block
        // that says it joins a block without a grid starts a run of its own.
        spatial(None),
        spatial(None),
        spatial(Some((4, true))),
        // It joins, but at another column of the page: no run.
        spatial(Some((9, true))),
        text(),
        // Another block between ends a run; the first block of a run may say that it joins.
        spatial(Some((0, true))),
        text(),
        spatial(Some((0, true))),
        spatial(Some((0, true))),
    ];
    assert_eq!(spatial_runs(&blocks), vec![vec![0, 2, 3], vec![13, 14]]);
    assert!(spatial_runs(&[]).is_empty());
}

fn ordered_list(start: Option<u32>) -> Block {
    Block::List {
        ordered: true,
        start,
        items: vec![
            vec![Block::Paragraph {
                inlines: vec![text("Alpha")],
                role: None,
                anchor: None,
            }],
            vec![Block::Paragraph {
                inlines: vec![text("Beta")],
                role: None,
                anchor: None,
            }],
        ],
        anchor: None,
    }
}

#[test]
fn a_list_start_is_left_out_of_the_json_when_it_is_one() {
    let json = serde_json::to_string(&ordered_list(None)).unwrap();
    assert!(!json.contains("start"), "{json}");
    let json = serde_json::to_string(&ordered_list(Some(16))).unwrap();
    assert!(json.contains(r#""start":16"#), "{json}");
}

#[test]
fn a_list_starting_at_one_serializes_as_in_0_1_0() {
    // An ordered list object as v0.1.0 wrote it: lines 45 to 142 of
    // `v0.1.0:tests/corpus/snapshots/md-wikilinks-foam-docs.md.json.snap`. The text is from the
    // Foam docs (MIT), listed in `tests/corpus/MANIFEST.md`.
    let fixture = include_str!("fixtures/list-0.1.0.json");
    let block: Block = serde_json::from_str(fixture).expect("a 0.1.0 list reads");
    let Block::List { ordered, start, .. } = &block else {
        panic!("{block:?}");
    };
    assert!(*ordered);
    assert_eq!(*start, None);
    let written = serde_json::to_value(&block).unwrap();
    let expected: serde_json::Value = serde_json::from_str(fixture).unwrap();
    assert_eq!(written, expected);
}

/// Walks a JSON schema and calls `f` on every object in it.
fn each_object(
    value: &serde_json::Value,
    f: &mut dyn FnMut(&serde_json::Map<String, serde_json::Value>),
) {
    match value {
        serde_json::Value::Object(map) => {
            f(map);
            for v in map.values() {
                each_object(v, f);
            }
        }
        serde_json::Value::Array(list) => {
            for v in list {
                each_object(v, f);
            }
        }
        _ => {}
    }
}

#[test]
fn no_model_type_forbids_unknown_fields() {
    // A 0.1.0 consumer reads past a field it does not know, such as a list's start, only when
    // no model type forbids unknown fields.
    let schema = serde_json::to_value(schemars::schema_for!(Document)).unwrap();
    let mut forbids = 0;
    let mut lists = 0;
    each_object(&schema, &mut |map| {
        if map.get("additionalProperties") == Some(&serde_json::Value::Bool(false)) {
            forbids += 1;
        }
        let Some(props) = map.get("properties").and_then(|p| p.as_object()) else {
            return;
        };
        if props.contains_key("ordered") && props.contains_key("start") {
            lists += 1;
            let required = map.get("required").and_then(|r| r.as_array());
            assert!(
                !required.is_some_and(|r| r.iter().any(|k| k == "start")),
                "a list's start is required: {map:?}"
            );
        }
    });
    assert_eq!(forbids, 0, "{schema}");
    assert_eq!(lists, 1, "{schema}");
}

#[test]
fn a_list_start_round_trips() {
    for start in [None, Some(0), Some(16), Some(999_999_999), Some(u32::MAX)] {
        let list = ordered_list(start);
        let json = serde_json::to_string(&list).unwrap();
        let back: Block = serde_json::from_str(&json).unwrap();
        assert_eq!(back, list, "{json}");
    }
}

#[test]
fn old_json_without_page_cite_or_group_still_reads() {
    // A model written before the page facet: no `page`, no `cite`, no `group`.
    let json = include_str!("fixtures/plan1-document.json");
    let doc: Document = serde_json::from_str(json).expect("old document reads");
    assert_eq!(doc.facets.page, None);
    let back = serde_json::to_string(&doc).unwrap();
    for key in ["\"page\"", "cite", "group"] {
        assert!(!back.contains(key), "{key} leaked into {back}");
    }
    let quote: Block = serde_json::from_str(r#"{"kind":"quote","blocks":[]}"#)
        .or_else(|_| serde_json::from_str(r#"{"type":"quote","blocks":[]}"#))
        .expect("a quote without cite reads");
    assert!(matches!(quote, Block::Quote { cite: None, .. }));
    let field: FormField =
        serde_json::from_str(r#"{"anchor":"field:a","name":"a","kind":"text"}"#).unwrap();
    assert_eq!(field.group, None);
    // A quote and a field without the new keys serialise without them.
    let q = Block::Quote {
        blocks: vec![],
        cite: None,
        kind: None,
        anchor: None,
    };
    assert!(!serde_json::to_string(&q).unwrap().contains("cite"));
    assert!(!serde_json::to_string(&field).unwrap().contains("group"));
}

#[test]
fn quote_cite_and_field_group_round_trip() {
    let q = Block::Quote {
        blocks: vec![],
        cite: Some("https://example.com/source".into()),
        kind: None,
        anchor: None,
    };
    let json = serde_json::to_string(&q).unwrap();
    assert!(
        json.contains(r#""cite":"https://example.com/source""#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Block>(&json).unwrap(), q);
    let mut f: FormField =
        serde_json::from_str(r#"{"anchor":"field:a","name":"a","kind":"text"}"#).unwrap();
    f.group = Some("Shipping".into());
    let json = serde_json::to_string(&f).unwrap();
    assert!(json.contains(r#""group":"Shipping""#), "{json}");
    assert_eq!(serde_json::from_str::<FormField>(&json).unwrap(), f);
}

fn full_page() -> Page {
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    Page {
        parser: "xml-then-html".into(),
        doctype: Some("html".into()),
        encoding_from: "meta".into(),
        declared_encoding: Some("windows-1252".into()),
        title: Some("A page".into()),
        base: Some("https://example.com/dir/".into()),
        base_target: Some("_blank".into()),
        canonical: Some("https://example.com/a".into()),
        source_url: Some(SourceUrl {
            url: "https://example.com/a".into(),
            from: "saved-from comment".into(),
        }),
        saved: Some(SavedBy {
            tool: Some("SingleFile".into()),
            date: Some("2026-11-23T10:00:00+01:00".into()),
            date_written: Some("Mon Nov 23 2026 10:00:00 GMT+0100".into()),
        }),
        meta: vec![pair("csrf-token", "value withheld"), pair("author", "Jo")],
        open_graph: vec![pair("og:title", "A page")],
        twitter: vec![pair("twitter:card", "summary")],
        refresh: Some(Refresh {
            seconds: 5,
            target: Some("/next".into()),
        }),
        links: vec![HeadLink {
            rel: "alternate".into(),
            href: "/feed.xml".into(),
            resolved: Some("https://example.com/feed.xml".into()),
            media_type: Some("application/rss+xml".into()),
            hreflang: Some("en".into()),
            title: Some("Feed".into()),
        }],
        dates: vec![PageDate {
            key: "published".into(),
            value: "2026-11-01".into(),
            source: "json-ld".into(),
        }],
        entities: vec![
            Entity {
                types: vec!["Article".into()],
                type_addresses: Vec::new(),
                id: Some("#a".into()),
                name: Some("A page".into()),
                source: "json-ld".into(),
                name_cut: true,
                properties: vec![
                    EntityProperty {
                        key: "author".into(),
                        value: String::new(),
                        entity: Some(1),
                        cut: false,
                    },
                    EntityProperty {
                        key: "description".into(),
                        value: "The start".into(),
                        entity: None,
                        cut: true,
                    },
                ],
                more_properties: 3,
                foreign_context: true,
            },
            Entity {
                types: vec!["Person".into()],
                type_addresses: vec!["https://schema.org/Person".into()],
                name: Some("Jo".into()),
                source: "microdata".into(),
                ..Entity::default()
            },
        ],
        main_entity: Some(0),
        json_ld_raw: vec!["{broken".into()],
        landmarks: vec![Landmark {
            kind: "navigation".into(),
            label: Some("Main".into()),
            anchor: Some(Anchor("chrome:1".into())),
            section: Some(Anchor("h:navigation-main".into())),
            moved: true,
            place: Some("before the article".into()),
            characters: 120,
        }],
        link_list: vec![PageLink {
            href: "/x".into(),
            target: "https://example.com/x".into(),
            text: "x".into(),
            rel: vec!["nofollow".into()],
            anchor: Some(Anchor("id:x".into())),
        }],
        more_links: 7,
        link_stats: LinkStats {
            internal: 2,
            external: 1,
            broken: 1,
            broken_first: vec!["#gone".into()],
            by_scheme: vec![("https".into(), 3)],
            top_hosts: vec![("example.com".into(), 2)],
        },
        tables: vec![TableNote {
            anchor: Some(Anchor("t:1".into())),
            header_column: true,
            sort_keys: vec![("Name".into(), 1)],
            layout: Some("one-column".into()),
            description: Some("Prices".into()),
        }],
        pictures: vec![PictureNote {
            target: "data:image/png;3 bytes".into(),
            alt: Some("logo".into()),
            width: Some("10".into()),
            height: Some("10".into()),
            kind: "data".into(),
            sources: vec!["a.png 1x".into()],
            source_list: Some(0),
            decorative: vec!["alt".into()],
            dropped: Some("data:image/png".into()),
        }],
        picture_sources: vec![vec!["b.png".into()]],
        mhtml: Some(MhtmlFacts {
            parts: 4,
            unused_parts: 1,
            root_location: Some("https://example.com/a".into()),
        }),
        counts: PageCounts {
            scripts: 3,
            data_blocks: 1,
            largest_data_block: Some(("__NEXT_DATA__".into(), 120_000)),
            handlers: 2,
            comments: 4,
            browser_links: 3,
            templates: 1,
            layout_tables: 2,
            figures: 3,
            code_language_unread: 4,
            frames: 1,
            tracking_pixels: 1,
            spacers: 2,
            withheld: 1,
            custom_elements: vec![("x-widget".into(), 2)],
        },
    }
}

#[test]
fn page_facet_round_trips_and_empty_fields_are_left_out() {
    let mut doc = Document::new(src());
    doc.facets.page = Some(full_page());
    let json = serde_json::to_string(&doc).unwrap();
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(doc, back);
    assert!(json.contains(r#""type":"application/rss+xml""#), "{json}");
    assert!(!json.contains("media_type"), "{json}");

    // An empty page is `{}`: nothing of it is written.
    doc.facets.page = Some(Page::default());
    let json = serde_json::to_string(&doc).unwrap();
    assert!(json.contains(r#""page":{}"#), "{json}");
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(back.facets.page, Some(Page::default()));
    // Without a page the key is absent.
    doc.facets.page = None;
    assert!(!serde_json::to_string(&doc).unwrap().contains("\"page\""));
    // Every nested type reads from `{}` and writes `{}` again.
    let v = serde_json::to_value(full_page()).unwrap();
    for key in [
        "source_url",
        "saved",
        "refresh",
        "mhtml",
        "counts",
        "link_stats",
    ] {
        assert!(v[key].is_object(), "{key}");
    }
    let empty = serde_json::to_value(Page {
        counts: PageCounts::default(),
        ..Page::default()
    })
    .unwrap();
    assert_eq!(empty, serde_json::json!({}));
}

#[test]
fn json_schema_names_page_and_cite() {
    let schema = schemars::schema_for!(Document);
    let text = serde_json::to_string(&schema).unwrap();
    for name in [
        "Page",
        "SourceUrl",
        "SavedBy",
        "Refresh",
        "HeadLink",
        "PageDate",
        "Entity",
        "EntityProperty",
        "Landmark",
        "PageLink",
        "LinkStats",
        "TableNote",
        "PictureNote",
        "MhtmlFacts",
        "PageCounts",
    ] {
        assert!(text.contains(&format!("\"{name}\"")), "{name} missing");
    }
    for field in ["\"cite\"", "\"group\"", "\"json_ld_raw\"", "\"more_links\""] {
        assert!(text.contains(field), "{field} missing");
    }
}

#[test]
fn old_json_without_mail_facets_still_reads() {
    // Models written before the mail facets: no `mail`, no `links`, no `attachment`.
    let doc: Document = serde_json::from_str(include_str!("fixtures/plan1-document.json"))
        .expect("old model reads");
    let facets: rezzer_model::Facets = serde_json::from_str("{}").unwrap();
    for facets in [&doc.facets, &facets] {
        assert_eq!(facets.mail, None);
        assert!(facets.links.is_empty());
        assert_eq!(facets.attachment, None);
        let v = serde_json::to_value(facets).unwrap();
        for key in ["mail", "links", "attachment"] {
            assert!(v.get(key).is_none(), "{key} leaked into {v}");
        }
    }
}

fn addr(name: Option<&str>, address: Option<&str>, group: Option<&str>) -> MailAddress {
    MailAddress {
        name: name.map(Into::into),
        address: address.map(Into::into),
        group: group.map(Into::into),
    }
}

fn mref(id: &str, key: &str) -> MailRef {
    MailRef {
        id: id.into(),
        key: key.into(),
    }
}

fn full_mail() -> MailFacts {
    MailFacts {
        id: Some("a@example.com".into()),
        key: "2026-12-05-a-example-com-1a2b".into(),
        id_from: Some("content".into()),
        thread: "2026-12-01-root-example-com-3c4d".into(),
        date: Some("2026-12-05T10:00:00+01:00".into()),
        date_written: Some("Sat, 5 Dec 2026 10:00:00 +0100".into()),
        subject: Some("Re: plan".into()),
        from: vec![addr(Some("Ann"), Some("ann@example.com"), None)],
        to: vec![
            addr(None, Some("bob@example.com"), Some("Team")),
            addr(Some("undisclosed-recipients"), None, None),
        ],
        cc: vec![addr(Some("Cy"), Some("cy@example.com"), None)],
        bcc: vec![addr(None, Some("dee@example.com"), None)],
        reply_to: vec![addr(None, Some("list@example.com"), None)],
        folders: vec!["INBOX".into(), "Archive/2026".into()],
        account: Some("0A1B2C3D-0000-4000-8000-00000000000A".into()),
        direction: Some("received".into()),
        labels: vec!["important".into(), "work".into()],
        source_format: "emlx".into(),
        resource: Some("Mail/V10/INBOX.mbox/1.emlx".into()),
        in_reply_to: vec![mref("root@example.com", "2026-12-01-root-example-com-3c4d")],
        references: vec![mref("root@example.com", "2026-12-01-root-example-com-3c4d")],
        attachments: vec![MailAttachment {
            name: Some("report.pdf".into()),
            mime: "application/pdf".into(),
            size: 1234,
            sha256: "ab".repeat(32),
            key: "abababab".into(),
            part: "2".into(),
            inline: true,
        }],
        forwards: vec![mref("fwd@example.com", "2026-11-30-fwd-example-com-5e6f")],
        copies: Some(MailCopies {
            count: 2,
            differ: true,
        }),
    }
}

#[test]
fn mail_facets_round_trip_and_empty_fields_are_left_out() {
    let mut doc = Document::new(src());
    doc.facets.mail = Some(full_mail());
    doc.facets.links = vec![DocLink {
        kind: "attachment-of".into(),
        target: "mail/2026-12-05-a-example-com-1a2b".into(),
    }];
    doc.facets.attachment = Some(AttachmentFacts {
        sha256: "cd".repeat(32),
        names: vec!["a.pdf".into(), "b.pdf".into()],
    });
    let json = serde_json::to_string(&doc).unwrap();
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(doc, back);
    // The new facets follow `page`, in this order.
    let at = |key: &str| json.find(&format!("\"{key}\":")).unwrap();
    assert!(
        at("mail") < at("links") && at("links") < at("attachment"),
        "{json}"
    );
    let v = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        v["facets"]["mail"]["to"][1],
        serde_json::json!({"name": "undisclosed-recipients"})
    );
    assert_eq!(v["facets"]["mail"]["to"][0]["group"], "Team");
    assert_eq!(v["facets"]["mail"]["attachments"][0]["inline"], true);
    assert_eq!(
        v["facets"]["mail"]["copies"],
        serde_json::json!({"count": 2, "differ": true})
    );

    // Every type reads from `{}` and writes `{}` again.
    let empty = serde_json::json!({});
    assert_eq!(serde_json::to_value(MailFacts::default()).unwrap(), empty);
    assert_eq!(serde_json::to_value(MailAddress::default()).unwrap(), empty);
    assert_eq!(serde_json::to_value(MailRef::default()).unwrap(), empty);
    assert_eq!(
        serde_json::to_value(MailAttachment::default()).unwrap(),
        empty
    );
    assert_eq!(serde_json::to_value(MailCopies::default()).unwrap(), empty);
    assert_eq!(serde_json::to_value(DocLink::default()).unwrap(), empty);
    assert_eq!(
        serde_json::to_value(AttachmentFacts::default()).unwrap(),
        empty
    );
    assert_eq!(
        serde_json::from_str::<MailFacts>("{}").unwrap(),
        MailFacts::default()
    );
    assert_eq!(
        serde_json::from_str::<MailAttachment>("{}").unwrap(),
        MailAttachment::default()
    );
    assert_eq!(
        serde_json::from_str::<MailCopies>("{}").unwrap(),
        MailCopies::default()
    );

    // An empty mail facet is `{}`; without the facets the keys are absent.
    doc.facets.mail = Some(MailFacts::default());
    doc.facets.links.clear();
    doc.facets.attachment = None;
    let json = serde_json::to_string(&doc).unwrap();
    assert!(json.contains(r#""mail":{}"#), "{json}");
    doc.facets.mail = None;
    let v = serde_json::to_value(&doc).unwrap();
    assert!(
        v.get("facets")
            .is_none_or(|f| f.as_object().is_some_and(|m| m.is_empty())),
        "{v}"
    );
}

#[test]
fn json_schema_names_mail_links_and_attachment() {
    let schema = schemars::schema_for!(Document);
    let text = serde_json::to_string(&schema).unwrap();
    for name in [
        "MailFacts",
        "MailAddress",
        "MailRef",
        "MailAttachment",
        "MailCopies",
        "DocLink",
        "AttachmentFacts",
    ] {
        assert!(text.contains(&format!("\"{name}\"")), "{name} missing");
    }
    let value = serde_json::to_value(&schema).unwrap();
    let facets = &value["$defs"]["Facets"]["properties"];
    for field in ["mail", "links", "attachment"] {
        assert!(facets[field].is_object(), "{field} missing in {facets}");
    }
    let formats = serde_json::to_string(&value["$defs"]["FormatId"]).unwrap();
    assert!(formats.contains("\"emlx\""), "{formats}");
    assert_eq!(MODEL_VERSION, 1);
}

#[test]
fn emlx_format_name() {
    assert_eq!(serde_json::to_string(&FormatId::Emlx).unwrap(), "\"emlx\"");
    assert_eq!(
        serde_json::from_str::<FormatId>("\"emlx\"").unwrap(),
        FormatId::Emlx
    );
}

// The main content rule the description and the Overview share.

#[test]
fn field_form_reads_only_form_anchors() {
    use rezzer_model::field_form;
    assert_eq!(field_form("field:form2/s"), Some("field:form2/"));
    assert_eq!(field_form("field:p-form12/a/b"), Some("field:p-form12/"));
    assert_eq!(field_form("field:a/b"), None);
    assert_eq!(field_form("field:form/x"), None);
    assert_eq!(field_form("field:q"), None);
}

#[test]
fn main_content_counts_apart_from_the_moved_chrome() {
    use rezzer_model::{
        Anchor, Block, Inline, Landmark, Page, main_content, main_content_fields, only_field_marks,
    };
    let mark = |a: &str| Block::Paragraph {
        inlines: vec![Inline::AnchorMark {
            anchor: Anchor(a.into()),
        }],
        role: None,
        anchor: None,
    };
    let text = |t: &str| Inline::Text {
        text: t.into(),
        emphasis: false,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    };
    assert!(!only_field_marks(&[text(" ")]));
    assert!(!only_field_marks(&[
        Inline::AnchorMark {
            anchor: Anchor("field:a".into())
        },
        text("x")
    ]));
    let mut doc = Document::new(src());
    doc.body = vec![
        Block::Heading {
            level: 2,
            inlines: vec![text("H")],
            anchor: None,
        },
        Block::Paragraph {
            inlines: vec![text("Body.")],
            role: None,
            anchor: None,
        },
        mark("field:form1/q"),
        Block::Section {
            kind: rezzer_model::SectionKind::Other,
            title: None,
            anchor: Some(Anchor("h:outside".into())),
            blocks: vec![
                Block::Heading {
                    level: 9,
                    inlines: vec![text("Menu")],
                    anchor: None,
                },
                mark("field:form2/s"),
            ],
        },
    ];
    let field = |a: &str| rezzer_model::FormField {
        anchor: Anchor(a.into()),
        name: a.into(),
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
    };
    doc.facets.fields = vec![
        field("field:form1/q"),
        field("field:form1/token"),
        field("field:form2/s"),
        field("field:form2/token"),
        field("field:lone"),
    ];
    // Without moved chrome every field counts and the section is main content too.
    assert_eq!(main_content_fields(&doc), 5);
    assert_eq!(main_content(&doc).heading_count(), 2);
    doc.facets.page = Some(Page {
        landmarks: vec![Landmark {
            kind: "outside".into(),
            moved: true,
            section: Some(Anchor("h:outside".into())),
            ..Landmark::default()
        }],
        ..Page::default()
    });
    let mc = main_content(&doc);
    assert_eq!(mc.headings, [0, 1, 0, 0, 0, 0]);
    assert_eq!(mc.paragraphs, 1);
    // q and its form's hidden token, and the field outside any form; not the chrome's two.
    assert_eq!(main_content_fields(&doc), 3);
}

/// The structure of the main content: data tables, lists by kind and code blocks by language,
/// none of the moved chrome's; a table with a role or a sheet region is no data table.
#[test]
fn main_content_counts_tables_lists_and_code_apart_from_the_moved_chrome() {
    use rezzer_model::{Anchor, Block, Inline, Landmark, Page, main_content};
    let text = |t: &str| Inline::Text {
        text: t.into(),
        emphasis: false,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    };
    let table = |role: Option<&str>| Block::Table {
        caption: None,
        header_rows: 0,
        role: role.map(str::to_string),
        rows: vec![vec![Cell::new(vec![text("x")])]],
        alignments: Vec::new(),
        anchor: None,
        layout: None,
    };
    let list = |ordered: bool, items: Vec<Vec<Block>>| Block::List {
        ordered,
        start: None,
        items,
        anchor: None,
    };
    let code = |lang: Option<&str>| Block::Code {
        lang: lang.map(str::to_string),
        text: "x".into(),
        anchor: None,
    };
    let mut doc = Document::new(src());
    doc.body = vec![
        table(None),
        table(Some("summary")),
        // A nested list is a list of its own.
        list(
            false,
            vec![vec![list(true, vec![vec![code(Some("rust"))]])]],
        ),
        code(Some("rust")),
        code(None),
        code(Some("python")),
        Block::Section {
            kind: rezzer_model::SectionKind::Other,
            title: None,
            anchor: Some(Anchor("h:outside".into())),
            blocks: vec![table(None), list(false, Vec::new()), code(Some("sh"))],
        },
    ];
    // Without moved chrome the section is main content too.
    let mc = main_content(&doc);
    assert_eq!(mc.tables, 2);
    assert_eq!(mc.lists, [2, 1]);
    // By count, then by name; blocks without a language last.
    assert_eq!(
        mc.code,
        [("rust", 2), ("python", 1), ("sh", 1), ("", 1)].to_vec()
    );
    doc.facets.page = Some(Page {
        landmarks: vec![Landmark {
            kind: "outside".into(),
            moved: true,
            section: Some(Anchor("h:outside".into())),
            ..Landmark::default()
        }],
        ..Page::default()
    });
    let mc = main_content(&doc);
    assert_eq!(mc.tables, 1);
    assert_eq!(mc.lists, [1, 1]);
    assert_eq!(mc.code, [("rust", 2), ("python", 1), ("", 1)].to_vec());
}

/// A web address is an absolute http(s) address with a host; anything else is not one.
#[test]
fn web_address_is_only_an_absolute_http_address() {
    use rezzer_model::is_web_address;
    for yes in [
        "https://ex.org/a",
        "http://ex.org",
        "HTTPS://EX.ORG/a?x=1",
        "https://ex.org:8080/#f",
    ] {
        assert!(is_web_address(yes), "{yes}");
    }
    for no in [
        "",
        "/a",
        "a?x=1",
        "//cdn.example/p",
        "https:evil.example/x",
        "https:///x",
        "file:///Users/alice/fr.html",
        "javascript:alert(1)",
        "data:text/html,hi",
        "ftp://ex.org/a",
        "httpx://ex.org/a",
        " https://ex.org/a",
    ] {
        assert!(!is_web_address(no), "{no}");
    }
}

/// The fields of the main content as a list, the same ones [`main_content_fields`] counts.
#[test]
fn main_content_field_list_matches_the_count() {
    use rezzer_model::{
        Anchor, Inline, Landmark, Page, main_content_field_list, main_content_fields,
    };
    let mark = |a: &str| Block::Paragraph {
        inlines: vec![Inline::AnchorMark {
            anchor: Anchor(a.into()),
        }],
        role: None,
        anchor: None,
    };
    let field = |a: &str| FormField {
        anchor: Anchor(a.into()),
        name: a.into(),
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
    };
    let mut doc = Document::new(src());
    doc.body = vec![
        mark("field:form1/q"),
        Block::Section {
            kind: rezzer_model::SectionKind::Other,
            title: None,
            anchor: Some(Anchor("h:outside".into())),
            blocks: vec![mark("field:form2/s")],
        },
    ];
    doc.facets.fields = vec![field("field:form1/q"), field("field:form2/s")];
    assert_eq!(main_content_field_list(&doc).len(), 2);
    doc.facets.page = Some(Page {
        landmarks: vec![Landmark {
            kind: "outside".into(),
            moved: true,
            section: Some(Anchor("h:outside".into())),
            ..Landmark::default()
        }],
        ..Page::default()
    });
    let list = main_content_field_list(&doc);
    assert_eq!(list.len(), main_content_fields(&doc));
    assert_eq!(list[0].anchor.0, "field:form1/q");
    assert_eq!(list.len(), 1);
}

#[test]
fn a_quote_kind_is_optional_in_json() {
    let plain: Block = serde_json::from_str(r#"{"type":"quote","blocks":[]}"#).unwrap();
    assert!(matches!(plain, Block::Quote { kind: None, .. }));
    let q = Block::Quote {
        blocks: Vec::new(),
        cite: Some("mail/abc".into()),
        kind: Some(rezzer_model::QuoteKind::Cite),
        anchor: None,
    };
    let json = serde_json::to_string(&q).unwrap();
    assert!(json.contains(r#""kind":"cite""#), "{json}");
    assert_eq!(serde_json::from_str::<Block>(&json).unwrap(), q);
    // Without a kind nothing is written: earlier JSON stays the same.
    let none = Block::Quote {
        blocks: Vec::new(),
        cite: None,
        kind: None,
        anchor: None,
    };
    assert!(!serde_json::to_string(&none).unwrap().contains("kind"));
}

/// A part section (a forwarded mail or an attachment read inline) is no main content of the
/// page: its headings, paragraphs, lists, tables and code are not counted. A section of any
/// other kind still is.
#[test]
fn main_content_skips_part_sections() {
    use rezzer_model::main_content;
    let para = |t: &str| Block::Paragraph {
        inlines: vec![text(t)],
        role: None,
        anchor: None,
    };
    let section = |kind| Block::Section {
        kind,
        title: Some("Forwarded mail".into()),
        anchor: None,
        blocks: vec![
            Block::Heading {
                level: 2,
                inlines: vec![text("H")],
                anchor: None,
            },
            para("Inside."),
            Block::Code {
                lang: Some("rust".into()),
                text: "fn f() {}".into(),
                anchor: None,
            },
        ],
    };
    let mut doc = Document::new(src());
    doc.body = vec![para("Hello"), section(rezzer_model::SectionKind::Part)];
    let mc = main_content(&doc);
    assert_eq!(mc.paragraphs, 1);
    assert_eq!(mc.heading_count(), 0);
    assert!(mc.code.is_empty(), "{:?}", mc.code);
    // The same blocks in a section of another kind are main content.
    doc.body = vec![para("Hello"), section(rezzer_model::SectionKind::Other)];
    let mc = main_content(&doc);
    assert_eq!(mc.paragraphs, 2);
    assert_eq!(mc.heading_count(), 1);
    assert_eq!(mc.code, vec![("rust", 1)]);
}
