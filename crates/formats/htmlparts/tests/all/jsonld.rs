// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JSON-LD blocks as entities with their relations (spec 6.3): the compact form read by its
//! keywords, contexts named and never resolved, broken blocks kept raw and cut, every cap both
//! ways, addresses stored as addresses are, and the clock.

use htmlparts::{Caps, HEntity, HValue, JsonLd, json_ld, schema_term, work_steps};

fn read(blocks: &[&str]) -> JsonLd {
    read_caps(blocks, &Caps::default())
}

fn read_caps(blocks: &[&str], caps: &Caps) -> JsonLd {
    let blocks: Vec<String> = blocks.iter().map(|b| (*b).to_owned()).collect();
    json_ld(&blocks, caps, &mut || true)
}

fn text(v: &str) -> HValue {
    HValue::Text {
        text: v.to_owned(),
        cut: false,
    }
}

fn cut_text(v: &str) -> HValue {
    HValue::Text {
        text: v.to_owned(),
        cut: true,
    }
}

fn prop<'a>(e: &'a HEntity, key: &str) -> Vec<&'a HValue> {
    e.properties
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v)
        .collect()
}

fn keys(e: &HEntity) -> Vec<&str> {
    e.properties.iter().map(|(k, _)| k.as_str()).collect()
}

fn has_cap(ld: &JsonLd, cap: &str) -> bool {
    ld.cut.iter().any(|h| h.cap == cap)
}

const ARTICLE: &str = r##"{
  "@context": "https://schema.org",
  "@type": "NewsArticle",
  "@id": "https://example.org/news/1#article",
  "headline": "The Highway Code",
  "datePublished": "2015-10-01",
  "inLanguage": "en",
  "wordCount": 1200,
  "isAccessibleForFree": true,
  "author": {"@type": "Person", "name": "Jo Doe", "url": "https://example.org/jo"},
  "publisher": {
    "@type": "Organization",
    "name": "Department for Transport",
    "logo": {"@type": "ImageObject", "url": "https://example.org/logo.png"}
  },
  "about": {"@id": "#topic"}
}"##;

const GRAPH: &str = r##"{
  "@context": "https://schema.org",
  "@graph": [
    {"@type": ["https://schema.org/BreadcrumbList", "http://schema.org/ItemList"],
     "itemListElement": [
       {"@type": "ListItem", "position": 1, "name": "Home"},
       {"@type": "ListItem", "position": 2, "name": "Guidance"}
     ]},
    {"@type": "Thing", "@id": "#topic", "alternateName": "Rules of the road"}
  ]
}"##;

#[test]
fn compact_json_ld_types_names_and_relations() {
    let ld = read(&[ARTICLE, GRAPH]);
    assert!(
        ld.raw.is_empty() && ld.cut.is_empty() && !ld.stopped,
        "{ld:#?}"
    );
    let names: Vec<_> = ld.entities.iter().map(|e| e.name.as_deref()).collect();
    // Pre-order: each holder before what it holds, blocks in page order.
    assert_eq!(
        names,
        [
            Some("The Highway Code"),
            Some("Jo Doe"),
            Some("Department for Transport"),
            None,
            None,
            Some("Home"),
            Some("Guidance"),
            Some("Rules of the road"),
        ]
    );
    let article = &ld.entities[0];
    assert_eq!(article.types, ["NewsArticle"]);
    assert_eq!(
        article.id.as_deref(),
        Some("https://example.org/news/1#article")
    );
    assert_eq!(article.source, "json-ld");
    // Keys as written, in the order the block writes them; the name key is the name, not a
    // property.
    assert_eq!(
        keys(article),
        [
            "datePublished",
            "inLanguage",
            "wordCount",
            "isAccessibleForFree",
            "author",
            "publisher",
            "about"
        ]
    );
    assert_eq!(prop(article, "datePublished"), [&text("2015-10-01")]);
    assert_eq!(prop(article, "wordCount"), [&text("1200")]);
    assert_eq!(prop(article, "isAccessibleForFree"), [&text("true")]);
    assert_eq!(prop(article, "author"), [&HValue::Ref(1)]);
    assert_eq!(prop(article, "publisher"), [&HValue::Ref(2)]);
    // An object with only `@id` names an entity of the page, here one of a later block.
    assert_eq!(prop(article, "about"), [&HValue::Ref(7)]);
    assert_eq!(
        prop(&ld.entities[1], "url"),
        [&text("https://example.org/jo")]
    );
    assert_eq!(prop(&ld.entities[2], "logo"), [&HValue::Ref(3)]);
    assert_eq!(ld.entities[3].types, ["ImageObject"]);
    // Both schema.org prefixes read as the bare term.
    assert_eq!(ld.entities[4].types, ["BreadcrumbList", "ItemList"]);
    assert_eq!(
        prop(&ld.entities[4], "itemListElement"),
        [&HValue::Ref(5), &HValue::Ref(6)]
    );
    assert_eq!(prop(&ld.entities[5], "position"), [&text("1")]);
    assert_eq!(ld.entities[7].id.as_deref(), Some("#topic"));
    assert_eq!(ld.contexts, 0);
}

#[test]
fn values_keywords_and_untyped_objects() {
    let ld = read(&[r##"{"@type": "Product", "zeta": "z", "alpha": "a",
        "description": {"@value": "Ein Ding", "@language": "de"},
        "color": {"@list": ["red", "blue"]},
        "gone": null,
        "offers": {"price": 10.5, "priceCurrency": "EUR",
                   "seller": {"@type": "Organization", "name": "Shop"}},
        "missing": {"@id": "#nowhere"}}"##]);
    let e = &ld.entities[0];
    assert_eq!(
        keys(e),
        [
            "zeta",
            "alpha",
            "description",
            "description.@language",
            "color",
            "color",
            "offers.price",
            "offers.priceCurrency",
            "offers.seller",
            "missing"
        ]
    );
    assert_eq!(prop(e, "description"), [&text("Ein Ding")]);
    // The language of a value is kept next to it (spec 6.3 reads `@language`).
    assert_eq!(prop(e, "description.@language"), [&text("de")]);
    assert_eq!(prop(e, "offers.price"), [&text("10.5")]);
    assert_eq!(prop(e, "offers.seller"), [&HValue::Ref(1)]);
    // An `@id` that names no entity of the page stays its text.
    assert_eq!(prop(e, "missing"), [&text("#nowhere")]);
    assert_eq!(ld.entities[1].name.as_deref(), Some("Shop"));
}

#[test]
fn the_name_is_name_then_headline_then_alternate_name() {
    let ld = read(&[
        r##"{"@type": "A", "alternateName": "alt", "headline": "head", "name": "nm"}"##,
        r##"{"@type": "B", "alternateName": "alt", "headline": "head"}"##,
        r##"{"@type": "C", "https://schema.org/name": ["first", "second"]}"##,
    ]);
    let a = &ld.entities[0];
    assert_eq!(a.name.as_deref(), Some("nm"));
    // The keys not used for the name stay properties, in place.
    assert_eq!(keys(a), ["alternateName", "headline"]);
    // A name key put back keeps its key as written.
    let d = read(&[r##"{"@type": "D", "https://schema.org/headline": "h", "name": "n"}"##]);
    assert_eq!(keys(&d.entities[0]), ["https://schema.org/headline"]);
    assert_eq!(ld.entities[1].name.as_deref(), Some("head"));
    assert_eq!(keys(&ld.entities[1]), ["alternateName"]);
    let c = &ld.entities[2];
    assert_eq!(c.name.as_deref(), Some("first"));
    assert_eq!(prop(c, "https://schema.org/name"), [&text("second")]);
}

#[test]
fn schema_terms_read_with_or_without_the_prefix() {
    assert_eq!(
        schema_term("https://schema.org/datePublished"),
        "datePublished"
    );
    assert_eq!(schema_term("http://schema.org/author"), "author");
    assert_eq!(schema_term("HTTPS://SCHEMA.ORG/name"), "name");
    assert_eq!(schema_term("datePublished"), "datePublished");
    assert_eq!(
        schema_term("https://example.org/name"),
        "https://example.org/name"
    );
}

#[test]
fn context_is_named_never_resolved() {
    let ld = read(&[
        r##"{"@context": "https://schema.org/", "@type": "Thing", "name": "plain"}"##,
        r##"{"@context": ["http://schema.org", "https://jo:secret@example.org/ctx"],
            "@type": "Thing", "name": "own", "k": "v",
            "part": {"@type": "Thing", "name": "inner"}}"##,
        r##"{"@context": {"ex": "https://example.org/terms#"}, "@type": "ex:Thing", "ex:k": "v"}"##,
    ]);
    assert_eq!(ld.entities.len(), 4, "{ld:#?}");
    // schema.org is the vocabulary Rezzer knows: not named.
    assert!(prop(&ld.entities[0], "@context").is_empty());
    // Any other context is named on the block's top entity, stored as an address is (no
    // login), and never fetched: its keys stay as written.
    let own = &ld.entities[1];
    assert_eq!(keys(own)[0], "@context");
    assert_eq!(prop(own, "@context"), [&text("https://example.org/ctx")]);
    assert_eq!(prop(own, "k"), [&text("v")]);
    assert!(prop(&ld.entities[2], "@context").is_empty());
    assert_eq!(ld.contexts, 1);
    // An inline context is counted, not read: the keys stay as written.
    assert_eq!(ld.inline_contexts, 1);
    assert_eq!(ld.entities[3].types, ["ex:Thing"]);
    assert_eq!(prop(&ld.entities[3], "ex:k"), [&text("v")]);
    assert!(!format!("{ld:?}").contains("secret"));
}

#[test]
fn addresses_are_stored_as_addresses_are() {
    let long = format!("https://example.org/{}", "p".repeat(9000));
    let block = format!(
        r##"{{"@type": "Person", "@id": "https://jo:pw@example.org/me",
            "name": "Jo", "url": "https://jo:pw@example.org/home",
            "image": "data:image/png;base64,QUJD",
            "sameAs": ["javascript:alert('PAYLOAD')", "{long}"],
            "author": "https://example.org/someone",
            "note": "javascript is fun"}}"##
    );
    let ld = read(&[&block]);
    let e = &ld.entities[0];
    assert_eq!(e.id.as_deref(), Some("https://example.org/me"));
    assert_eq!(prop(e, "url"), [&text("https://example.org/home")]);
    assert_eq!(prop(e, "image"), [&text("data:image/png;3 bytes")]);
    // A script address keeps its scheme only; an address over the byte cap is left out, never
    // cut.
    assert_eq!(prop(e, "sameAs"), [&text("javascript:")]);
    assert!(has_cap(&ld, "link_bytes"), "{:?}", ld.cut);
    assert_eq!(prop(e, "author"), [&text("https://example.org/someone")]);
    assert_eq!(prop(e, "note"), [&text("javascript is fun")]);
    let all = format!("{ld:?}");
    for secret in ["pw@", "PAYLOAD", "QUJD", "pppppppp"] {
        assert!(!all.contains(secret), "{secret}");
    }
}

#[test]
fn value_chars_cut_both_ways() {
    let caps = |n| Caps {
        max_value_chars: n,
        ..Caps::default()
    };
    // Keys are cut at the same cap: these are short enough.
    let block = r##"{"@type": "Thing", "name": "abcdé", "desc": "abcdé"}"##;
    let fits = read_caps(&[block], &caps(5));
    assert_eq!(fits.entities[0].name.as_deref(), Some("abcdé"));
    assert!(!fits.entities[0].name_cut);
    assert_eq!(prop(&fits.entities[0], "desc"), [&text("abcdé")]);
    assert!(!has_cap(&fits, "value_chars"));
    let cut = read_caps(&[block], &caps(4));
    assert_eq!(cut.entities[0].name.as_deref(), Some("abcd"));
    assert!(cut.entities[0].name_cut);
    // The value says it is only the start of what the page wrote.
    assert_eq!(prop(&cut.entities[0], "desc"), [&cut_text("abcd")]);
    assert!(has_cap(&cut, "value_chars"), "{:?}", cut.cut);
}

#[test]
fn a_cut_name_key_put_back_keeps_its_cut_flag() {
    // The cap leaves the key `headline` whole.
    let caps = Caps {
        max_value_chars: 8,
        ..Caps::default()
    };
    // `name` is chosen; `headline` goes back among the properties, cut.
    let ld = read_caps(
        &[r##"{"@type": "T", "headline": "abcdefghij", "name": "xy"}"##],
        &caps,
    );
    let e = &ld.entities[0];
    assert_eq!(e.name.as_deref(), Some("xy"));
    assert!(!e.name_cut);
    assert_eq!(prop(e, "headline"), [&cut_text("abcdefgh")]);
}

#[test]
fn raw_cut_both_ways() {
    // Ten bytes, the last character two bytes long; not JSON.
    let broken = "{\"a\": éé";
    assert_eq!(broken.len(), 10);
    let caps = |n| Caps {
        max_json_ld_raw_bytes: n,
        ..Caps::default()
    };
    let whole = read_caps(&[broken], &caps(10));
    assert_eq!(whole.raw, [broken]);
    assert_eq!(whole.raw_cut, 0);
    assert!(whole.entities.is_empty());
    // One byte less: the cut falls inside the last character and keeps the one before.
    let cut = read_caps(&[broken], &caps(9));
    assert_eq!(cut.raw, ["{\"a\": é"]);
    assert_eq!(cut.raw_cut, 1);
}

#[test]
fn unparsed_blocks_are_kept_raw_in_order() {
    let ld = read(&["{broken", ARTICLE, "[1,", "42", "[]"]);
    assert_eq!(ld.raw, ["{broken", "[1,"]);
    // Valid JSON without an entity gives nothing.
    assert_eq!(ld.entities.len(), 4);
}

#[test]
fn json_depth_and_size_caps_both_ways() {
    let depth = |n| Caps {
        max_json_depth: n,
        ..Caps::default()
    };
    // Three levels: the object, the array, the inner object. Brackets in strings do not count,
    // escaped quotes do not end a string.
    let block = r##"{"@type": "Thing", "name": "[[[{{{\"[[", "list": [{"a": "b"}]}"##;
    let fits = read_caps(&[block], &depth(3));
    assert_eq!(fits.entities.len(), 1, "{fits:#?}");
    assert_eq!(fits.entities[0].name.as_deref(), Some("[[[{{{\"[["));
    assert!(fits.cut.is_empty());
    let deep = read_caps(&[block], &depth(2));
    assert!(deep.entities.is_empty());
    // A block over a cap is not read and not kept.
    assert!(deep.raw.is_empty());
    assert!(has_cap(&deep, "json_depth"), "{:?}", deep.cut);

    let size = |n| Caps {
        max_json_ld_bytes: n,
        ..Caps::default()
    };
    let fits = read_caps(&[block], &size(block.len()));
    assert_eq!(fits.entities.len(), 1);
    let big = read_caps(&[block], &size(block.len() - 1));
    assert!(big.entities.is_empty() && big.raw.is_empty());
    let hit = big.cut.iter().find(|h| h.cap == "json_ld_bytes").unwrap();
    assert_eq!(hit.value, block.len() as u64);
}

#[test]
fn a_deep_block_costs_no_more_than_one_just_past_the_cap() {
    let nested = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
    let steps = |block: &str| -> Option<u64> {
        let before = work_steps()?;
        let ld = read(&[block]);
        assert!(has_cap(&ld, "json_depth"));
        Some(work_steps()? - before)
    };
    let (Some(near), Some(far)) = (steps(&nested(65)), steps(&nested(100_000))) else {
        return;
    };
    assert_eq!(near, far);
}

#[test]
fn blocks_entities_and_properties_caps_both_ways() {
    let thing = r##"{"@type": "Thing", "name": "t"}"##;
    let blocks = |n| Caps {
        max_json_ld_blocks: n,
        ..Caps::default()
    };
    let all = read_caps(&[thing, thing, thing], &blocks(3));
    assert_eq!(all.entities.len(), 3);
    assert!(all.cut.is_empty());
    let two = read_caps(&[thing, thing, thing], &blocks(2));
    assert_eq!(two.entities.len(), 2);
    let hit = two.cut.iter().find(|h| h.cap == "json_ld_blocks").unwrap();
    assert_eq!((hit.value, hit.max), (3, 2));

    let entities = |n| Caps {
        max_entities: n,
        ..Caps::default()
    };
    let three = r##"[{"@type": "A", "has": {"@type": "B"}}, {"@type": "C"}]"##;
    let all = read_caps(&[three], &entities(3));
    assert_eq!(all.entities.len(), 3);
    assert!(all.cut.is_empty());
    let two = read_caps(&[three], &entities(2));
    assert_eq!(two.entities.len(), 2);
    let hit = two.cut.iter().find(|h| h.cap == "entities").unwrap();
    assert_eq!((hit.value, hit.max), (3, 2));

    let props = |n| Caps {
        max_properties: n,
        ..Caps::default()
    };
    let three = r##"{"@type": ["A", "B", "C"], "x": 1, "y": 2, "z": 3}"##;
    let all = read_caps(&[three], &props(3));
    assert_eq!(keys(&all.entities[0]), ["x", "y", "z"]);
    assert_eq!(all.entities[0].types.len(), 3);
    assert_eq!(all.entities[0].more_properties, 0);
    assert!(all.cut.is_empty());
    let two = read_caps(&[three], &props(2));
    assert_eq!(keys(&two.entities[0]), ["x", "y"]);
    assert_eq!(two.entities[0].more_properties, 1);
    assert_eq!(two.entities[0].types, ["A", "B"]);
    assert!(has_cap(&two, "properties") && has_cap(&two, "types"));
}

#[test]
fn id_cycle_is_two_edges() {
    let ld = read(&[r##"[
        {"@type": "Person", "@id": "#a", "name": "A", "knows": {"@id": "#b"}},
        {"@type": "Person", "@id": "#b", "name": "B", "knows": {"@id": "#a"}}
    ]"##]);
    assert_eq!(ld.entities.len(), 2);
    assert_eq!(prop(&ld.entities[0], "knows"), [&HValue::Ref(1)]);
    assert_eq!(prop(&ld.entities[1], "knows"), [&HValue::Ref(0)]);
}

#[test]
fn the_clock_is_asked_per_block_and_entity_and_stops_the_read() {
    let thing = r##"{"@type": "Thing", "name": "t", "has": {"@type": "Thing"}}"##;
    let blocks: Vec<String> = vec![thing.to_owned(); 3];
    let mut asked = 0;
    let ld = json_ld(&blocks, &Caps::default(), &mut || {
        asked += 1;
        true
    });
    assert_eq!(ld.entities.len(), 6);
    // One reading per block and one per entity.
    assert_eq!(asked, 9);
    let mut asked = 0;
    let none = json_ld(&[], &Caps::default(), &mut || {
        asked += 1;
        true
    });
    assert_eq!(none, JsonLd::default());
    assert_eq!(asked, 0);
    // A stop keeps what was read before it.
    let mut left = 4;
    let ld = json_ld(&blocks, &Caps::default(), &mut || {
        left -= 1;
        left >= 0
    });
    assert!(ld.stopped);
    assert_eq!(ld.entities.len(), 2);
}

#[test]
fn json_ld_caps_defaults_are_pinned() {
    let c = Caps::default();
    assert_eq!(c.max_json_ld_bytes, 4 << 20);
    assert_eq!(c.max_json_ld_blocks, 100);
    assert_eq!(c.max_json_depth, 64);
    assert_eq!(c.max_json_ld_raw_bytes, 64 << 10);
    assert_eq!(c.max_entities, 10_000);
    assert_eq!(c.max_properties, 200);
}

#[test]
fn keys_are_cut_once_at_the_value_cap() {
    let caps = Caps {
        max_value_chars: 10,
        ..Caps::default()
    };
    let key = "k".repeat(5_000);
    let block = format!(
        r##"{{"@type": "T", "{key}": [1, 2, 3], "o": {{"{key}": 4}}, "{key}x": {{"a": 5}}}}"##
    );
    let ld = read_caps(&[&block], &caps);
    let e = &ld.entities[0];
    assert!(has_cap(&ld, "value_chars"), "{:?}", ld.cut);
    assert_eq!(
        keys(e),
        [
            "kkkkkkkkkk",
            "kkkkkkkkkk",
            "kkkkkkkkkk",
            "o.kkkkkkkk",
            "kkkkkkkkkk"
        ]
    );
    assert_eq!(prop(e, "o.kkkkkkkk"), [&text("4")]);
}

#[test]
fn long_keys_in_untyped_objects_cost_linear_work() {
    // A long key over an untyped object of many entries: each entry's key joins the outer
    // key. The work must follow the input, not the key length times the entries.
    let outer = "k".repeat(200_000);
    let inner: Vec<String> = (0..2_000).map(|i| format!("\"a{i}\": 1")).collect();
    let block = format!(r##"{{"@type": "T", "{outer}": {{{}}}}}"##, inner.join(", "));
    let Some(before) = work_steps() else {
        return;
    };
    let ld = read(&[&block]);
    let steps = work_steps().unwrap() - before;
    assert_eq!(ld.entities[0].more_properties, 2_000 - 200);
    assert!(
        steps < 8 * block.len() as u64,
        "{steps} steps for {} bytes",
        block.len()
    );
}

#[test]
fn entity_bytes_cap_both_ways() {
    // Each stored text costs its length and 40 bytes: the type "T" 41, each property
    // (key and value) 82; 205 in all.
    let block = r##"{"@type": "T", "a": "x", "b": "y"}"##;
    let caps = |n| Caps {
        max_entity_bytes: n,
        ..Caps::default()
    };
    let all = read_caps(&[block], &caps(205));
    assert_eq!(keys(&all.entities[0]), ["a", "b"]);
    assert!(all.cut.is_empty(), "{:?}", all.cut);
    let less = read_caps(&[block], &caps(204));
    assert_eq!(keys(&less.entities[0]), ["a"]);
    assert_eq!(less.entities[0].more_properties, 1);
    assert!(has_cap(&less, "entity_bytes"), "{:?}", less.cut);
    assert_eq!(Caps::default().max_entity_bytes, 16 << 20);
}

#[test]
fn a_typed_value_is_a_literal_not_an_entity() {
    let ld = read(&[r##"{"@type": "Article",
        "datePublished": {"@value": "2020-01-01", "@type": "Date"}}"##]);
    assert_eq!(ld.entities.len(), 1, "{ld:#?}");
    let e = &ld.entities[0];
    assert_eq!(prop(e, "datePublished"), [&text("2020-01-01")]);
    // Its datatype stays with it, as the language does.
    assert_eq!(prop(e, "datePublished.@type"), [&text("Date")]);
}

#[test]
fn a_second_type_key_joins_the_types() {
    let ld = read(&[r##"{"@type": "A", "@type": ["B"], "x": 1}"##]);
    assert_eq!(ld.entities[0].types, ["A", "B"]);
    assert_eq!(keys(&ld.entities[0]), ["x"]);
}

#[test]
fn numbers_keep_their_digits_short() {
    let ld = read(&[
        r##"{"@type": "T", "big": 123456789012345678901234, "huge": 1e300,
        "int": 42, "neg": -7, "frac": 0.5}"##,
    ]);
    let e = &ld.entities[0];
    // No zeros made up past the float's digits: the short exponent form (serde_json's float
    // parse may round the last digit).
    let [HValue::Text { text: big, .. }] = prop(e, "big")[..] else {
        panic!("{e:?}");
    };
    assert!(
        big.starts_with("1.23456789012345") && big.ends_with("e23"),
        "{big}"
    );
    assert_eq!(prop(e, "huge"), [&text("1e300")]);
    assert_eq!(prop(e, "int"), [&text("42")]);
    assert_eq!(prop(e, "neg"), [&text("-7")]);
    assert_eq!(prop(e, "frac"), [&text("0.5")]);
}

/// A block of one entity with `n` distinct contexts.
fn contexts_block(n: usize) -> String {
    let list: Vec<String> = (0..n)
        .map(|i| format!("\"https://example.org/ctx/{i}\""))
        .collect();
    format!(
        r##"{{"@context": [{}], "@type": "T", "a": "1"}}"##,
        list.join(",")
    )
}

#[test]
fn many_contexts_never_panic() {
    // More contexts than the property cap allows.
    let ld = read(&[&contexts_block(203)]);
    let e = &ld.entities[0];
    assert_eq!(e.properties.len(), 200);
    assert_eq!(e.more_properties, 4);
    assert_eq!(ld.contexts, 203);
    // An entity already full, and contexts after the byte total is spent.
    for caps in [
        Caps {
            max_properties: 1,
            ..Caps::default()
        },
        Caps {
            max_entity_bytes: 200,
            ..Caps::default()
        },
    ] {
        for n in [1, 2, 3, 10, 300] {
            let ld = read_caps(&[&contexts_block(n)], &caps);
            let e = &ld.entities[0];
            assert!(e.properties.len() <= caps.max_properties);
            assert_eq!(
                e.properties.len() as u32 + e.more_properties,
                n as u32 + 1,
                "{n}: {e:?}"
            );
        }
    }
}

#[test]
fn contexts_cost_linear_work_and_ask_the_clock() {
    let steps = |n: usize| -> Option<u64> {
        let block = contexts_block(n);
        let before = work_steps()?;
        let ld = read(&[&block]);
        assert_eq!(ld.contexts as usize, n);
        Some(work_steps()? - before)
    };
    if let (Some(small), Some(large)) = (steps(5_000), steps(20_000)) {
        assert!(
            large < small * 5,
            "{small} steps for 5,000 contexts, {large} for 20,000"
        );
    }
    let mut asked = 0;
    let blocks = vec![contexts_block(20_000)];
    json_ld(&blocks, &Caps::default(), &mut || {
        asked += 1;
        true
    });
    // One reading for the block, one for the entity, and one per 4,096 values.
    assert!(asked >= 6, "{asked}");
}

/// A block of `tops` top entities in a graph and `contexts` distinct contexts.
fn tops_and_contexts(tops: usize, contexts: usize) -> String {
    let list: Vec<String> = (0..contexts)
        .map(|i| format!("\"https://example.org/ctx/{i}\""))
        .collect();
    let things = vec![r#"{"@type": "T"}"#; tops].join(",");
    format!(
        r##"{{"@context": [{}], "@graph": [{things}]}}"##,
        list.join(",")
    )
}

#[test]
fn contexts_on_many_tops_cost_linear_work_once_the_total_is_spent() {
    // The total holds the types and a few contexts: the rest of every top's contexts must be
    // counted in one step, not one by one.
    let caps = Caps {
        max_entity_bytes: 4_096,
        ..Caps::default()
    };
    let steps = |tops: usize, contexts: usize| -> Option<u64> {
        let block = tops_and_contexts(tops, contexts);
        let before = work_steps()?;
        let ld = read_caps(&[&block], &caps);
        assert_eq!(ld.entities.len(), tops);
        let counted: u64 = ld
            .entities
            .iter()
            .map(|e| e.properties.len() as u64 + u64::from(e.more_properties))
            .sum();
        assert_eq!(counted, (tops * contexts) as u64);
        assert!(has_cap(&ld, "entity_bytes"));
        Some(work_steps()? - before)
    };
    if let (Some(small), Some(large)) = (steps(1_000, 2_000), steps(2_000, 4_000)) {
        assert!(
            large < small * 3,
            "{small} steps for 1,000 x 2,000, {large} for 2,000 x 4,000"
        );
    }
    // The clock is asked once per top entity at the end of the block, so a stop there ends it.
    let block = tops_and_contexts(10, 3);
    let mut asked = 0;
    json_ld(&[block], &caps, &mut || {
        asked += 1;
        true
    });
    // One for the block, one per entity while it is read, one per entity for its contexts.
    assert_eq!(asked, 1 + 10 + 10);
}

/// An entity is marked as of another vocabulary when its block names a context other than
/// schema.org, or holds an inline context Rezzer does not read: its bare keys are then not
/// schema.org terms. Every entity of the block is marked, a nested or `@graph` one too. An
/// inline context that only keeps schema.org as its `@vocab` is read as schema.org.
#[test]
fn entities_under_another_vocabulary_are_marked() {
    let foreign = |block: &str| -> Vec<bool> {
        read(&[block])
            .entities
            .iter()
            .map(|e| e.foreign_context)
            .collect()
    };
    // Probe p15: an inline @vocab of another vocabulary.
    assert_eq!(
        foreign(
            r#"{"@context":{"@vocab":"https://example.org/v/"},"@type":"Article","name":"A",
               "author":{"@type":"Person","name":"X"}}"#
        ),
        [true, true]
    );
    // Probe p16: schema.org with an inline object of term definitions, not read.
    assert_eq!(
        foreign(
            r#"{"@context":["https://schema.org",{"ex":"https://example.org/"}],
               "@type":"WebPage","mainEntity":{"@type":"Article","name":"A"}}"#
        ),
        [true, true]
    );
    // Probe p17: a string context of another vocabulary with a @graph: the article is no
    // top entity, and is marked too.
    assert_eq!(
        foreign(
            r##"{"@context":"https://example.org/ctx","@graph":[
                {"@type":"WebPage","mainEntity":{"@id":"#a"}},
                {"@id":"#a","@type":"Article","name":"A"}]}"##
        ),
        [true, true]
    );
    // A nested context of another vocabulary marks the block.
    assert_eq!(
        foreign(
            r#"{"@context":"https://schema.org","@type":"Article",
               "author":{"@context":"https://example.org/v","@type":"Person","name":"X"}}"#
        ),
        [true, true]
    );
    // schema.org kept: probe p18, no context, and an inline @vocab of schema.org.
    for block in [
        r#"{"@context":"https://schema.org","@type":"Article","name":"A",
            "author":{"@type":"Person","name":"X"}}"#,
        r#"{"@type":"Article","name":"A"}"#,
        r#"{"@context":{"@vocab":"https://schema.org/"},"@type":"Article","name":"A"}"#,
        r#"{"@context":{"@vocab":"http://schema.org/","@language":"de"},"@type":"Article"}"#,
    ] {
        assert!(foreign(block).iter().all(|f| !f), "{block}");
    }
    // The schema.org @vocab object is read, not counted as an inline context not read.
    let ld = read(&[r#"{"@context":{"@vocab":"https://schema.org/"},"@type":"Article"}"#]);
    assert_eq!(ld.inline_contexts, 0);
    // One block's mark does not reach the next block.
    let ld = read(&[
        r#"{"@context":{"@vocab":"https://example.org/v/"},"@type":"Article"}"#,
        r#"{"@context":"https://schema.org","@type":"Article"}"#,
    ]);
    let marks: Vec<bool> = ld.entities.iter().map(|e| e.foreign_context).collect();
    assert_eq!(marks, [true, false]);
}
