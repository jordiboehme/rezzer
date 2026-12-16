// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The facts of a page's head (spec 6.1): title, languages, meta pairs, Open Graph, Twitter,
//! refresh, head links, RDFa marks, the withheld secrets and the caps on them.

use htmlparts::{Caps, Head, HeadLinkRaw, Tree, head, parse_page, work_steps};

fn tree(html: &str) -> Tree {
    parse_page(html, false, &Caps::default(), &mut || true)
        .0
        .tree
}

fn read(html: &str) -> Head {
    head(&tree(html), &Caps::default())
}

fn read_caps(html: &str, caps: &Caps) -> Head {
    head(&tree(html), caps)
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_string(), b.to_string())
}

#[test]
fn title_languages_and_base_target() {
    let h = read(
        "<html lang=\" de \" xml:lang=\"fr\"><head><title>  A\n  page </title>\
         <base target=\"_blank\"><meta http-equiv=\"Content-Language\" content=\" nl , en,\">\
         <meta http-equiv=\"content-language\" content=\"it\"></head><body></body></html>",
    );
    assert_eq!(h.title.as_deref(), Some("A page"));
    assert_eq!(h.lang.as_deref(), Some("de"));
    assert_eq!(h.xml_lang.as_deref(), Some("fr"));
    assert_eq!(h.content_language, vec!["nl".to_string(), "en".to_string()]);
    assert_eq!(h.base_target.as_deref(), Some("_blank"));
    // Content-Language is a page fact in the meta list as well.
    assert_eq!(h.meta[0], pair("Content-Language", "nl , en,"));
}

#[test]
fn a_title_outside_head_or_in_noframes_is_no_title() {
    assert_eq!(
        read("<html><head></head><body><div><title>Raw</title></div></body></html>").title,
        None
    );
    let fs = read(
        "<html><frameset><frame src=\"a.html\"></frameset><noframes><head><title>NF</title>\
         <meta property=\"og:title\" content=\"NF og\"><meta name=\"author\" content=\"NF\">\
         <link rel=\"license\" href=\"/l\"></head><p>x</p></noframes></html>",
    );
    assert_eq!(fs.title, None);
    assert!(fs.open_graph.is_empty(), "{:?}", fs.open_graph);
    assert!(fs.meta.is_empty(), "{:?}", fs.meta);
    assert!(fs.links.is_empty(), "{:?}", fs.links);
}

#[test]
fn meta_pairs_are_routed_by_name_and_property() {
    let h = read(
        "<head><meta charset=\"utf-8\"><meta name=\"description\" content=\" A   d \">\
         <meta property=\"og:title\" content=\"OG\"><meta name=\"og:url\" content=\"https://e.org/\">\
         <meta property=\"article:published_time\" content=\"2026-10-01\">\
         <meta name=\"twitter:card\" content=\"summary\"><meta property=\"twitter:site\" content=\"@e\">\
         <meta property=\"fb:app_id\" content=\"1\"><meta itemprop=\"name\" content=\"m\">\
         <meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\"><meta name=\"generator\">\
         </head><body><meta property=\"position\" content=\"1\"></body>",
    );
    assert_eq!(
        h.meta,
        vec![
            pair("description", "A d"),
            pair("X-UA-Compatible", "IE=edge"),
        ]
    );
    assert_eq!(
        h.open_graph,
        vec![
            pair("og:title", "OG"),
            pair("og:url", "https://e.org/"),
            pair("article:published_time", "2026-10-01"),
        ]
    );
    assert_eq!(
        h.twitter,
        vec![pair("twitter:card", "summary"), pair("twitter:site", "@e")]
    );
}

#[test]
fn addresses_in_values_lose_their_login_and_scripts() {
    let h = read(
        "<head><meta property=\"og:url\" content=\"https://u:pw@e.org/p\">\
         <meta property=\"og:image\" content=\"javascript:alert(1)\">\
         <meta name=\"description\" content=\"JavaScript: the good parts\"></head>",
    );
    assert_eq!(
        h.open_graph,
        vec![
            pair("og:url", "https://e.org/p"),
            pair("og:image", "javascript:")
        ]
    );
    // Text with a space is no address: kept as written.
    assert_eq!(
        h.meta,
        vec![pair("description", "JavaScript: the good parts")]
    );
}

#[test]
fn refresh_is_read() {
    let r = |content: &str| {
        read(&format!(
            "<head><meta http-equiv=\"Refresh\" content=\"{content}\"></head>"
        ))
        .refresh
    };
    assert_eq!(
        r("5; url=https://e.org/next"),
        Some((5, Some("https://e.org/next".into())))
    );
    assert_eq!(r("0;URL='next.html'"), Some((0, Some("next.html".into()))));
    assert_eq!(r("3"), Some((3, None)));
    assert_eq!(r("10, next.html"), Some((10, Some("next.html".into()))));
    assert_eq!(
        r("2.5; url = 'a b.html' x"),
        Some((2, Some("a b.html".into())))
    );
    assert_eq!(r("99999999999; url=x"), Some((u32::MAX, Some("x".into()))));
    // Not a refresh a browser follows.
    assert_eq!(r("soon"), None);
    assert_eq!(r("5x; url=y"), None);
    assert_eq!(r(""), None);
    // The first one counts; the refresh is not a meta pair.
    let h = read(
        "<head><meta http-equiv=\"refresh\" content=\"1; url=a\">\
         <meta http-equiv=\"refresh\" content=\"2; url=b\"></head>",
    );
    assert_eq!(h.refresh, Some((1, Some("a".into()))));
    assert!(h.meta.is_empty(), "{:?}", h.meta);
}

#[test]
fn head_links_are_listed_counted_or_left_to_the_style_sheets() {
    let h = read(
        "<head><link rel=\"stylesheet\" href=\"s.css\"><link rel=\"alternate stylesheet\" href=\"t.css\">\
         <link rel=\"shortcut icon\" href=\"f.png\"><link rel=\"preconnect\" href=\"https://cdn\">\
         <link rel=\"dns-prefetch\" href=\"//x\"><link rel=\"modulepreload\" href=\"m.js\">\
         <link rel=\"preload\" href=\"p.woff\"><link rel=\"apple-touch-icon\" href=\"a.png\">\
         <link rel=\"Canonical\" href=\"https://e.org/p\">\
         <link rel=\"alternate\" type=\"application/rss+xml\" title=\" Latest \" href=\"/feed\">\
         <link rel=\"alternate\" hreflang=\"de\" href=\"/de/\"><link rel=\"license\" href=\" \">\
         <link rel=\"manifest\" href=\"/m.json\"></head>",
    );
    assert_eq!(h.counted_links, 6);
    let link = |rel: &str, href: &str| HeadLinkRaw {
        rel: rel.into(),
        href: href.into(),
        media_type: None,
        hreflang: None,
        title: None,
    };
    assert_eq!(
        h.links,
        vec![
            link("Canonical", "https://e.org/p"),
            HeadLinkRaw {
                media_type: Some("application/rss+xml".into()),
                title: Some("Latest".into()),
                ..link("alternate", "/feed")
            },
            HeadLinkRaw {
                hreflang: Some("de".into()),
                ..link("alternate", "/de/")
            },
            link("manifest", "/m.json"),
        ]
    );
}

#[test]
fn rdfa_marks_count_vocab_and_prefix_only() {
    let h = read(
        "<html prefix=\"og: https://ogp.me/ns#\"><body><div vocab=\"https://schema.org/\" \
         typeof=\"Person\"><span property=\"name\">x</span></div><p typeof=\"mw:x\" about=\"#a\">y</p>\
         </body></html>",
    );
    assert_eq!(h.rdfa_marks, 2);
    assert_eq!(
        read("<body><p typeof=\"mw:Extension/math\" property=\"x\">y</p></body>").rdfa_marks,
        0
    );
}

#[test]
fn secret_meta_values_are_withheld() {
    for (attr, name) in [
        ("name", "csrf-token"),
        ("name", "CSRF-Param"),
        ("name", " _csrf "),
        ("http-equiv", "Set-Cookie"),
    ] {
        let h = read(&format!(
            "<head><meta {attr}=\"{name}\" content=\"TOKEN-1234\"></head>"
        ));
        assert_eq!(h.meta, vec![pair(name.trim(), "value withheld")], "{name}");
        assert_eq!(h.withheld, 1, "{name}");
        assert!(!format!("{h:?}").contains("TOKEN-1234"), "{name}");
    }
    // A secret past the cap is still withheld, and left out.
    let caps = Caps {
        max_meta: 0,
        ..Caps::default()
    };
    let h = read_caps(
        "<head><meta name=\"csrf-token\" content=\"TOKEN-1234\"></head>",
        &caps,
    );
    assert!(h.meta.is_empty());
    assert_eq!((h.withheld, h.left_out), (1, 1));
    assert!(!format!("{h:?}").contains("TOKEN-1234"));
}

#[test]
fn meta_cap_both_ways() {
    let page = "<head><meta name=\"a\" content=\"1\"><meta name=\"b\" content=\"2\">\
                <meta property=\"og:a\" content=\"1\"><meta property=\"og:b\" content=\"2\">\
                <meta name=\"twitter:a\" content=\"1\"><meta name=\"twitter:b\" content=\"2\">\
                <link rel=\"next\" href=\"/1\"><link rel=\"prev\" href=\"/0\"></head>";
    let at = |n: usize| {
        read_caps(
            page,
            &Caps {
                max_meta: n,
                ..Caps::default()
            },
        )
    };
    // The cap is per list: two of each fit a cap of 2.
    let h = at(2);
    assert_eq!(
        (
            h.meta.len(),
            h.open_graph.len(),
            h.twitter.len(),
            h.links.len()
        ),
        (2, 2, 2, 2)
    );
    assert_eq!(h.left_out, 0);
    // One less keeps the first of each and counts the rest.
    let h = at(1);
    assert_eq!(h.meta, vec![pair("a", "1")]);
    assert_eq!(h.open_graph, vec![pair("og:a", "1")]);
    assert_eq!(h.twitter, vec![pair("twitter:a", "1")]);
    assert_eq!(h.links.len(), 1);
    assert_eq!(h.left_out, 4);
}

#[test]
fn value_chars_cap_both_ways() {
    let caps = Caps {
        max_value_chars: 4,
        ..Caps::default()
    };
    // Characters, not bytes: four of them fit, five are cut at four.
    let h = read_caps(
        "<head><title>ääää</title><meta name=\"a\" content=\"äbcd\">\
         <meta name=\"b\" content=\"äbcde\"></head>",
        &caps,
    );
    assert_eq!(h.title.as_deref(), Some("ääää"));
    assert_eq!(h.meta, vec![pair("a", "äbcd"), pair("b", "äbcd")]);
    assert_eq!(h.cut_values, 1);
    // An address is never cut: it is a wrong address then. It stays whole under the link
    // byte cap and is left out over it.
    let caps = Caps {
        max_value_chars: 4,
        max_link_bytes: 20,
        ..Caps::default()
    };
    let h = read_caps(
        "<head><meta property=\"og:url\" content=\"https://e.org/abcd\">\
         <meta property=\"og:image\" content=\"https://e.org/abcdefgh\">\
         <link rel=\"next\" href=\"https://e.org/abcdefgh\"><link rel=\"prev\" href=\"/a\">\
         <meta http-equiv=\"refresh\" content=\"1; url=https://e.org/abcdefgh\"></head>",
        &caps,
    );
    assert_eq!(h.open_graph, vec![pair("og:url", "https://e.org/abcd")]);
    assert_eq!(h.links.len(), 1);
    assert_eq!(h.refresh, None);
    assert_eq!(h.long_addresses, 3);
    assert_eq!(h.cut_values, 0);
}

#[test]
fn head_caps_defaults_are_pinned() {
    let c = Caps::default();
    assert_eq!(c.max_meta, 200);
    assert_eq!(c.max_value_chars, 2_000);
}

#[test]
fn head_work_is_linear() {
    let page = |n: usize| {
        format!(
            "<head>{}</head><body>{}</body>",
            "<meta name=\"k\" content=\"v\">".repeat(n),
            "<p vocab=\"x\">t</p>".repeat(n)
        )
    };
    let steps = |n: usize| {
        let t = tree(&page(n));
        let before = work_steps()?;
        head(&t, &Caps::default());
        Some(work_steps()? - before)
    };
    let (Some(a), Some(b)) = (steps(1_000), steps(2_000)) else {
        return;
    };
    assert!(b <= a * 2 + 64, "{a} then {b}");
    assert!(b >= a, "{a} then {b}");
}
