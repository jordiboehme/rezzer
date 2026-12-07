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

#[test]
fn userinfo_is_never_stored() {
    let body = read_with(
        "<p><a href=\"https://user:secret@h.example/x\">a</a> \
         <a href=\"//u2:pw2@h2.example/y\">b</a></p>",
        &Caps::default(),
        Some("https://basey:basepw@e.org/dir/p"),
    );
    let json = format!("{:?}", body.page);
    for secret in ["user:secret", "secret", "u2:pw2", "pw2", "basepw"] {
        assert!(!json.contains(secret), "{secret} in {json}");
    }
    let l = &body.page.link_list;
    assert_eq!(l[0].href, "https://h.example/x");
    assert_eq!(l[0].target, "https://h.example/x");
    assert_eq!(l[1].href, "//h2.example/y");
    assert_eq!(l[1].target, "https://h2.example/y");
    let hosts: Vec<&str> = body
        .page
        .link_stats
        .top_hosts
        .iter()
        .map(|(h, _)| h.as_str())
        .collect();
    assert_eq!(hosts, ["h.example", "h2.example"]);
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
