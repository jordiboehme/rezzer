// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Link facts and table notes on the page facet (spec 9.1, 11.3).

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Anchor, LossReason, Severity};

fn read_with(html: &str, caps: &Caps, base: Option<&str>) -> Body {
    let input = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    };
    read_body(
        &input,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_with(html, &Caps::default(), None)
}

fn links(n: usize) -> String {
    (0..n)
        .map(|i| format!("<p><a href=\"https://e.example/{i}\">l{i}</a></p>"))
        .collect()
}

fn limit_losses(body: &Body, word: &str) -> usize {
    body.losses
        .iter()
        .filter(|l| {
            l.why == LossReason::Limit && l.severity == Severity::Info && l.what.contains(word)
        })
        .count()
}

#[test]
fn the_link_list_has_href_target_text_rel_and_place() {
    let body = read_with(
        "<h1>Top</h1><p><a href=\"/a\" rel=\"NoFollow ugc\">A <b>b</b></a> \
         <a href=\"#s\">to s</a></p><h2 id=s>S</h2>\
         <p><a href=\"javascript:alert(1)\">js</a> <a href=\"mailto:x@e.org\">m</a></p>",
        &Caps::default(),
        Some("https://e.org/dir/page"),
    );
    let l = &body.page.link_list;
    assert_eq!(l.len(), 4, "{l:?}");
    assert_eq!(l[0].href, "/a");
    assert_eq!(l[0].target, "https://e.org/a");
    assert_eq!(l[0].text, "A b");
    assert_eq!(l[0].rel, ["nofollow", "ugc"]);
    assert_eq!(l[0].anchor, None);
    assert_eq!(l[1].href, "#s");
    assert_eq!(l[1].target, "https://e.org/dir/page#s");
    assert_eq!(l[1].anchor, Some(Anchor("h:s".into())));
    assert_eq!(
        (l[2].href.as_str(), l[2].target.as_str()),
        ("javascript:", "javascript:")
    );
    assert_eq!(l[3].target, "mailto:x@e.org");
    let s = &body.page.link_stats;
    assert_eq!((s.internal, s.external, s.broken), (2, 0, 0));
    assert_eq!(
        s.by_scheme,
        [
            ("https".to_string(), 2),
            ("javascript".to_string(), 1),
            ("mailto".to_string(), 1)
        ]
    );
}

#[test]
fn broken_in_page_links_are_counted_once_and_name_the_first_five() {
    let body = read(
        "<h1>T</h1><p><a href=\"#n1\">a</a> <a href=\"#n1\">b</a> <a href=\"#n2\">c</a> \
         <a href=\"#n3\">d</a> <a href=\"#n4\">e</a> <a href=\"#n5\">f</a> <a href=\"#n6\">g</a></p>",
    );
    let s = &body.page.link_stats;
    assert_eq!(s.broken, 7);
    assert_eq!(s.broken_first, ["#n1", "#n2", "#n3", "#n4", "#n5"]);
    assert_eq!(s.internal, 7);
    assert!(body.page.link_list.iter().all(|l| l.anchor.is_none()));
    assert_eq!(body.page.link_list.len(), 7);
}

#[test]
fn link_list_cap_both_ways() {
    let caps = Caps {
        max_links: 3,
        ..Caps::default()
    };
    let at = read_with(&links(3), &caps, None);
    assert_eq!(at.page.link_list.len(), 3);
    assert_eq!(at.page.more_links, 0);
    assert_eq!(limit_losses(&at, "links"), 0, "{:?}", at.losses);

    let over = read_with(&links(4), &caps, None);
    assert_eq!(over.page.link_list.len(), 3);
    assert_eq!(over.page.more_links, 1);
    assert_eq!(limit_losses(&over, "link list"), 1, "{:?}", over.losses);
    assert!(
        over.losses.iter().all(|l| !l.what.contains("  ")),
        "{:?}",
        over.losses
    );
    // The statistics count every link, listed or not.
    assert_eq!(over.page.link_stats.external, 4);
    assert_eq!(over.page.link_list[2].text, "l2");
}

#[test]
fn an_address_over_the_byte_cap_is_counted_not_cut_both_ways() {
    let caps = Caps {
        max_link_bytes: 40,
        ..Caps::default()
    };
    let fits = format!("https://e.example/{}", "a".repeat(40 - 18));
    assert_eq!(fits.len(), 40);
    let body = read_with(
        &format!("<p><a href=\"{fits}\">x</a> <a href=\"{fits}b\">y</a></p>"),
        &caps,
        None,
    );
    assert_eq!(body.page.link_list.len(), 1);
    assert_eq!(body.page.link_list[0].target, fits);
    assert_eq!(body.page.more_links, 1);
    assert_eq!(body.page.link_stats.external, 2);
}

#[test]
fn internal_link_cap_both_ways() {
    let caps = Caps {
        max_internal_links: 2,
        ..Caps::default()
    };
    let page = |n: usize| {
        let a: String = (0..n).map(|_| "<a href=\"#s\">x</a> ").collect();
        format!("<h1>T</h1><p>{a}</p><h2 id=s>S</h2>")
    };
    let at = read_with(&page(2), &caps, None);
    assert_eq!(limit_losses(&at, "checked"), 0, "{:?}", at.losses);
    assert!(at.page.link_list.iter().all(|l| l.anchor.is_some()));
    assert_eq!(at.page.link_stats.internal, 2);

    let over = read_with(&page(3), &caps, None);
    assert_eq!(limit_losses(&over, "checked"), 1, "{:?}", over.losses);
    assert!(
        over.losses.iter().all(|l| !l.what.contains("  ")),
        "{:?}",
        over.losses
    );
    // Counted as internal, never as broken; the unchecked one has no place.
    assert_eq!(over.page.link_stats.internal, 3);
    assert_eq!(over.page.link_stats.broken, 0);
    let with_place = over
        .page
        .link_list
        .iter()
        .filter(|l| l.anchor.is_some())
        .count();
    assert_eq!((over.page.link_list.len(), with_place), (3, 2));
}

#[test]
fn top_hosts_are_sorted_by_count_then_host() {
    let mut html = String::new();
    // z: 3, b: 2, a: 2, then c..l one each (12 hosts in all).
    for h in ["z", "z", "z", "b", "b", "a", "a"] {
        html.push_str(&format!("<p><a href=\"https://{h}.example/x\">l</a></p>"));
    }
    for h in 'c'..='l' {
        html.push_str(&format!("<p><a href=\"https://{h}.example/\">l</a></p>"));
    }
    let top = read(&html).page.link_stats.top_hosts;
    let names: Vec<&str> = top.iter().map(|(h, _)| h.as_str()).collect();
    assert_eq!(
        names,
        [
            "z.example",
            "a.example",
            "b.example",
            "c.example",
            "d.example",
            "e.example",
            "f.example",
            "g.example",
            "h.example",
            "i.example"
        ]
    );
    assert_eq!(top[0].1, 3);
    assert_eq!(top[1].1, 2);
    assert_eq!(top[9].1, 1);
}

#[test]
fn same_host_links_are_internal_and_not_a_top_host() {
    let body = read_with(
        "<p><a href=\"/x\">a</a> <a href=\"http://E.org/y\">b</a> <a href=\"https://o.org/\">c</a></p>",
        &Caps::default(),
        Some("https://e.org/p"),
    );
    let s = &body.page.link_stats;
    assert_eq!((s.internal, s.external), (2, 1));
    assert_eq!(s.top_hosts, [("o.org".to_string(), 1)]);
}

fn markdown(blocks: Vec<rezzer_model::Block>) -> String {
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
    d.body = blocks;
    let opts = rezzer_render::RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..rezzer_render::RenderOptions::default()
    };
    rezzer_render::render(&d, Completeness::Complete, &opts)
}

/// Every form of an address with login details; each has a secret the output must never hold.
const LOGIN_FORMS: [(&str, &str); 6] = [
    ("https://u:SECRET0@h0.example/x", "h0.example"),
    ("//u:SECRET1@h1.example/x", "h1.example"),
    ("\\\\u:SECRET2@h2.example/x", "h2.example"),
    ("/\\u:SECRET3@h3.example/x", "h3.example"),
    ("http:u:SECRET4@h4.example/x", "h4.example"),
    ("https:/u:SECRET5@h5.example/x", "h5.example"),
];

fn login_page() -> String {
    LOGIN_FORMS
        .iter()
        .map(|(h, _)| format!("<p><a href=\"{h}\">t</a></p>"))
        .collect()
}

fn no_secret(body: &Body) {
    let md = markdown(body.blocks.clone());
    let all = format!("{body:?}\n{md}");
    for i in 0..LOGIN_FORMS.len() {
        assert!(!all.contains(&format!("SECRET{i}")), "SECRET{i} in {all}");
    }
}

fn login_case(body: &Body) {
    no_secret(body);
    let l = &body.page.link_list;
    assert_eq!(l.len(), LOGIN_FORMS.len(), "{l:?}");
    for (entry, (_, host)) in l.iter().zip(LOGIN_FORMS) {
        assert!(entry.href.contains(host), "{entry:?}");
        assert!(entry.target.contains(host), "{entry:?}");
        assert!(
            !entry.href.contains('@') && !entry.target.contains('@'),
            "{entry:?}"
        );
    }
    let hosts: Vec<&str> = body
        .page
        .link_stats
        .top_hosts
        .iter()
        .map(|(h, _)| h.as_str())
        .collect();
    let want: Vec<&str> = LOGIN_FORMS.iter().map(|(_, h)| *h).collect();
    assert_eq!(hosts, want);
    let s = &body.page.link_stats;
    assert_eq!(s.internal + s.external, LOGIN_FORMS.len() as u64, "{s:?}");
}

#[test]
fn userinfo_is_never_stored_without_a_base() {
    let body = read(&login_page());
    login_case(&body);
    // They name hosts: external, never the same site.
    assert_eq!(body.page.link_stats.external, 6);
}

#[test]
fn userinfo_is_never_stored_with_a_base_of_another_scheme() {
    let body = read_with(
        &login_page(),
        &Caps::default(),
        Some("ftp://basey:BASEPW@e.org/d/p"),
    );
    assert!(!format!("{body:?}").contains("BASEPW"));
    no_secret(&body);
    login_case(&body);
}

#[test]
fn userinfo_is_never_stored_with_a_base_of_the_same_scheme() {
    let body = read_with(
        &login_page(),
        &Caps::default(),
        Some("https://basey:BASEPW@e.org/d/p"),
    );
    assert!(!format!("{body:?}").contains("BASEPW"));
    no_secret(&body);
}

#[test]
fn sort_key_notes_reach_the_page_facet() {
    let body = read(
        "<table summary=\"People\"><thead><tr><th>Name</th><th colspan=2>Born</th></tr></thead>\
         <tbody>\
         <tr><th>Ann</th><td data-sort-value=\"1990\">May 1990</td><td>x</td></tr>\
         <tr><th>Bob</th><td data-sort-value=\"1985\">1985</td><td>y</td></tr>\
         <tr><th>Cy</th><td data-sort-value=\"1970\">70</td><td>z</td></tr>\
         </tbody></table>",
    );
    assert_eq!(body.page.tables.len(), 1, "{:?}", body.page.tables);
    let t = &body.page.tables[0];
    assert!(t.header_column);
    // The key `1985` equals its cell text, so only two cells differ.
    assert_eq!(t.sort_keys, [("Born".to_string(), 2)]);
    assert_eq!(t.description.as_deref(), Some("People"));
}

#[test]
fn a_sort_key_column_with_a_row_span_in_the_header_is_named_by_number() {
    let body = read(
        "<table><thead><tr><th rowspan=2>A</th><th>B</th></tr><tr><th>C</th></tr></thead>\
         <tbody><tr><td>1</td><td data-sort-value=\"9\">8</td></tr></tbody></table>",
    );
    assert_eq!(body.page.tables[0].sort_keys, [("column 2".to_string(), 1)]);
}

#[test]
fn a_table_with_no_facts_has_no_note() {
    let body = read("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>");
    assert!(body.page.tables.is_empty(), "{:?}", body.page.tables);
}

#[test]
fn a_linked_table_note_carries_the_table_anchor() {
    let body = read(
        "<p><a href=\"#t\">t</a></p><table id=t><tr><th>H</th><td>1</td></tr>\
         <tr><th>I</th><td>2</td></tr></table>",
    );
    let t = &body.page.tables[0];
    assert!(t.header_column);
    assert_eq!(t.anchor, Some(Anchor("id:t".into())));
}

#[test]
fn caption_and_summary_links_are_named_as_unchecked() {
    let body = read(
        "<h1>T</h1><table><caption><a href=\"#nope\">c</a></caption><tr><th>a</th></tr></table>\
         <details><summary><a href=\"#zz\">s</a></summary><p>b</p></details>\
         <h2 id=s>S</h2>",
    );
    let named: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("captions and summaries"))
        .collect();
    assert_eq!(named.len(), 1, "{:?}", body.losses);
    assert!(
        named[0].what.starts_with("2 in-page links"),
        "{}",
        named[0].what
    );
    assert!(body.page.link_list.iter().all(|l| l.anchor.is_none()));
    assert_eq!(body.page.link_stats.internal, 2);
}

#[test]
fn a_caption_link_never_gets_a_place_from_a_body_link() {
    let body = read(
        "<h1>T</h1><table><caption><a href=\"#s\">c</a></caption><tr><th>a</th></tr></table>\
         <p><a href=\"#s\">x</a></p><h2 id=s>S</h2>",
    );
    let l = &body.page.link_list;
    assert_eq!(l.len(), 2);
    assert_eq!((l[0].text.as_str(), l[0].anchor.is_none()), ("c", true));
    assert!(l[1].anchor.is_some());
}

#[test]
fn by_scheme_is_sorted_by_name() {
    let body = read(
        "<p><a href=\"tel:1\">a</a> <a href=\"tel:2\">b</a> <a href=\"ftp://f.example/\">c</a> \
         <a href=\"https://x.example/1\">d</a> <a href=\"https://x.example/2\">e</a> \
         <a href=\"https://x.example/3\">f</a></p>",
    );
    assert_eq!(
        body.page.link_stats.by_scheme,
        [
            ("ftp".to_string(), 1),
            ("https".to_string(), 3),
            ("tel".to_string(), 2)
        ]
    );
}

#[test]
fn a_noted_table_names_its_ordinal_as_an_anchor() {
    let plain = "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>";
    let keyed = "<table><tr><th>H</th><th>V</th></tr>\
                 <tr><td>a</td><td data-sort-value=\"2\">1</td></tr></table>";
    let body = read(&format!("{plain}{plain}{keyed}"));
    assert_eq!(body.page.tables.len(), 1);
    assert_eq!(body.page.tables[0].anchor, Some(Anchor("table:3".into())));
    let anchors: Vec<_> = body
        .blocks
        .iter()
        .filter_map(|b| match b {
            rezzer_model::Block::Table { anchor, .. } => Some(anchor.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(anchors, [None, None, Some(Anchor("table:3".into()))]);
    let pre = rezzer_html::read_body(
        &BodyInput {
            anchor_prefix: "m2/",
            ..BodyInput {
                bytes: format!("{plain}{keyed}").as_bytes(),
                name: "p.html",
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
                caps: &Caps::default(),
            }
        },
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    );
    assert_eq!(pre.page.tables[0].anchor, Some(Anchor("table:m2/2".into())));
}

fn scheme_links(n: usize) -> String {
    (0..n)
        .map(|i| format!("<p><a href=\"sch{i}:x\">l</a></p>"))
        .collect()
}

#[test]
fn schemes_are_capped_both_ways() {
    let at = read(&scheme_links(32)).page.link_stats.by_scheme;
    assert_eq!(at.len(), 32, "{at:?}");
    assert!(at.iter().all(|(s, _)| s != "other schemes"));
    let over = read(&scheme_links(34)).page.link_stats.by_scheme;
    assert_eq!(over.len(), 33, "{over:?}");
    assert_eq!(over.last().unwrap(), &("other schemes".to_string(), 2));
}

#[test]
fn a_scheme_over_the_byte_cap_counts_as_other_both_ways() {
    let page = |n: usize| format!("<p><a href=\"{}:x\">l</a></p>", "a".repeat(n));
    let at = read(&page(40)).page.link_stats.by_scheme;
    assert_eq!(at, [("a".repeat(40), 1)]);
    let over = read(&page(41)).page.link_stats.by_scheme;
    assert_eq!(over, [("other schemes".to_string(), 1)]);
}

const FREE_FORMS: [(&str, &str); 5] = [
    ("//c1.example/x", "c1.example"),
    ("\\\\c2.example/x", "c2.example"),
    ("/\\c3.example/x", "c3.example"),
    ("http:c4.example/x", "c4.example"),
    ("https:/c5.example/x", "c5.example"),
];

#[test]
fn login_free_authority_forms_are_external_with_their_host() {
    let page: String = FREE_FORMS
        .iter()
        .map(|(h, _)| format!("<p><a href=\"{h}\">t</a></p>"))
        .collect();
    for base in [None, Some("ftp://e.org/d/p")] {
        let body = read_with(&page, &Caps::default(), base);
        let s = &body.page.link_stats;
        assert_eq!((s.internal, s.external), (0, 5), "{base:?} {s:?}");
        let hosts: Vec<&str> = s.top_hosts.iter().map(|(h, _)| h.as_str()).collect();
        let want: Vec<&str> = FREE_FORMS.iter().map(|(_, h)| *h).collect();
        assert_eq!(hosts, want, "{base:?}");
        for (l, (_, host)) in body.page.link_list.iter().zip(FREE_FORMS) {
            assert!(l.target.contains(host), "{base:?} {l:?}");
        }
    }
}

#[test]
fn a_special_scheme_of_the_base_without_slashes_is_a_path() {
    for (base, forms) in [
        (
            "https://e.org/d/p",
            [
                "https:/u:SECRET0@h.example/x",
                "HtTpS:u:SECRET1@h5.example/x",
            ],
        ),
        (
            "http://e.org/d/p",
            [
                "HTTP:/u:SECRET0@h4.example/x",
                "http:u:SECRET1@h6.example/x",
            ],
        ),
    ] {
        let page: String = forms
            .iter()
            .map(|h| format!("<p><a href=\"{h}\">t</a></p>"))
            .collect();
        let body = read_with(&page, &Caps::default(), Some(base));
        let all = format!("{body:?}\n{}", markdown(body.blocks.clone()));
        assert!(!all.contains("SECRET"), "{all}");
        // No target is stored: no list entry, no host, text kept, one Info loss.
        assert!(body.page.link_list.is_empty(), "{:?}", body.page.link_list);
        let s = &body.page.link_stats;
        assert_eq!((s.internal, s.external), (2, 0), "{s:?}");
        assert!(s.top_hosts.is_empty());
        let loss: Vec<_> = body
            .losses
            .iter()
            .filter(|l| l.what.contains("login details in their path"))
            .collect();
        assert_eq!(loss.len(), 1, "{:?}", body.losses);
        assert_eq!(
            loss[0].what,
            "2 links held login details in their path; their targets were not stored"
        );
        assert_eq!(loss[0].severity, Severity::Info);
    }
}

#[test]
fn a_login_free_same_scheme_form_is_a_path_on_the_base_host() {
    let body = read_with(
        "<p><a href=\"https:/h2.example/x\">t</a></p>",
        &Caps::default(),
        Some("https://e.org/d/p"),
    );
    let s = &body.page.link_stats;
    assert_eq!((s.internal, s.external), (1, 0));
    assert_eq!(body.page.link_list[0].target, "https://e.org/h2.example/x");
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn a_caption_link_does_not_use_up_the_check_cap() {
    let caps = Caps {
        max_internal_links: 2,
        ..Caps::default()
    };
    let body = read_with(
        "<h1>T</h1><table><caption><a href=\"#s\">c</a></caption><tr><th>a</th></tr></table>\
         <p><a href=\"#s\">x</a> <a href=\"#s\">y</a></p><h2 id=s>S</h2>",
        &caps,
        None,
    );
    let l = &body.page.link_list;
    assert_eq!(l.len(), 3);
    assert!(l[0].anchor.is_none());
    assert!(l[1].anchor.is_some() && l[2].anchor.is_some());
    assert_eq!(limit_losses(&body, "checked"), 0, "{:?}", body.losses);
}

fn quote_cites(blocks: &[rezzer_model::Block]) -> Vec<Option<String>> {
    blocks
        .iter()
        .filter_map(|b| match b {
            rezzer_model::Block::Quote { cite, .. } => Some(cite.clone()),
            _ => None,
        })
        .collect()
}

fn loss_with(body: &Body, word: &str) -> Vec<String> {
    body.losses
        .iter()
        .filter(|l| l.what.contains(word))
        .map(|l| l.what.clone())
        .collect()
}

#[test]
fn a_cite_with_login_text_in_its_path_is_not_stored() {
    for (base, forms) in [
        (
            "https://e.org/d/p",
            ["https:/u:SECRET@h.example/x", "HTTPS:u:SECRET@h.example/x"],
        ),
        (
            "http://e.org/d/p",
            ["http:/u:SECRET@h.example/x", "HTTP:u:SECRET@h.example/x"],
        ),
    ] {
        let page: String = forms
            .iter()
            .map(|c| format!("<blockquote cite=\"{c}\"><p>q</p></blockquote>"))
            .collect();
        let body = read_with(&page, &Caps::default(), Some(base));
        assert_eq!(quote_cites(&body.blocks), [None, None]);
        let all = format!("{body:?}\n{}", markdown(body.blocks.clone()));
        assert!(!all.contains("SECRET"), "{all}");
        assert_eq!(
            loss_with(&body, "cites"),
            [
                "2 quote cites held login details in their path or named an invalid host; they were not stored"
            ]
        );
    }
}

#[test]
fn a_base_with_login_text_in_its_path_is_not_used() {
    for (base, form) in [
        ("https://e.org/d/p", "https:/u:SECRET@h.example/"),
        ("https://e.org/d/p", "https:u:SECRET@h.example/"),
        ("http://e.org/d/p", "http:/u:SECRET@h.example/"),
    ] {
        let page = format!("<head><base href=\"{form}\"></head><body><a href=\"x\">a</a></body>");
        let body = read_with(&page, &Caps::default(), Some(base));
        let all = format!("{body:?}\n{}", markdown(body.blocks.clone()));
        assert!(!all.contains("SECRET"), "{all}");
        assert_eq!(body.page.base.as_deref(), Some(base));
        assert_eq!(
            body.page.link_list[0].target,
            format!("{}x", base.strip_suffix('p').unwrap())
        );
        assert_eq!(
            loss_with(&body, "base address"),
            [
                "the base address held login details in its path or named an invalid host; it was not used"
            ]
        );
    }
}

#[test]
fn the_stored_href_is_the_authors_text() {
    let body = read_with(
        "<p><a href=\"https:/y\">t</a></p>",
        &Caps::default(),
        Some("https://e.org/d/p"),
    );
    let l = &body.page.link_list[0];
    assert_eq!(
        (l.href.as_str(), l.target.as_str()),
        ("https:/y", "https://e.org/y")
    );
}

#[test]
fn a_host_that_is_not_one_gives_no_target_both_ways() {
    let bad = read("<p><a href=\"https: /u:SECRET@n6.example/x\">t</a></p>");
    assert!(bad.page.link_list.is_empty(), "{:?}", bad.page.link_list);
    let s = &bad.page.link_stats;
    assert_eq!((s.internal, s.external), (0, 0));
    assert!(s.top_hosts.is_empty());
    assert!(!format!("{bad:?}").contains("SECRET"));
    assert_eq!(
        loss_with(&bad, "invalid host"),
        [
            "1 link names an invalid host; its target was not stored, it is left out of the \
          link list and the link statistics"
        ]
    );
    let good = read("<p><a href=\"https:/h\">t</a></p>");
    assert_eq!(good.page.link_stats.top_hosts, [("h".to_string(), 1)]);
    assert!(loss_with(&good, "invalid host").is_empty());
}

#[test]
fn a_base_without_slashes_is_read_as_an_authority() {
    let body = read(
        "<head><base href=\"https:u:SECRET@h/\"></head><body><a href=\"https:/y\">t</a></body>",
    );
    let all = format!("{body:?}");
    assert!(!all.contains("SECRET"), "{all}");
    assert_eq!(body.page.base.as_deref(), Some("https://h/"));
    assert_eq!(body.page.link_list[0].target, "https://h/y");
    assert_eq!(
        (body.page.link_stats.internal, body.page.link_stats.external),
        (1, 0)
    );
}

fn in_page_page(head: &str) -> String {
    format!(
        "<head>{head}</head><body><p><a href=\"#s\">s</a> <a href=\"#nope\">n</a></p>\
         <h2 id=s>S</h2></body>"
    )
}

fn assert_in_page(body: &Body, target: &str) {
    let all = format!("{body:?}");
    assert!(!all.contains("SECRET"), "{all}");
    let l = &body.page.link_list;
    assert_eq!(l.len(), 2, "{l:?}");
    assert_eq!(l[0].target, target);
    assert_eq!(l[0].anchor, Some(Anchor("h:s".into())));
    let s = &body.page.link_stats;
    assert_eq!((s.internal, s.external, s.broken), (2, 0, 1), "{s:?}");
    assert_eq!(
        loss_with(body, "that does not exist"),
        ["1 in-page link points at an anchor that does not exist, first: #nope"]
    );
}

#[test]
fn an_authority_less_base_keeps_in_page_links_in_the_page() {
    for (head, target) in [
        ("<base href=\"https:h/d/p\">", "https://h/d/p#s"),
        ("<base href=\"https:u:SECRET@h/d/p\">", "https://h/d/p#s"),
        // The scheme keeps its case; the host is lowercased and the dot segment goes.
        ("<base href=\"HTTPS:/H/d/./p\">", "HTTPS://h/d/p#s"),
    ] {
        let body = read(&in_page_page(head));
        assert_in_page(&body, target);
    }
    let body = read_with(&in_page_page(""), &Caps::default(), Some("https:e.org/d/p"));
    assert_in_page(&body, "https://e.org/d/p#s");
}

fn read_limited(html: &str, base: Option<&str>, limits: Limits) -> Body {
    let caps = Caps::default();
    let input = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps: &caps,
    };
    read_body(&input, &mut BodyState::default(), &Budget::new(limits))
}

#[test]
fn an_input_base_with_login_text_or_a_bad_host_is_not_used() {
    let page = "<p><a href=\"x\">a</a> <a href=\"#s\">b</a></p><h2 id=s>S</h2>";
    for ib in ["https: /u:SECRET@h/", "http://u:SECRET@/x"] {
        let body = read_with(page, &Caps::default(), Some(ib));
        let all = format!("{body:?}\n{}", markdown(body.blocks.clone()));
        assert!(!all.contains("SECRET"), "{all}");
        assert_eq!(body.page.base, None, "{ib}");
        assert_eq!(body.page.link_list[0].target, "x", "{ib}");
        assert_eq!(
            loss_with(&body, "input base"),
            [
                "the input base address held login details in its path or named an invalid host; it was not used"
            ],
            "{ib}"
        );
        // A page over the markup limit is not read, and its base is still guarded.
        let big = read_limited(
            page,
            Some(ib),
            Limits {
                max_markup_bytes: 1,
                ..Limits::default()
            },
        );
        assert!(!format!("{big:?}").contains("SECRET"), "{big:?}");
        assert_eq!(big.page.base, None);
    }
}

fn base_page(base: &str) -> String {
    format!("<head><base href=\"{base}\"></head><body><p><a href=\"x\">t</a></p></body>")
}

#[test]
fn a_base_longer_than_the_link_cap_is_not_used_both_ways() {
    let caps = Caps {
        max_link_bytes: 64,
        ..Caps::default()
    };
    let at = |n: usize| format!("https://h/{}", "a".repeat(n - 10));
    let ok = read_with(&base_page(&at(64)), &caps, None);
    assert_eq!(ok.page.base.as_deref(), Some(at(64).as_str()));
    assert_eq!(ok.page.link_list[0].target, "https://h/x");
    assert!(loss_with(&ok, "base address").is_empty(), "{:?}", ok.losses);
    let long = read_with(&base_page(&at(65)), &caps, None);
    assert_eq!(long.page.base, None);
    // The relative link's target is not known: it is not stored.
    assert!(long.page.link_list.is_empty(), "{:?}", long.page.link_list);
    assert!(!format!("{:?}", long.blocks).contains("target"));
    let what = loss_with(&long, "base address");
    assert_eq!(
        what,
        [
            "the base address is longer than the limit of 64 bytes; it was not used",
            "1 link and 0 quote cites are relative to a base address that was not used; their \
             targets are not known and were not stored, the links are left out of the link list \
             and the link statistics"
        ]
    );
    assert_eq!(limit_losses(&long, "base address"), 2);
    // The input base has the same cap.
    let ok = read_with("<p><a href=\"x\">t</a></p>", &caps, Some(&at(64)));
    assert_eq!(ok.page.base.as_deref(), Some(at(64).as_str()));
    let long = read_with("<p><a href=\"x\">t</a></p>", &caps, Some(&at(65)));
    assert_eq!(long.page.base, None);
    assert_eq!(
        loss_with(&long, "input base"),
        ["the input base address is longer than the limit of 64 bytes; it was not used"]
    );
}

fn steps_of(html: &str) -> u64 {
    steps_with(html, &Caps::default())
}

fn steps_with(html: &str, caps: &Caps) -> u64 {
    let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let _ = read_with(html, caps, None);
    htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0) - before
}

#[test]
fn links_on_a_long_base_cost_their_own_length() {
    let links =
        "<p><a href=\"x\">t</a> <a href=\"#s\">u</a> <a href=\"?q#s\">v</a></p>".repeat(400);
    let path = "a".repeat(64_000);
    let long =
        format!("<head><base href=\"https://h/{path}\"></head><body>{links}<h2 id=s>S</h2></body>");
    // The same page with a short base and the long text in a comment: the same bytes to parse.
    let short = format!(
        "<head><base href=\"https://h/\"><!--{path}--></head><body>{links}<h2 id=s>S</h2></body>"
    );
    let (with_long, with_short) = (steps_of(&long), steps_of(&short));
    // Reading the long base once costs a few dozen passes over it at most (resolving, guarding
    // and reading it as a base); one pass per link would cost 1,200 times its length.
    let extra = with_long.saturating_sub(with_short);
    assert!(
        extra < 32 * path.len() as u64,
        "{extra} ({with_long} - {with_short})"
    );
}

#[test]
fn links_on_a_long_base_in_use_do_not_read_it_again() {
    // The cap is raised so the base is used; these links and cites do not copy it.
    let caps = Caps {
        max_link_bytes: 1 << 20,
        ..Caps::default()
    };
    let links: String = (0..400)
        .map(|i| {
            format!(
                "<p><a href=\"https://o/{i}\">t</a> <a href=\"//o/{i}\">u</a></p>\
                 <blockquote cite=\"//o/x\"><p>q</p></blockquote>"
            )
        })
        .collect();
    let path = "a".repeat(64_000);
    let long = format!("<head><base href=\"https://h/{path}\"></head><body>{links}</body>");
    let short = format!("<head><base href=\"https://h/\"><!--{path}--></head><body>{links}</body>");
    let (with_long, with_short) = (steps_with(&long, &caps), steps_with(&short, &caps));
    let body = read_with(&long, &caps, None);
    assert_eq!(
        body.page.base.as_deref(),
        Some(format!("https://h/{path}").as_str())
    );
    assert_eq!(body.page.link_list.len(), 800);
    // One reading of the base for the page; one per link or cite would be 1,200 of them.
    let extra = with_long.saturating_sub(with_short);
    assert!(
        extra < 32 * path.len() as u64,
        "{extra} ({with_long} - {with_short})"
    );
}

#[test]
fn a_base_dropped_for_its_length_leaves_relative_targets_unknown() {
    // A browser goes to the long base's host; Rezzer cannot keep that base, and the input base
    // is not the page's base, so relative addresses get no target.
    let long = format!("https://other.example/{}/", "a".repeat(9000));
    let page = format!(
        "<head><base href=\"{long}\"></head><body><p><a href=\"x\">a</a> \
         <a href=\"#s\">b</a> <a href=\"?q\">c</a> <a href=\"https:y\">d</a> \
         <a href=\"//o.example/z\">e</a> <a href=\"https://abs.example/z\">f</a></p>\
         <blockquote cite=\"c\"><p>q</p></blockquote>\
         <blockquote cite=\"ftp://abs.example/c\"><p>r</p></blockquote><h2 id=s>S</h2></body>"
    );
    let input = Some("https://e.org/d/p");
    let body = read_with(&page, &Caps::default(), input);
    assert_eq!(body.page.base, None);
    let list: Vec<&str> = body
        .page
        .link_list
        .iter()
        .map(|l| l.target.as_str())
        .collect();
    assert_eq!(list, ["https://abs.example/z"]);
    assert_eq!(
        quote_cites(&body.blocks),
        [None, Some("ftp://abs.example/c".to_string())]
    );
    let blocks = format!("{:?}", body.blocks);
    assert!(!blocks.contains("e.org"), "{blocks}");
    assert!(!blocks.contains("other.example"), "{blocks}");
    assert!(!blocks.contains("internal: true"), "{blocks}");
    for w in ["\"a\"", "\"b\"", "\"c\"", "\"d\"", "\"e\""] {
        assert!(blocks.contains(w), "{w} {blocks}");
    }
    assert_eq!(
        loss_with(&body, "relative to a base"),
        [
            "5 links and 1 quote cite are relative to a base address that was not used; their \
          targets are not known and were not stored, the links are left out of the link list \
          and the link statistics"
        ]
    );
    assert_eq!(limit_losses(&body, "relative to a base"), 1);
    // The id the dropped link pointed at gets no anchor, and no link is broken.
    assert_eq!(body.page.link_stats.broken, 0);
    // With the cap above the base, the base is used: the targets name its host.
    let caps = Caps {
        max_link_bytes: long.len() + 16,
        ..Caps::default()
    };
    let used = read_with(&page, &caps, input);
    assert_eq!(used.page.base.as_deref(), Some(long.as_str()));
    assert_eq!(used.page.link_list[0].target, format!("{long}x"));
    assert!(loss_with(&used, "relative to a base").is_empty());
    assert!(
        loss_with(&used, "base address").is_empty(),
        "{:?}",
        used.losses
    );
}

#[test]
fn an_authority_of_dots_has_no_target_and_keeps_no_login_text() {
    let forms = [
        "https:/./u:PW@k/x",
        "https:/../u:PW@k/x",
        "http:\\.\\u:PW@k\\x",
    ];
    let links: String = forms
        .iter()
        .map(|f| format!("<p><a href=\"{f}\">t</a></p>"))
        .collect();
    let cites: String = forms
        .iter()
        .map(|f| format!("<blockquote cite=\"{f}\"><p>q</p></blockquote>"))
        .collect();
    for base in [None, Some("ftp://e.org/d/p"), Some("foo://e.org/d/p")] {
        let body = read_with(&format!("{links}{cites}"), &Caps::default(), base);
        assert!(
            body.page.link_list.is_empty(),
            "{base:?} {:?}",
            body.page.link_list
        );
        assert_eq!(quote_cites(&body.blocks), [None, None, None], "{base:?}");
        let all = format!("{body:?}\n{}", markdown(body.blocks.clone()));
        assert!(!all.contains("PW"), "{base:?} {all}");
        assert!(!all.contains("//k"), "{base:?} {all}");
        assert_eq!(
            loss_with(&body, "invalid host"),
            [
                "3 links name an invalid host; their targets were not stored, they are left out \
                 of the link list and the link statistics",
                "3 quote cites held login details in their path or named an invalid host; they \
                 were not stored"
            ],
            "{base:?}"
        );
    }
}

#[test]
fn an_input_base_dropped_for_its_length_leaves_relative_targets_unknown() {
    // The input base is the page's address; cut for its length, it is not known, as a
    // `base href` cut for its length: relative addresses get no target, none stays as written.
    let long = format!("https://other.example/{}/", "a".repeat(9000));
    let links = "<p><a href=\"x\">a</a> <a href=\"#s\">b</a> <a href=\"https:y\">c</a> \
                 <a href=\"https://abs.example/z\">d</a></p>\
                 <blockquote cite=\"c\"><p>q</p></blockquote><h2 id=s>S</h2>";
    let want = "3 links and 1 quote cite are relative to a base address that was not used; \
                their targets are not known and were not stored, the links are left out of the \
                link list and the link statistics";
    // No `base href`, and a `base href` that needs a base itself (`https:rel/` is a path on
    // an https base): the base stays unknown.
    for head in ["", "<base href=\"/rel/\">", "<base href=\"https:rel/\">"] {
        let page = format!("<head>{head}</head><body>{links}</body>");
        let body = read_with(&page, &Caps::default(), Some(&long));
        assert_eq!(body.page.base, None, "{head}");
        let list: Vec<&str> = body
            .page
            .link_list
            .iter()
            .map(|l| l.target.as_str())
            .collect();
        assert_eq!(list, ["https://abs.example/z"], "{head}");
        assert_eq!(quote_cites(&body.blocks), [None], "{head}");
        let blocks = format!("{:?}", body.blocks);
        assert!(!blocks.contains("internal: true"), "{blocks}");
        assert!(!blocks.contains("target: \"x\""), "{blocks}");
        assert_eq!(loss_with(&body, "relative to a base"), [want], "{head}");
        assert_eq!(
            loss_with(&body, "input base"),
            ["the input base address is longer than the limit of 8192 bytes; it was not used"]
        );
        let s = &body.page.link_stats;
        assert_eq!(s.internal + s.external + 3, 4, "{s:?}");
    }
    // A `base href` that names its own address is the page's base.
    let page = format!("<head><base href=\"https://b.example/d/\"></head><body>{links}</body>");
    let body = read_with(&page, &Caps::default(), Some(&long));
    assert_eq!(body.page.base.as_deref(), Some("https://b.example/d/"));
    assert_eq!(body.page.link_list[0].target, "https://b.example/d/x");
    assert!(loss_with(&body, "relative to a base").is_empty());
    // An input base that fits is used.
    let short = read_with(links, &Caps::default(), Some("https://e.org/d/p"));
    assert_eq!(short.page.link_list[0].target, "https://e.org/d/x");
    assert!(loss_with(&short, "relative to a base").is_empty());
}

/// The links a loss leaves out of the link list and the statistics: the first number before
/// ` links` or ` link targets` in each loss that says so.
fn dropped(body: &Body) -> u64 {
    body.losses
        .iter()
        .filter(|l| {
            l.what
                .contains("left out of the link list and the link statistics")
        })
        .map(|l| {
            let words: Vec<&str> = l.what.split([' ', ';']).collect();
            let at = words
                .windows(2)
                .position(|w| w[1] == "links" || w[1] == "link")
                .expect("a count");
            words[at].parse::<u64>().expect("a number")
        })
        .sum()
}

#[test]
fn the_counts_and_the_dropped_links_add_up_to_the_links_seen() {
    let links = "<p><a href=\"x\">a</a> <a href=\"https://abs.example/z\">b</a> \
                 <a href=\"https://a b/x\">c</a> <a href=\"https://e.org/d/q\">d</a> \
                 <a href=\"https://other.example/a/long/address\">e</a></p>";
    let seen = 5;
    let check = |body: &Body, what: &str| {
        let s = &body.page.link_stats;
        let d = dropped(body);
        assert!(d > 0, "{what}: {:?}", body.losses);
        assert_eq!(
            s.internal + s.external + d,
            seen,
            "{what}: {s:?} {:?}",
            body.losses
        );
    };
    // An invalid host only.
    check(
        &read_with(links, &Caps::default(), Some("https://e.org/d/p")),
        "bad host",
    );
    // The address total: the first target fits, the rest are dropped.
    let caps = Caps {
        max_address_bytes: 20,
        ..Caps::default()
    };
    check(&read_with(links, &caps, Some("https://e.org/d/p")), "total");
    // A base that is not known.
    let long = format!("https://other.example/{}/", "a".repeat(9000));
    check(
        &read_with(links, &Caps::default(), Some(&long)),
        "unknown base",
    );
    // A target over the text size limit.
    let small = Limits {
        max_text_bytes: 24,
        ..Limits::default()
    };
    let body = read_limited(links, Some("https://e.org/d/p"), small);
    let cut = loss_with(&body, "link target is over");
    assert_eq!(
        cut,
        [
            "1 link target is over the limit of 24 bytes and was left out; the link text is \
          kept, the link is left out of the link list and the link statistics"
        ]
    );
    check(&body, "text size");
}

#[test]
fn under_an_unknown_base_an_in_page_link_names_no_id() {
    // A base too long to use: a browser uses it all the same, so `#sec` points into the page
    // at that base, which is not known. The scan of link targets skips it: `sec` gets no
    // anchor.
    let page = "<h1>T</h1><p id=sec>s</p><p><a href=\"#sec\">a</a></p>";
    let long = format!("https://other.example/{}/", "a".repeat(9000));
    let body = read_with(page, &Caps::default(), Some(&long));
    let blocks = format!("{:?}", body.blocks);
    assert!(!blocks.contains("id:sec"), "{blocks}");
    // With a known base the same link names the id.
    let body = read_with(page, &Caps::default(), Some("https://e.org/d/p"));
    let blocks = format!("{:?}", body.blocks);
    assert!(blocks.contains("id:sec"), "{blocks}");
}
