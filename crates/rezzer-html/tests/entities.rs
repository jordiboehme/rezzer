// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JSON-LD entities into the page facet and the `entities` graph (spec 6.3, 19.3): broken
//! blocks kept raw with one loss, references as edges, caps and contexts as Info losses that
//! hold no value of a block.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{Edge, Entity, EntityProperty, LossReason, Severity};

fn input<'a>(bytes: &'a [u8], caps: &'a Caps) -> BodyInput<'a> {
    BodyInput {
        bytes,
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    }
}

fn read_caps(html: &str, caps: &Caps) -> Body {
    read_body(
        &input(html.as_bytes(), caps),
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_caps(html, &Caps::default())
}

/// A page with these JSON-LD blocks in its head.
fn page(blocks: &[&str]) -> String {
    let scripts: String = blocks
        .iter()
        .map(|b| format!("<script type=\"application/ld+json\">{b}</script>"))
        .collect();
    format!("<!DOCTYPE html><html><head>{scripts}</head><body><p>Text.</p></body></html>")
}

/// The losses at the structured data place.
fn ld_losses(body: &Body) -> Vec<&rezzer_model::Loss> {
    body.losses
        .iter()
        .filter(|l| l.location == "structured data")
        .collect()
}

fn prop(key: &str, value: &str, entity: Option<u32>) -> EntityProperty {
    EntityProperty {
        key: key.into(),
        value: value.into(),
        entity,
        cut: false,
    }
}

#[test]
fn entities_map_into_the_page_facet_and_the_graph() {
    let body = read(&page(&[
        r#"{"@context": "https://schema.org", "@type": "Article",
        "headline": "Title", "datePublished": "2026-10-01",
        "author": {"@type": "Person", "name": "Jo"}}"#,
    ]));
    assert_eq!(
        body.page.entities,
        [
            Entity {
                types: vec!["Article".into()],
                type_addresses: Vec::new(),
                id: None,
                name: Some("Title".into()),
                name_cut: false,
                source: "json-ld".into(),
                properties: vec![
                    prop("datePublished", "2026-10-01", None),
                    prop("author", "", Some(1)),
                ],
                more_properties: 0,
                foreign_context: false,
            },
            Entity {
                types: vec!["Person".into()],
                type_addresses: Vec::new(),
                id: None,
                name: Some("Jo".into()),
                name_cut: false,
                source: "json-ld".into(),
                properties: Vec::new(),
                more_properties: 0,
                foreign_context: false,
            },
        ]
    );
    assert_eq!(body.graphs.len(), 1);
    let g = &body.graphs[0];
    assert_eq!((g.id.as_str(), g.kind.as_str()), ("entities", "entity"));
    let nodes: Vec<_> = g
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.label.as_str()))
        .collect();
    assert_eq!(nodes, [("e1", "Article: Title"), ("e2", "Person: Jo")]);
    assert_eq!(
        g.edges,
        [Edge {
            from: "e1".into(),
            to: "e2".into(),
            kind: "author".into(),
            anchor: None,
        }]
    );
    assert!(ld_losses(&body).is_empty(), "{:?}", body.losses);
    assert!(!body.cut);
}

#[test]
fn id_cycle_is_two_edges() {
    let body = read(&page(&[
        r##"{"@type": "Person", "@id": "#a", "name": "A", "knows": {"@id": "#b"}}"##,
        r##"{"@type": "Person", "@id": "#b", "name": "B", "knows": {"@id": "#a"}}"##,
    ]));
    let g = &body.graphs[0];
    assert_eq!(g.nodes.len(), 2);
    let edges: Vec<_> = g
        .edges
        .iter()
        .map(|e| (e.from.as_str(), e.to.as_str(), e.kind.as_str()))
        .collect();
    assert_eq!(edges, [("e1", "e2", "knows"), ("e2", "e1", "knows")]);
}

#[test]
fn every_entity_is_a_node_of_the_graph() {
    // Spec 6.3: "The entities and edges form Graph { id: entities, kind: entity }": an entity
    // without a relation is a node too.
    let body = read(&page(&[
        r#"{"@type": "Thing", "name": "Alone"}"#,
        r#"{"@type": "Article", "author": {"@type": "Person", "name": "Jo"}}"#,
    ]));
    assert_eq!(body.page.entities.len(), 3);
    let g = &body.graphs[0];
    let nodes: Vec<_> = g.nodes.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(nodes, ["Thing: Alone", "Article", "Person: Jo"]);
    assert_eq!(g.edges.len(), 1);
    let body = read(&page(&[r#"{"@type": "Thing", "name": "Alone"}"#]));
    assert_eq!(body.graphs.len(), 1);
    assert_eq!(body.graphs[0].nodes.len(), 1);
    assert!(body.graphs[0].edges.is_empty());
    // No entity, no graph.
    let body = read(&page(&[]));
    assert!(body.page.entities.is_empty() && body.page.json_ld_raw.is_empty());
    assert!(body.graphs.is_empty());
    assert!(ld_losses(&body).is_empty());
}

#[test]
fn unparsed_block_is_kept_raw_with_one_loss() {
    let body = read(&page(&[
        r#"{"@type": "Thing", "name": "BROKEN1""#,
        r#"{"@type": "Thing", "name": "Good"}"#,
        "[BROKEN2",
    ]));
    assert_eq!(
        body.page.json_ld_raw,
        [r#"{"@type": "Thing", "name": "BROKEN1""#, "[BROKEN2"]
    );
    assert_eq!(body.page.entities.len(), 1);
    let losses = ld_losses(&body);
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Damaged);
    assert_eq!(losses[0].severity, Severity::Info);
    assert!(
        losses[0].what.contains("2 JSON-LD blocks"),
        "{}",
        losses[0].what
    );
    // A loss never copies a value of a block.
    assert!(!losses[0].what.contains("BROKEN"));
    assert!(!body.cut);
}

#[test]
fn a_cut_raw_block_says_so() {
    let caps = Caps {
        max_json_ld_raw_bytes: 4,
        ..Caps::default()
    };
    let body = read_caps(&page(&["[BROKEN"]), &caps);
    assert_eq!(body.page.json_ld_raw, ["[BRO"]);
    let losses = ld_losses(&body);
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert!(
        losses[0].what.contains("cut at 4 bytes"),
        "{}",
        losses[0].what
    );
}

#[test]
fn a_raw_block_stays_data_in_the_markdown() {
    let body = read(&page(&[
        r#"{"x": "<img src=x onerror=alert(1)><b>LIVE</b>", "#,
    ]));
    assert_eq!(body.page.json_ld_raw.len(), 1);
    let md = markdown(body);
    // The block is shown as written, but only inside a fence: as data, never as markup.
    assert!(
        md.contains("```text\n{\"x\": \"<img src=x onerror=alert(1)><b>LIVE</b>\", \n```"),
        "{md}"
    );
    let mut fence = false;
    for line in md.lines() {
        if line.starts_with("```") {
            fence = !fence;
        } else if !fence {
            assert!(
                !line.contains("<img") && !line.contains("<b>LIVE"),
                "{line}"
            );
        }
    }
}

#[test]
fn caps_and_contexts_are_info_losses_without_values() {
    let caps = Caps {
        max_json_ld_blocks: 1,
        max_json_depth: 2,
        max_properties: 1,
        ..Caps::default()
    };
    let body = read_caps(
        &page(&[
            r#"{"@context": "https://example.org/CTXSECRET", "@type": "Thing",
                "name": "N", "a": "VALUE1", "b": "VALUE2"}"#,
            r#"{"@type": "Thing"}"#,
        ]),
        &caps,
    );
    let losses = ld_losses(&body);
    let text: Vec<&str> = losses.iter().map(|l| l.what.as_str()).collect();
    assert!(
        losses
            .iter()
            .all(|l| l.severity == Severity::Info && !l.what.contains("SECRET")),
        "{text:?}"
    );
    assert!(!text.iter().any(|t| t.contains("VALUE")), "{text:?}");
    assert!(
        text.iter()
            .any(|t| t.contains("2 JSON-LD blocks, more than the cap of 1")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|t| t.contains("more than 1 properties")),
        "{text:?}"
    );
    assert!(
        text.iter()
            .any(|t| t.contains("1 JSON-LD context other than schema.org")),
        "{text:?}"
    );
    assert!(!body.cut);

    let deep = read_caps(&page(&[r#"[[[{"@type": "Thing"}]]]"#]), &caps);
    let text: Vec<String> = ld_losses(&deep).iter().map(|l| l.what.clone()).collect();
    assert!(
        text.iter()
            .any(|t| t.contains("nested deeper than the cap of 2")),
        "{text:?}"
    );
    assert!(deep.page.json_ld_raw.is_empty());
    assert!(!deep.cut);
}

fn markdown(body: Body) -> String {
    use rezzer_model::{Completeness, Confidence, Detection, Document, FormatId, SourceInfo};
    let mut d = Document::new(SourceInfo {
        path: None,
        name: "page.html".into(),
        sha256: "00".into(),
        size: 1,
        format: FormatId::Html,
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
    });
    d.body = body.blocks;
    d.losses = body.losses;
    d.facets.graphs = body.graphs;
    d.facets.page = Some(body.page);
    let opts = rezzer_render::RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..rezzer_render::RenderOptions::default()
    };
    rezzer_render::render(&d, Completeness::Complete, &opts)
}

/// A page with these JSON-LD blocks in its head and `body` in its body.
fn page_with(blocks: &[&str], body: &str) -> String {
    page(blocks).replace("<p>Text.</p>", body)
}

#[test]
fn microdata_items_join_the_entities_after_json_ld() {
    let body = read(&page_with(
        &[r#"{"@type": "Thing", "name": "From JSON-LD"}"#],
        r#"<article itemscope itemtype="https://schema.org/BlogPosting">
             <h1 itemprop="headline">Post</h1>
             <span itemprop="author" itemscope itemtype="https://schema.org/Person">
               <span itemprop="name">Jo</span></span></article>"#,
    ));
    let e = &body.page.entities;
    assert_eq!(e.len(), 3);
    assert_eq!(e[0].source, "json-ld");
    assert_eq!(e[1].source, "microdata");
    assert_eq!(e[1].types, ["BlogPosting"]);
    assert_eq!(e[1].name.as_deref(), Some("Post"));
    // The reference counts in the joined list: the person is the third entity.
    assert_eq!(e[1].properties, [prop("author", "", Some(2))]);
    let g = &body.graphs[0];
    let nodes: Vec<_> = g.nodes.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(
        nodes,
        ["Thing: From JSON-LD", "BlogPosting: Post", "Person: Jo"]
    );
    assert_eq!(
        g.edges,
        [Edge {
            from: "e2".into(),
            to: "e3".into(),
            kind: "author".into(),
            anchor: None,
        }]
    );
    assert!(ld_losses(&body).is_empty(), "{:?}", body.losses);
    // The item's text stays in the body.
    assert!(markdown(body).contains("# Post"));
}

#[test]
fn microdata_without_json_ld_is_read() {
    let body = read(&page_with(
        &[],
        r#"<div itemscope itemtype="https://schema.org/Thing"><b itemprop="name">Only</b></div>"#,
    ));
    assert_eq!(body.page.entities.len(), 1);
    assert_eq!(body.page.entities[0].name.as_deref(), Some("Only"));
    assert_eq!(body.graphs.len(), 1);
}

#[test]
fn a_cut_itemref_loop_is_one_info_loss_without_values() {
    let body = read(&page_with(
        &[],
        r#"<div id="w"><div itemscope itemref="w x"><b itemprop="a">SECRETA</b></div></div>
           <div id="x" itemscope itemprop="b" itemref="x"><i itemprop="c">SECRETC</i></div>"#,
    ));
    let losses = ld_losses(&body);
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].severity, Severity::Info);
    assert_eq!(losses[0].why, LossReason::Damaged);
    assert!(losses[0].what.contains("itemref"), "{}", losses[0].what);
    assert!(!losses[0].what.contains("SECRET"));
    assert!(!body.cut);
}

#[test]
fn microdata_caps_are_info_losses_without_values() {
    let caps = Caps {
        max_items: 1,
        max_itemref_steps: 1,
        max_item_text_nodes: 1,
        ..Caps::default()
    };
    let body = read_caps(
        &page_with(
            &[],
            r#"<div itemscope itemref="l"><b itemprop="n">VALUE1</b></div>
               <ul id="l"><li itemprop="a">VALUE2</li></ul>
               <div itemscope><b itemprop="n">VALUE3</b></div>"#,
        ),
        &caps,
    );
    let text: Vec<String> = ld_losses(&body).iter().map(|l| l.what.clone()).collect();
    assert!(!text.iter().any(|t| t.contains("VALUE")), "{text:?}");
    assert!(
        text.iter()
            .any(|t| t.contains("more than 1 microdata items, the cap")),
        "{text:?}"
    );
    assert!(
        text.iter()
            .any(|t| t.contains("more than 1 elements through itemref")),
        "{text:?}"
    );
    assert!(
        text.iter()
            .any(|t| t.contains("text values together lie past 1 nodes")),
        "{text:?}"
    );
    assert!(
        ld_losses(&body)
            .iter()
            .all(|l| l.severity == Severity::Info && l.why == LossReason::Limit)
    );
}

/// A page of 40 JSON-LD blocks of 200 entities each and one microdata item, read with a
/// counted clock that allows `max_steps` readings: the body and the readings.
fn json_ld_then_microdata(max_steps: u64) -> (Body, u64) {
    let block = format!("[{}]", vec![r#"{"@type": "T"}"#; 200].join(","));
    let html = page_with(
        &vec![block.as_str(); 40],
        r#"<div itemscope itemtype="https://schema.org/Thing"><b itemprop="name">M</b></div>"#,
    );
    let caps = Caps::default();
    let clock = Clock::steps(std::time::Duration::from_millis(1));
    let limits = Limits {
        max_time: std::time::Duration::from_millis(max_steps),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, CancelToken::default(), clock.clone());
    let body = read_body(
        &input(html.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, clock.reads())
}

#[test]
fn a_json_ld_stop_skips_microdata_with_one_loss() {
    let (whole, reads) = json_ld_then_microdata(u64::MAX);
    assert_eq!(whole.page.entities.len(), 8_001);
    // Find a reading count that stops inside the JSON-LD blocks.
    let stopped = (1..reads)
        .rev()
        .map(json_ld_then_microdata)
        .map(|(b, _)| b)
        .find(|b| {
            b.losses
                .iter()
                .any(|l| l.what.contains("while reading the JSON-LD blocks"))
        })
        .expect("a stop inside the JSON-LD blocks");
    let stops: Vec<&str> = ld_losses(&stopped)
        .iter()
        .filter(|l| l.what.contains("while reading"))
        .map(|l| l.what.as_str())
        .collect();
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert!(
        stops[0].contains("microdata items were not read"),
        "{stops:?}"
    );
    assert!(
        stopped.page.entities.iter().all(|e| e.source == "json-ld"),
        "microdata read after the stop"
    );
}

#[test]
fn a_cut_value_and_a_cut_name_carry_their_flag_from_both_sources() {
    let caps = Caps {
        max_value_chars: 4,
        ..Caps::default()
    };
    let long = "y".repeat(htmlparts::MICRODATA_VALUE_CHARS + 1);
    let body = read_caps(
        &page_with(
            &[r#"{"@type": "T", "name": "abcdef", "a": "abcdef", "b": "ab"}"#],
            &format!(
                r#"<div itemscope><b itemprop=name>{long}</b><b itemprop=c>{long}</b>
                <b itemprop=d>ok</b></div>"#
            ),
        ),
        &caps,
    );
    let e = &body.page.entities;
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].source, "json-ld");
    assert!(e[0].name_cut);
    let start = "y".repeat(htmlparts::MICRODATA_VALUE_CHARS);
    let cut = |key: &str, value: &str| EntityProperty {
        cut: true,
        ..prop(key, value, None)
    };
    assert_eq!(e[0].properties, [cut("a", "abcd"), prop("b", "ab", None)]);
    assert_eq!(e[1].source, "microdata");
    assert!(e[1].name_cut);
    assert_eq!(e[1].properties, [cut("c", &start), prop("d", "ok", None)]);
}

#[test]
fn itemprop_outside_every_item_is_one_info_loss_with_a_count() {
    let body = read(&page_with(
        &[],
        r#"<p itemprop="price">SECRET1</p><span itemprop="sku">SECRET2</span>
           <div itemscope><b itemprop="n">in</b></div>"#,
    ));
    let losses = ld_losses(&body);
    assert_eq!(losses.len(), 1, "{losses:?}");
    let l = losses[0];
    assert_eq!((l.severity, l.why), (Severity::Info, LossReason::Damaged));
    assert!(
        l.what
            .starts_with("2 elements with itemprop stand outside every microdata item"),
        "{}",
        l.what
    );
    assert!(!l.what.contains("SECRET"), "{}", l.what);
    // Their text stays in the body.
    let md = markdown(body);
    assert!(md.contains("SECRET1") && md.contains("SECRET2"), "{md}");
    // One element is said in the singular; a page whose itemprop elements all belong to items
    // has no such loss.
    let one = read(&page_with(&[], r#"<p itemprop="x">1</p>"#));
    assert!(
        ld_losses(&one)[0]
            .what
            .starts_with("1 element with itemprop stands outside every microdata item"),
        "{:?}",
        one.losses
    );
    let none = read(&page_with(
        &[],
        r#"<div itemscope><b itemprop="n">in</b></div>"#,
    ));
    assert!(ld_losses(&none).is_empty(), "{:?}", none.losses);
}

/// A node label of the entities graph holds at most 80 characters; a longer one is cut there
/// and ends in "...", and a name cut by the reader ends in "..." too.
#[test]
fn graph_labels_are_capped_and_marked() {
    let label = |name: &str| {
        let html = page(&[&format!(
            "{{\"@type\":\"Thing\",\"name\":\"{name}\",\"about\":{{\"@type\":\"Place\"}}}}"
        )]);
        let b = read(&html);
        b.graphs
            .iter()
            .find(|g| g.id == "entities")
            .map(|g| g.nodes[0].label.clone())
            .unwrap()
    };
    // "Thing: " and 73 characters: 80, kept whole.
    let whole = "n".repeat(73);
    assert_eq!(label(&whole), format!("Thing: {whole}"));
    // One more: cut at 80, marked.
    let long = "n".repeat(74);
    assert_eq!(label(&long), format!("Thing: {}...", "n".repeat(73)));
    // A name the reader cut is marked.
    let caps = Caps {
        max_value_chars: 8,
        ..Caps::default()
    };
    let b = read_caps(
        &page(&["{\"@type\":\"Thing\",\"name\":\"abcdefghij\",\"about\":{\"@type\":\"Place\"}}"]),
        &caps,
    );
    let g = b.graphs.iter().find(|g| g.id == "entities").unwrap();
    assert_eq!(g.nodes[0].label, "Thing: abcdefgh...");
}
