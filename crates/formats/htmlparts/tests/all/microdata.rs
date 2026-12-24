// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Microdata items by the WHATWG model (spec 6.4): nested items, the value rules, `itemref`
//! with a visited set, values that are never copied (form values, scripts), every cap both
//! ways, the clock and the work of hostile shapes.

use htmlparts::{
    Caps, HEntity, HValue, MICRODATA_VALUE_CHARS, MICRODATA_VALUE_NODES, Microdata, Tree, WITHHELD,
    microdata, parse_page, work_steps,
};

fn tree(html: &str) -> Tree {
    parse_page(html, false, &Caps::default(), &mut || true)
        .0
        .tree
}

fn read(html: &str) -> Microdata {
    read_caps(html, &Caps::default())
}

fn read_caps(html: &str, caps: &Caps) -> Microdata {
    microdata(&tree(html), caps, 0, &mut || true)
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

fn has_cap(md: &Microdata, cap: &str) -> bool {
    md.cut.iter().any(|h| h.cap == cap)
}

const POSTING: &str = r##"<!DOCTYPE html><html><head><title>t</title></head><body>
<article itemscope itemtype="https://schema.org/BlogPosting" itemid="https://example.org/p/1">
  <h1 itemprop="headline">Microdata  in
     practice</h1>
  <p>By <span itemprop="author" itemscope itemtype="https://schema.org/Person">
     <span itemprop="name">Jo Doe</span>
     <a itemprop="url" href="https://jo:pw@example.org/jo">home</a></span></p>
  <time itemprop="datePublished" datetime="2026-10-01">1 October</time>
  <time itemprop="dateModified">2026-10-02</time>
  <img itemprop="image" src="/img/a.png" alt="">
  <meta itemprop="inLanguage" content="en">
  <data itemprop="wordCount" value="1200">about a thousand</data>
  <meter itemprop="ratingValue" value="4" min="0" max="5">4 of 5</meter>
  <object itemprop="encoding" data="data:text/plain;base64,c2VjcmV0"></object>
  <a itemprop="sameAs" href="javascript:alert(document.cookie)">x</a>
  <div itemprop="publisher" itemscope itemtype="http://schema.org/Organization">
    <span itemprop="name">Example Press</span>
    <div itemprop="logo" itemscope itemtype="https://schema.org/ImageObject">
      <link itemprop="url" href="https://example.org/logo.png">
    </div>
  </div>
  <p itemprop="keywords tags keywords">html, microdata</p>
</article>
<div itemscope itemtype="http://data-vocabulary.org/Person/"><span itemprop="name">Old</span></div>
</body></html>"##;

#[test]
fn microdata_nested_items() {
    let md = read(POSTING);
    assert!(md.cut.is_empty() && !md.stopped && !md.cycle_cut, "{md:#?}");
    let names: Vec<_> = md.entities.iter().map(|e| e.name.as_deref()).collect();
    // A holder before what it holds; the second top item after the first one's items.
    assert_eq!(
        names,
        [
            Some("Microdata in practice"),
            Some("Jo Doe"),
            Some("Example Press"),
            None,
            Some("Old"),
        ]
    );
    assert!(md.entities.iter().all(|e| e.source == "microdata"));
    let post = &md.entities[0];
    // The type shown is the last path segment of `itemtype`.
    assert_eq!(post.types, ["BlogPosting"]);
    assert_eq!(post.id.as_deref(), Some("https://example.org/p/1"));
    // Properties in tree order; the name key is the name, not a property; one element's
    // repeated name gives one property.
    assert_eq!(
        keys(post),
        [
            "author",
            "datePublished",
            "dateModified",
            "image",
            "inLanguage",
            "wordCount",
            "ratingValue",
            "encoding",
            "sameAs",
            "publisher",
            "keywords",
            "tags",
        ]
    );
    assert_eq!(prop(post, "author"), [&HValue::Ref(1)]);
    assert_eq!(prop(post, "publisher"), [&HValue::Ref(2)]);
    // `time`: its `datetime`, else its text.
    assert_eq!(prop(post, "datePublished"), [&text("2026-10-01")]);
    assert_eq!(prop(post, "dateModified"), [&text("2026-10-02")]);
    // Addresses as written, stored as addresses are: no login, no payload, no script.
    assert_eq!(prop(post, "image"), [&text("/img/a.png")]);
    assert_eq!(prop(post, "encoding"), [&text("data:text/plain;6 bytes")]);
    assert_eq!(prop(post, "sameAs"), [&text("javascript:")]);
    assert_eq!(
        prop(&md.entities[1], "url"),
        [&text("https://example.org/jo")]
    );
    assert_eq!(prop(post, "inLanguage"), [&text("en")]);
    // `data` and `meter`: their `value`, not their text.
    assert_eq!(prop(post, "wordCount"), [&text("1200")]);
    assert_eq!(prop(post, "ratingValue"), [&text("4")]);
    assert_eq!(prop(post, "keywords"), [&text("html, microdata")]);
    assert_eq!(prop(&md.entities[2], "logo"), [&HValue::Ref(3)]);
    assert_eq!(md.entities[2].types, ["Organization"]);
    assert_eq!(
        prop(&md.entities[3], "url"),
        [&text("https://example.org/logo.png")]
    );
    // The last segment is shown and the full address kept as written, for every item.
    let old = &md.entities[4];
    assert_eq!(old.types, ["Person"]);
    assert_eq!(old.type_addresses, ["http://data-vocabulary.org/Person/"]);
    assert_eq!(post.type_addresses, ["https://schema.org/BlogPosting"]);
    assert_eq!(
        md.entities[2].type_addresses,
        ["http://schema.org/Organization"]
    );
    // The addresses are no properties.
    assert!(md.entities.iter().all(|e| prop(e, "itemtype").is_empty()));
}

#[test]
fn a_page_without_items_asks_the_clock_nothing() {
    let mut asked = 0;
    let md = microdata(
        &tree("<p itemprop=name>Not an item</p>"),
        &Caps::default(),
        0,
        &mut || {
            asked += 1;
            true
        },
    );
    // The stray itemprop element is counted, without asking the clock.
    assert_eq!(
        md,
        Microdata {
            outside_props: Some(1),
            ..Microdata::default()
        }
    );
    assert_eq!(asked, 0);
}

#[test]
fn only_items_without_itemprop_are_top_level() {
    // An item with `itemprop` that no item reaches is not a top-level item.
    let md = read(
        r#"<div itemscope itemprop="lost"><span itemprop="name">x</span></div>
           <div itemscope><span itemprop="name">top</span></div>"#,
    );
    assert_eq!(md.entities.len(), 1);
    assert_eq!(md.entities[0].name.as_deref(), Some("top"));
    assert!(md.entities[0].types.is_empty());
}

#[test]
fn itemref_properties_join_in_tree_order() {
    let md = read(
        r#"<p id="before"><span itemprop="a">1</span></p>
           <div itemscope itemref="after before after"><span itemprop="b">2</span></div>
           <p id="after"><span itemprop="c">3</span></p>"#,
    );
    let e = &md.entities[0];
    assert_eq!(keys(e), ["a", "b", "c"]);
    // A name written twice in `itemref` is one reference, not a loop.
    assert!(!md.cycle_cut);
}

#[test]
fn itemref_cycle_and_itemref_to_ancestor_end() {
    // An item that refers to its own ancestor: the crawl meets the item again and stops there.
    let md = read(
        r#"<div id="wrap"><div itemscope itemref="wrap"><span itemprop="a">1</span></div>
           <span itemprop="b">2</span></div>"#,
    );
    assert_eq!(md.entities.len(), 1);
    assert_eq!(keys(&md.entities[0]), ["a", "b"]);
    assert!(md.cycle_cut);

    // An item that refers to itself.
    let md = read(r#"<div itemscope id="s" itemref="s"><span itemprop="a">1</span></div>"#);
    assert_eq!(keys(&md.entities[0]), ["a"]);
    assert!(md.cycle_cut);

    // Two items that hold each other through `itemref`: each is built once, and the loop is
    // two edges.
    let md = read(
        r#"<div itemscope><div itemprop="first" itemscope id="a" itemref="b">
             <span itemprop="name">A</span></div></div>
           <div itemprop="second" itemscope id="b" itemref="a"><span itemprop="name">B</span></div>"#,
    );
    let names: Vec<_> = md.entities.iter().map(|e| e.name.as_deref()).collect();
    assert_eq!(names, [None, Some("A"), Some("B")]);
    assert_eq!(prop(&md.entities[0], "first"), [&HValue::Ref(1)]);
    assert_eq!(prop(&md.entities[1], "second"), [&HValue::Ref(2)]);
    assert_eq!(prop(&md.entities[2], "first"), [&HValue::Ref(1)]);
    assert!(!md.cycle_cut);

    // An `itemref` to an id of no element is no property.
    let md = read(r#"<div itemscope itemref="nowhere"><span itemprop="a">1</span></div>"#);
    assert_eq!(keys(&md.entities[0]), ["a"]);
}

#[test]
fn form_values_and_scripts_are_never_copied() {
    let md = read(
        r#"<div itemscope>
             <input itemprop="pw" type="password" value="hunter2-secret">
             <input itemprop="token" type="hidden" value="csrf-secret-value">
             <input itemprop="card" autocomplete="cc-number" value="4111-secret">
             <button itemprop="otp" autocomplete="one-time-code">otp-secret-text</button>
             <textarea itemprop="note">textarea-secret</textarea>
             <select itemprop="pick"><option selected>option-secret</option></select>
             <span itemprop="opt"><select><option>inner-secret</option></select>shown</span>
             <datalist itemprop="list"><option value="datalist-secret">datalist-secret</option></datalist>
             <option itemprop="lone">lone-option-secret</option>
             <input itemprop="plain" value="typed-value-secret">
             <meta itemprop="tok" name="csrf-token" content="meta-secret">
             <meta itemprop="cookie" http-equiv="set-cookie" content="cookie-secret">
             <span itemprop="code">a<script>script-secret</script>b<style>style-secret</style></span>
             <script itemprop="data">whole-script-secret</script>
           </div>"#,
    );
    let e = &md.entities[0];
    let all = format!("{md:?}");
    for secret in [
        "hunter2",
        "csrf-secret",
        "4111",
        "otp-secret",
        "textarea-secret",
        "option-secret",
        "inner-secret",
        "datalist-secret",
        "lone-option",
        "typed-value",
        "meta-secret",
        "cookie-secret",
        "script-secret",
        "style-secret",
    ] {
        assert!(!all.contains(secret), "{secret} in {all}");
    }
    for key in [
        "pw", "token", "card", "otp", "note", "pick", "list", "lone", "tok", "cookie",
    ] {
        assert_eq!(prop(e, key), [&text(WITHHELD)], "{key}");
    }
    // A control that holds no secret has no text: its value is never read.
    assert_eq!(prop(e, "plain"), [&text("")]);
    assert_eq!(prop(e, "opt"), [&text("shown")]);
    assert_eq!(prop(e, "code"), [&text("ab")]);
    // A script's text is no value.
    assert!(prop(e, "data").is_empty());
}

#[test]
fn values_are_cut_at_500_characters_both_ways() {
    assert_eq!(MICRODATA_VALUE_CHARS, 500);
    let at = |n: usize| {
        let md = read(&format!(
            "<div itemscope><p itemprop=body>{}</p></div>",
            "\u{e9}".repeat(n)
        ));
        let HValue::Text { text: t, cut } = prop(&md.entities[0], "body")[0].clone() else {
            panic!("a text")
        };
        (t.chars().count(), cut, has_cap(&md, "value_chars"))
    };
    // A value cut at its cap says so; a whole one does not.
    assert_eq!(at(500), (500, false, false));
    assert_eq!(at(501), (500, true, true));
}

#[test]
fn every_cut_value_is_flagged_and_whole_values_are_not() {
    let long = "x".repeat(MICRODATA_VALUE_CHARS + 1);
    let start = "x".repeat(MICRODATA_VALUE_CHARS);
    // An attribute value (meta, data, time) and a name, cut at the value cap.
    let md = read(&format!(
        r#"<div itemscope><meta itemprop=m content="{long}"><data itemprop=d value="{long}">x</data>
        <time itemprop=t datetime="{long}">x</time><b itemprop=name>{long}</b>
        <meta itemprop=short content="ok"></div>"#
    ));
    let e = &md.entities[0];
    for key in ["m", "d", "t"] {
        assert_eq!(prop(e, key), [&cut_text(&start)], "{key}");
    }
    assert_eq!(prop(e, "short"), [&text("ok")]);
    assert_eq!(e.name.as_deref(), Some(start.as_str()));
    assert!(e.name_cut);
    // A whole name is not marked.
    let md = read("<div itemscope><b itemprop=name>Ann</b></div>");
    assert!(!md.entities[0].name_cut);
    // A text cut by its node budget keeps its flag, also where a second item shares it
    // through itemref (the text is read once per page).
    let md = read(&format!(
        r#"<div itemscope itemref=v></div><div itemscope itemref=v></div>
        <div id=v itemprop=body>early{}late</div>"#,
        "<i></i>".repeat(MICRODATA_VALUE_NODES)
    ));
    assert_eq!(md.entities.len(), 2);
    for e in &md.entities {
        assert_eq!(prop(e, "body"), [&cut_text("early")]);
    }
}

#[test]
fn a_text_cut_by_the_item_budget_is_flagged() {
    let caps = Caps {
        max_item_text_nodes: 5,
        ..Caps::default()
    };
    // The first value reads 3 nodes (b, its text, i), the second has two nodes left (p and
    // its first text): it keeps the start of its text and says it is cut.
    let md = read_caps(
        "<div itemscope><b itemprop=a>one<i></i></b><p itemprop=b>two<i></i>three</p></div>",
        &caps,
    );
    let e = &md.entities[0];
    assert_eq!(prop(e, "a"), [&text("one")]);
    assert_eq!(prop(e, "b"), [&cut_text("two")]);
    assert!(has_cap(&md, "item_text_nodes"));
}

#[test]
fn itemprop_elements_outside_every_item_are_counted() {
    // Two stray itemprop elements (one with itemscope too: no item holds it), one property
    // of an item, and one outside the item that the item names through itemref.
    let md = read(
        r#"<p itemprop=stray>a</p><div itemprop=lone itemscope><b itemprop=in>b</b></div>
        <div itemscope itemref=r><b itemprop=own>c</b></div><span id=r itemprop=via>d</span>"#,
    );
    assert_eq!(md.outside_props, Some(2));
    // A page with no item at all: every itemprop element is outside.
    let md = read("<p itemprop=a>1</p><p itemprop=b>2</p><p>3</p>");
    assert!(md.entities.is_empty());
    assert_eq!(md.outside_props, Some(2));
    // A page without itemprop counts nothing.
    assert_eq!(read("<div itemscope></div>").outside_props, Some(0));
    // When not every item was read, an unread item's itemref target cannot be told apart
    // from a stray element: no count is given.
    let caps = Caps {
        max_items: 1,
        ..Caps::default()
    };
    let md = read_caps(
        r#"<div itemscope></div><div itemscope itemref=r></div><b id=r itemprop=x>1</b>"#,
        &caps,
    );
    assert!(has_cap(&md, "items"));
    assert_eq!(md.outside_props, None);
    let md = microdata(
        &tree(r#"<div itemscope><b itemprop=a>1</b></div><b itemprop=x>1</b>"#),
        &Caps::default(),
        0,
        &mut || false,
    );
    assert!(md.stopped);
    assert_eq!(md.outside_props, None);
}

#[test]
fn a_value_reads_at_most_its_node_budget_both_ways() {
    assert_eq!(MICRODATA_VALUE_NODES, 2_048);
    // The value element, then `n` empty elements, then the text.
    let at = |n: usize| {
        let md = read(&format!(
            "<div itemscope><div itemprop=body>{}late</div></div>",
            "<i></i>".repeat(n)
        ));
        (
            prop(&md.entities[0], "body")
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
            has_cap(&md, "value_nodes"),
        )
    };
    assert_eq!(at(MICRODATA_VALUE_NODES - 2), (vec![text("late")], false));
    // Nothing read before the budget ran out: no value, never an empty one.
    assert_eq!(at(MICRODATA_VALUE_NODES - 1), (vec![], true));
    // Text read before the budget ran out is kept, as a cut value.
    let md = read(&format!(
        "<div itemscope><div itemprop=body>early{}late</div></div>",
        "<i></i>".repeat(MICRODATA_VALUE_NODES)
    ));
    assert_eq!(prop(&md.entities[0], "body"), [&cut_text("early")]);
    assert!(has_cap(&md, "value_nodes"));
}

#[test]
fn items_and_steps_caps_both_ways() {
    let c = Caps::default();
    assert_eq!(c.max_items, 10_000);
    assert_eq!(c.max_itemref_steps, 1_000);

    let three = "<div itemscope><b itemprop=n>1</b></div>".repeat(3);
    let caps = Caps {
        max_items: 2,
        ..Caps::default()
    };
    let md = read_caps(&three, &caps);
    assert_eq!(md.entities.len(), 2);
    assert!(has_cap(&md, "items"));
    let caps = Caps {
        max_items: 3,
        ..Caps::default()
    };
    let md = read_caps(&three, &caps);
    assert_eq!(md.entities.len(), 3);
    assert!(!has_cap(&md, "items"));

    // An item refers to a list of 4 elements: the list, three items and nothing else, 4 steps.
    let page = r#"<div itemscope itemref="l"></div>
        <ul id="l"><li itemprop="a">1</li><li itemprop="b">2</li><li itemprop="c">3</li></ul>"#;
    let caps = Caps {
        max_itemref_steps: 4,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert_eq!(keys(&md.entities[0]), ["a", "b", "c"]);
    assert!(!has_cap(&md, "itemref_steps"));
    let caps = Caps {
        max_itemref_steps: 3,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert!(md.entities[0].properties.len() < 3);
    assert!(has_cap(&md, "itemref_steps"));

    // The property cap and the shared total of entity bytes.
    let caps = Caps {
        max_properties: 1,
        ..Caps::default()
    };
    let md = read_caps(
        "<div itemscope><b itemprop=a>1</b><b itemprop=b>2</b></div>",
        &caps,
    );
    assert_eq!(keys(&md.entities[0]), ["a"]);
    assert_eq!(md.entities[0].more_properties, 1);
    assert!(has_cap(&md, "properties"));
    let page = "<div itemscope><b itemprop=a>1</b></div>";
    let need = read(page).entity_bytes;
    assert!(need > 0);
    let caps = Caps {
        max_entity_bytes: need + 10,
        ..Caps::default()
    };
    // The bytes JSON-LD used before count against the same total.
    let md = microdata(&tree(page), &caps, 10, &mut || true);
    assert_eq!(keys(&md.entities[0]), ["a"]);
    assert!(!has_cap(&md, "entity_bytes"));
    let md = microdata(&tree(page), &caps, 11, &mut || true);
    assert!(md.entities[0].properties.is_empty());
    assert_eq!(md.entities[0].more_properties, 1);
    assert!(has_cap(&md, "entity_bytes"));
}

#[test]
fn the_clock_is_asked_per_item_and_stops_the_read() {
    let page = "<div itemscope><b itemprop=n>1</b><i itemprop=x itemscope></i></div>".repeat(3);
    let mut asked = 0;
    let md = microdata(&tree(&page), &Caps::default(), 0, &mut || {
        asked += 1;
        true
    });
    assert_eq!(md.entities.len(), 6);
    assert_eq!(asked, 6);
    // A stop keeps the items built before it, without references to the others.
    let mut left = 3;
    let md = microdata(&tree(&page), &Caps::default(), 0, &mut || {
        left -= 1;
        left >= 0
    });
    assert!(md.stopped);
    assert_eq!(md.entities.len(), 3);
    for e in &md.entities {
        for (_, v) in &e.properties {
            if let HValue::Ref(i) = v {
                assert!((*i as usize) < md.entities.len());
            }
        }
    }
}

/// The work steps of [`microdata`] alone on the page `html` (the parse not counted).
fn steps(html: &str) -> Option<u64> {
    let t = tree(html);
    let before = work_steps()?;
    let md = microdata(&t, &Caps::default(), 0, &mut || true);
    assert!(!md.entities.is_empty());
    Some(work_steps()? - before)
}

/// Asserts that the shape built by `page` costs linear work: four times the size, under five
/// times the steps.
fn linear(what: &str, page: impl Fn(usize) -> String, n: usize) {
    if let (Some(small), Some(large)) = (steps(&page(n)), steps(&page(4 * n))) {
        assert!(
            large < small * 5,
            "{what}: {small} steps for {n}, {large} for {}",
            4 * n
        );
    }
}

#[test]
fn hostile_shapes_cost_linear_work() {
    linear(
        "many items",
        |n| "<div itemscope><b itemprop=n>v</b></div>".repeat(n),
        2_000,
    );
    // Nested items, each the property of the one around it.
    linear(
        "deep items",
        |n| {
            format!(
                "<div itemscope>{}x{}</div>",
                "<div itemprop=p itemscope>".repeat(n),
                "</div>".repeat(n)
            )
        },
        50,
    );
    // Nested text properties without items: each reads the text below it, which grows with
    // the page.
    linear(
        "deep properties",
        |n| {
            format!(
                "<div itemscope>{}{}{}</div>",
                "<div itemprop=p>".repeat(n),
                "<i>x</i>".repeat(80 * n),
                "</div>".repeat(n)
            )
        },
        50,
    );
    // A chain of items, each referring to the next.
    linear(
        "itemref chain",
        |n| {
            (0..n)
                .map(|i| {
                    format!(
                        "<div itemscope itemprop=next id=i{i} itemref=i{}><b itemprop=n>v</b></div>",
                        i + 1
                    )
                })
                .collect::<String>()
                + "<div itemscope itemref=i0></div>"
        },
        500,
    );
    // Many items referring to one element, which grows with the page.
    linear(
        "many itemrefs to one id",
        |n| {
            format!(
                "<div id=big>{}</div>{}",
                "<b itemprop=n>v</b>".repeat(25 * n),
                "<div itemscope itemref=big></div>".repeat(n)
            )
        },
        200,
    );
    // One item with a long `itemref` of one id written many times, and of many ids.
    linear(
        "long itemref",
        |n| {
            format!(
                "<p id=a itemprop=x>1</p><div itemscope itemref=\"{}\"></div>",
                "a ".repeat(n)
            )
        },
        20_000,
    );
}

#[test]
fn names_and_types_are_cut_at_the_key_cap_both_ways() {
    let page =
        r#"<div itemscope itemtype="https://schema.org/Abcdef"><b itemprop="abcdef">v</b></div>"#;
    let caps = Caps {
        max_value_chars: 6,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert_eq!(keys(&md.entities[0]), ["abcdef"]);
    assert_eq!(md.entities[0].types, ["Abcdef"]);
    assert!(!has_cap(&md, "key_chars"));
    let caps = Caps {
        max_value_chars: 5,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert_eq!(keys(&md.entities[0]), ["abcde"]);
    assert_eq!(md.entities[0].types, ["Abcde"]);
    assert!(has_cap(&md, "key_chars"));
    // The value is not cut by the key cap.
    assert_eq!(prop(&md.entities[0], "abcde"), [&text("v")]);
}

#[test]
fn a_title_property_gives_its_text() {
    let md = read(
        r#"<html itemscope itemtype="https://schema.org/WebPage"><head>
           <title itemprop="name">Page  title</title></head>
           <body><p itemprop="description">d</p></body></html>"#,
    );
    assert_eq!(md.entities[0].name.as_deref(), Some("Page title"));
    assert!(md.cut.is_empty(), "{:?}", md.cut);
}

#[test]
fn schema_org_and_foreign_types_keep_their_addresses() {
    let md = read(
        r#"<div itemscope itemtype="http://example.org/v/Article"><b itemprop=name>F</b></div>
           <div itemscope itemtype="https://schema.org/Article  http://schema.org/Thing">
             <b itemprop=name>S</b></div>"#,
    );
    assert_eq!(md.entities[0].types, ["Article"]);
    assert_eq!(
        md.entities[0].type_addresses,
        ["http://example.org/v/Article"]
    );
    assert_eq!(md.entities[1].types, ["Article", "Thing"]);
    assert_eq!(
        md.entities[1].type_addresses,
        ["https://schema.org/Article", "http://schema.org/Thing"]
    );
}

/// One block of `depth` nested text properties around `MICRODATA_VALUE_NODES - 1` empty
/// elements, named by `items` items through `itemref`.
fn nested_shared(items: usize, depth: usize) -> String {
    format!(
        "<div id=b>{}{}{}</div>{}",
        "<span itemprop=p>".repeat(depth),
        "<i></i>".repeat(MICRODATA_VALUE_NODES - 1),
        "</span>".repeat(depth),
        "<div itemscope itemref=b></div>".repeat(items)
    )
}

#[test]
fn the_text_of_one_item_reads_at_most_its_budget_both_ways() {
    let c = Caps::default();
    assert_eq!(c.max_item_text_nodes, 8_192);
    // One item with two text values of 2 nodes each (the element and its text).
    let page = "<div itemscope><b itemprop=a>1</b><b itemprop=b>2</b></div>";
    let caps = Caps {
        max_item_text_nodes: 4,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert_eq!(keys(&md.entities[0]), ["a", "b"]);
    assert!(!has_cap(&md, "item_text_nodes"));
    let caps = Caps {
        max_item_text_nodes: 3,
        ..Caps::default()
    };
    let md = read_caps(page, &caps);
    assert_eq!(keys(&md.entities[0]), ["a"]);
    assert!(has_cap(&md, "item_text_nodes"));
    // An attribute value costs no text: it is read past the budget.
    let md = read_caps(
        "<div itemscope><b itemprop=a>1</b><b itemprop=b>2</b><meta itemprop=c content=3></div>",
        &caps,
    );
    assert_eq!(keys(&md.entities[0]), ["a", "c"]);
}

#[test]
fn items_sharing_an_element_each_get_its_values() {
    let md = read(&nested_shared(3, 2).replace("<i></i>", ""));
    assert_eq!(md.entities.len(), 3);
    for e in &md.entities {
        assert_eq!(keys(e), ["p", "p"]);
    }
}

#[test]
fn nested_properties_shared_through_itemref_cost_linear_work() {
    // Each of the 200 nested properties would read the same deep subtree: the budget of each
    // item and the values read once per page keep the work linear in the items, far below
    // what the item count times every value's budget would be.
    linear("nested shared", |n| nested_shared(n, 200), 250);
    if let Some(steps) = steps(&nested_shared(1_000, 200)) {
        let caps = Caps::default();
        let bound = 1_000 * (caps.max_itemref_steps + caps.max_item_text_nodes) as u64;
        assert!(steps < bound, "{steps} steps, bound {bound}");
    }
    // Without itemref: many items, each holding the nested block itself.
    linear(
        "nested own",
        |n| {
            format!(
                "<div itemscope>{}{}{}</div>",
                "<span itemprop=p>".repeat(100),
                "<i></i>".repeat(MICRODATA_VALUE_NODES - 1),
                "</span>".repeat(100)
            )
            .repeat(n)
        },
        5,
    );
}
