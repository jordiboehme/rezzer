// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The page-wide total of the addresses the body stores (link targets and quote cites):
//! `Caps::max_address_bytes`.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{LossReason, Severity};

fn read_with(html: &str, caps: &Caps) -> Body {
    let input = BodyInput {
        bytes: html.as_bytes(),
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
    };
    read_body(
        &input,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

/// The quoted values after `key` in the Debug text of the blocks, in order: every link target
/// (`target: "..."`) or quote cite (`cite: Some("...")`), in any kind of block. The addresses
/// of these tests hold no quote or backslash, so the Debug text is the address itself.
fn values(body: &Body, key: &str) -> Vec<String> {
    let text = format!("{:?}", body.blocks);
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find(key) {
        rest = &rest[i + key.len()..];
        let end = rest.find('"').expect("a closing quote");
        out.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    out
}

fn targets(body: &Body) -> Vec<String> {
    values(body, "target: \"")
}

fn cites(body: &Body) -> Vec<String> {
    values(body, "cite: Some(\"")
}

/// The bytes the body holds in addresses.
/// The bytes the stored addresses count against the total: each its length plus 40 for the
/// string that holds it.
fn held(body: &Body) -> usize {
    targets(body)
        .iter()
        .chain(cites(body).iter())
        .map(|a| a.len() + 40)
        .sum()
}

fn address_loss(body: &Body) -> Vec<String> {
    body.losses
        .iter()
        .filter(|l| l.what.contains("addresses the page stores"))
        .inspect(|l| assert_eq!((l.severity, l.why), (Severity::Info, LossReason::Limit)))
        .map(|l| l.what.clone())
        .collect()
}

/// Links and cites in every kind of block: a paragraph, a list item, a table cell, a box, a
/// nested quote; each relative, so each copies the base.
fn mixed(n: usize) -> String {
    (0..n)
        .map(|i| {
            format!(
                "<p><a href=\"p{i}\">p</a></p><ul><li><a href=\"l{i}\">l</a></li></ul>\
                 <table><tr><td><a href=\"t{i}\">t</a></td></tr></table>\
                 <aside><p><a href=\"s{i}\">s</a></p></aside>\
                 <blockquote cite=\"c{i}\"><blockquote cite=\"d{i}\"><p>q</p></blockquote>\
                 </blockquote>"
            )
        })
        .collect()
}

#[test]
fn the_address_total_holds_both_ways() {
    let html = format!(
        "<head><base href=\"https://h.example/dir/\"></head><body>{}</body>",
        mixed(3)
    );
    let whole = read_with(&html, &Caps::default());
    let (t, c) = (targets(&whole), cites(&whole));
    assert_eq!((t.len(), c.len()), (12, 6), "{t:?} {c:?}");
    assert!(address_loss(&whole).is_empty(), "{:?}", whole.losses);
    let total = held(&whole);
    // At the cap every address is kept.
    let caps = Caps {
        max_address_bytes: total,
        ..Caps::default()
    };
    let at = read_with(&html, &caps);
    assert_eq!(held(&at), total);
    assert!(address_loss(&at).is_empty(), "{:?}", at.losses);
    assert_eq!(at.page.link_list.len(), 12);
    // One byte less: the last address in page order (the inner cite of the last quote) goes,
    // its text stays.
    let caps = Caps {
        max_address_bytes: total - 1,
        ..Caps::default()
    };
    let under = read_with(&html, &caps);
    assert_eq!(targets(&under), t);
    let last = "https://h.example/dir/d2".to_string();
    assert!(c.contains(&last), "{c:?}");
    let kept: Vec<String> = c.iter().filter(|x| **x != last).cloned().collect();
    assert_eq!(cites(&under), kept);
    assert_eq!(
        address_loss(&under),
        [format!(
            "0 link targets and 1 quote cite were not stored: the addresses the page stores \
             reached the limit of {} bytes; their text is kept, the links are left out \
             of the link list and the link statistics",
            total - 1
        )]
    );
    assert_eq!(format!("{:?}", under.blocks).matches("\"q\"").count(), 3);
}

#[test]
fn past_the_total_every_later_address_is_dropped() {
    // The last link is in-page: its target `#s` is two bytes and would still fit.
    let html = format!(
        "<head><base href=\"https://h.example/dir/\"></head><body>{}\
         <p><a href=\"#s\">i</a></p><h2 id=s>S</h2></body>",
        mixed(3)
    );
    let whole = read_with(&html, &Caps::default());
    // The first paragraph's target is `https://h.example/dir/p0` (24 bytes, 64 with the
    // string cost): a total of 106 keeps it, and the next (`.../l0`, 64) passes the total. A
    // later short address (`#s`, 42) would fit the gap but does not fill it: once the total
    // is reached, every later one goes.
    assert_eq!(targets(&whole)[0], "https://h.example/dir/p0");
    let caps = Caps {
        max_address_bytes: 106,
        ..Caps::default()
    };
    let body = read_with(&html, &caps);
    assert_eq!(targets(&body), ["https://h.example/dir/p0"]);
    assert!(cites(&body).is_empty());
    assert_eq!(body.page.link_list.len(), 1);
    assert_eq!(
        address_loss(&body),
        [
            "12 link targets and 6 quote cites were not stored: the addresses the page stores \
          reached the limit of 106 bytes; their text is kept, the links are left out of the link \
          list and the link statistics"
        ]
    );
    // Every link keeps its text.
    let text = format!("{:?}", body.blocks);
    for w in ["\"p\"", "\"l\"", "\"t\"", "\"s\""] {
        assert_eq!(text.matches(w).count(), 3, "{w} {text}");
    }
}

#[test]
fn a_long_base_cannot_make_the_body_hold_more_than_the_total() {
    // The reviewer's shapes, scaled down: a base just under the link cap and many relative
    // links and cites, each of which copies the base.
    let cap = 64 << 10;
    let caps = Caps {
        max_address_bytes: cap,
        ..Caps::default()
    };
    let base = format!("https://h/{}/", "a".repeat(8 * 1024 - 20));
    let n = 200;
    let links = "<p><a href=x>t</a></p>".repeat(n);
    let quotes = "<blockquote cite=x>q</blockquote>".repeat(n);
    for (body_html, links_in, cites_in) in [(&links, n, 0), (&quotes, 0, n)] {
        let html = format!("<head><base href=\"{base}\"></head><body>{body_html}</body>");
        let body = read_with(&html, &caps);
        let (t, c) = (targets(&body).len(), cites(&body).len());
        assert!(held(&body) <= cap, "{}", held(&body));
        assert!(t + c > 0 && t + c < n, "{t} {c}");
        // What the link list keeps is bounded by the links the body keeps.
        assert_eq!(body.page.link_list.len(), t);
        let list: usize = body
            .page
            .link_list
            .iter()
            .map(|l| l.href.len() + l.target.len())
            .sum();
        assert!(list <= cap + t, "{list}");
        assert_eq!(
            address_loss(&body),
            [format!(
                "{} link targets and {} quote cites were not stored: the addresses the page \
                 stores reached the limit of {cap} bytes; their text is kept, the links are left \
                 out of the link list and the link statistics",
                links_in - t,
                cites_in - c
            )]
        );
    }
}

#[test]
fn caption_links_do_not_use_up_the_total() {
    // A caption becomes plain text: its links hold no address, so they are not counted.
    let caps = Caps {
        max_address_bytes: 64,
        ..Caps::default()
    };
    let captions = "<table><caption><a href=\"https://c.example/long/address\">c</a></caption>\
                    <tr><td>1</td></tr></table>"
        .repeat(20);
    let html = format!("{captions}<p><a href=\"https://e.example/x\">t</a></p>");
    let body = read_with(&html, &caps);
    assert_eq!(targets(&body), ["https://e.example/x"]);
    assert!(address_loss(&body).is_empty(), "{:?}", body.losses);
}

/// The bytes the link list holds in addresses: each entry's target plus 40 for its string.
fn list_held(body: &Body) -> usize {
    body.page
        .link_list
        .iter()
        .map(|l| l.target.len() + 40)
        .sum()
}

fn list_loss(body: &Body) -> Vec<String> {
    body.losses
        .iter()
        .filter(|l| l.what.contains("the link list stores"))
        .inspect(|l| assert_eq!((l.severity, l.why), (Severity::Info, LossReason::Limit)))
        .map(|l| l.what.clone())
        .collect()
}

#[test]
fn the_link_list_holds_no_more_addresses_than_the_total() {
    // Two shapes whose body keeps a short target or none, while the list entry would copy
    // the base: in-page links (`#xN`, the entry holds the page address and the fragment) and
    // relative links in a summary (plain text in the body, a full address in the list).
    let cap = 64 << 10;
    let caps = Caps {
        max_address_bytes: cap,
        ..Caps::default()
    };
    let base = format!("https://h/{}/", "a".repeat(8 * 1024 - 20));
    for n in [200, 800] {
        let in_page = (0..n)
            .map(|i| format!("<p><a href=\"#x{i}\">t</a></p>"))
            .collect::<String>();
        let summaries = (0..n)
            .map(|i| format!("<details><summary><a href=\"p{i}\">s</a></summary>d</details>"))
            .collect::<String>();
        for body_html in [in_page, summaries] {
            let html = format!("<head><base href=\"{base}\"></head><body>{body_html}</body>");
            let body = read_with(&html, &caps);
            assert!(list_held(&body) <= cap, "{n}: {}", list_held(&body));
            let listed = body.page.link_list.len();
            assert!(listed > 0 && listed < n, "{n}: {listed}");
            // The written addresses are short: they hold no copy of the base.
            assert!(body.page.link_list.iter().all(|l| l.href.len() < 8));
            assert_eq!(body.page.more_links, (n - listed) as u64);
            assert_eq!(list_loss(&body).len(), 1, "{:?}", body.losses);
        }
    }
}

#[test]
fn the_link_list_total_holds_both_ways() {
    let html = "<head><base href=\"https://h.example/dir/\"></head><body>\
                <p><a href=\"#a\">a</a> <a href=\"#b\">b</a> <a href=\"c\">c</a></p>\
                <h2 id=a>A</h2><h2 id=b>B</h2></body>";
    let whole = read_with(html, &Caps::default());
    assert_eq!(whole.page.link_list.len(), 3);
    let total = list_held(&whole);
    // The body holds `#a`, `#b` and the full third address: less than the list.
    assert!(held(&whole) < total, "{} {total}", held(&whole));
    let at = read_with(
        html,
        &Caps {
            max_address_bytes: total,
            ..Caps::default()
        },
    );
    assert_eq!(at.page.link_list.len(), 3);
    assert!(list_loss(&at).is_empty(), "{:?}", at.losses);
    let under = read_with(
        html,
        &Caps {
            max_address_bytes: total - 1,
            ..Caps::default()
        },
    );
    assert_eq!(under.page.link_list.len(), 2);
    assert_eq!(under.page.more_links, 1);
    // The body keeps every link: only the list entry goes.
    assert_eq!(targets(&under), targets(&whole));
    assert_eq!(
        list_loss(&under),
        [format!(
            "1 link is not in the link list: the addresses the link list stores reached the \
             limit of {} bytes; the link statistics count it",
            total - 1
        )]
    );
}
