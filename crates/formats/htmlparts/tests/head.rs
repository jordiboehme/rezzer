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

#[test]
fn url_keys_are_addresses_with_or_without_spaces() {
    let h = read(
        "<head><meta property=\"og:image\" content=\"data:image/png;base64,AAAAPAYLOAD\n  BBBBPAYLOAD\">\
         <meta property=\"og:url\" content=\"https://u:pw@e.org/my page\">\
         <meta property=\"og:video\" content=\"javascript:alert(1); steal()\">\
         <meta property=\"og:image:secure_url\" content=\"https://u:pw@e.org/a b.png\">\
         <meta property=\"og:audio:url\" content=\"https://u:pw@e.org/a.mp3\">\
         <meta name=\"twitter:image\" content=\"https://u:pw@e.org/t b.png\">\
         <meta name=\"twitter:player\" content=\"javascript:play() ; x\"></head>",
    );
    let og = format!("{:?} {:?}", h.open_graph, h.twitter);
    for bad in ["PAYLOAD", "pw@", "steal", "play()"] {
        assert!(!og.contains(bad), "{bad} in {og}");
    }
    assert_eq!(h.open_graph[0].0, "og:image");
    assert!(h.open_graph[0].1.starts_with("data:image/png;"), "{og}");
    assert_eq!(
        &h.open_graph[1..],
        &[
            pair("og:url", "https://e.org/my page"),
            pair("og:video", "javascript:"),
            pair("og:image:secure_url", "https://e.org/a b.png"),
            pair("og:audio:url", "https://e.org/a.mp3"),
        ]
    );
    assert_eq!(
        h.twitter,
        vec![
            pair("twitter:image", "https://e.org/t b.png"),
            pair("twitter:player", "javascript:"),
        ]
    );
    // An address key is never cut at the text cap: it stays whole or is left out.
    let caps = Caps {
        max_value_chars: 4,
        ..Caps::default()
    };
    let h = read_caps(
        "<head><meta property=\"og:url\" content=\"https://e.org/a long path\"></head>",
        &caps,
    );
    assert_eq!(
        h.open_graph,
        vec![pair("og:url", "https://e.org/a long path")]
    );
    assert_eq!(h.cut_values, 0);
}

#[test]
fn text_keys_hold_an_address_only_in_an_address_form() {
    let h = read(
        "<head><meta name=\"a\" content=\"https://u:pw@e.org/my page\">\
         <meta name=\"b\" content=\"data:text/html,<p>hi there</p>\">\
         <meta name=\"c\" content=\"DATA:,two words\">\
         <meta name=\"d\" content=\"javascript:alert(1); steal()\">\
         <meta property=\"og:title\" content=\"JavaScript: the good parts\">\
         <meta name=\"e\" content=\"data: the new oil, they say\">\
         <meta name=\"f\" content=\"Note: see https://u:pw@e.org/x\">\
         <meta name=\"g\" content=\"mailto:jo@e.org\"></head>",
    );
    let dbg = format!("{:?}", h.meta);
    for bad in ["pw@e.org/my", "hi there", "two words", "steal"] {
        assert!(!dbg.contains(bad), "{bad} in {dbg}");
    }
    assert_eq!(h.meta[0], pair("a", "https://e.org/my page"));
    assert!(h.meta[1].1.starts_with("data:text/html;"), "{dbg}");
    assert!(h.meta[2].1.starts_with("data:text/plain;"), "{dbg}");
    assert_eq!(h.meta[3], pair("d", "javascript:"));
    // Text stays text: a title that starts with the word, data as a word, an address inside a
    // sentence.
    assert_eq!(
        h.open_graph,
        vec![pair("og:title", "JavaScript: the good parts")]
    );
    assert_eq!(h.meta[4], pair("e", "data: the new oil, they say"));
    assert_eq!(h.meta[5], pair("f", "Note: see https://u:pw@e.org/x"));
    assert_eq!(h.meta[6], pair("g", "mailto:jo@e.org"));
}

#[test]
fn a_data_link_is_measured_in_its_stored_form() {
    // A 10 KiB `data:` address is stored short, as in a meta value: the link is kept.
    let data = format!("data:application/rss+xml;base64,{}", "A".repeat(10 << 10));
    let h = read(&format!(
        "<head><link rel=\"alternate\" href=\"{data}\">\
         <meta http-equiv=\"refresh\" content=\"1; url={data}\">\
         <meta property=\"og:image\" content=\"{data}\"></head>"
    ));
    assert_eq!(h.links.len(), 1);
    assert!(h.refresh.is_some());
    assert_eq!(h.open_graph.len(), 1);
    assert_eq!(h.long_addresses, 0);
    // A long address that stays long is left out everywhere.
    let long = format!("https://e.org/{}", "a".repeat(10 << 10));
    let h = read(&format!(
        "<head><link rel=\"alternate\" href=\"{long}\">\
         <meta http-equiv=\"refresh\" content=\"1; url={long}\">\
         <meta property=\"og:image\" content=\"{long}\"></head>"
    ));
    assert!(h.links.is_empty() && h.refresh.is_none() && h.open_graph.is_empty());
    assert_eq!(h.long_addresses, 3);
}

#[test]
fn content_language_takes_the_first_meta_with_a_tag_and_is_capped() {
    let h = read(
        "<head><meta http-equiv=\"Content-Language\" content=\" , \">\
         <meta http-equiv=\"Content-Language\" content=\"sv, da\"></head>",
    );
    assert_eq!(h.content_language, vec!["sv".to_string(), "da".to_string()]);
    let caps = Caps {
        max_meta: 1,
        ..Caps::default()
    };
    let h = read_caps(
        "<head><meta http-equiv=\"Content-Language\" content=\"sv, da\"></head>",
        &caps,
    );
    assert_eq!(h.content_language, vec!["sv".to_string()]);
    assert_eq!(h.left_out, 1);
}

#[test]
fn head_elements_lifted_out_of_a_shadow_tree_are_no_page_facts() {
    let page = "<html><head></head><body><div><template shadowrootmode=\"open\"><div><div><div>\
                <meta name=\"author\" content=\"Shadow\"><link rel=\"license\" href=\"/s\">\
                </div></div></div></template></div></body></html>";
    // At this depth the cap lifts the meta and link out of the shadow tree.
    let caps = Caps {
        max_depth: 4,
        ..Caps::default()
    };
    let t = parse_page(page, false, &caps, &mut || true).0.tree;
    let lifted = (0..t.len())
        .filter(|&i| t.lifted_from_shadow(htmlparts::NodeId(i as u32)))
        .count();
    assert!(lifted > 0, "the cap lifts nothing out of the shadow tree");
    let h = head(&t, &caps);
    assert!(h.meta.is_empty(), "{:?}", h.meta);
    assert!(h.links.is_empty(), "{:?}", h.links);
    // Without the cap they stay inside the shadow tree, which is not read either.
    let h = read(page);
    assert!(h.meta.is_empty() && h.links.is_empty());
}

#[test]
fn control_characters_do_not_hide_an_address_in_a_text_key() {
    // A browser strips leading and trailing characters up to the space and removes tabs and
    // line breaks inside an address before it reads the scheme.
    let h = read(
        "<head><meta name=\"a\" content=\"&#x01;https://u:pw@e.org/my page\">\
         <meta name=\"b\" content=\"&#x0b;javascript:alert(1);steal()\">\
         <meta name=\"c\" content=\"&#x01;data:text/plain,SECRET words\">\
         <meta name=\"d\" content=\"data:image/png;&#10;base64,AAAAPAYLOAD BBBB\">\
         <meta name=\"e\" content=\"java&Tab;script:alert(1);steal()&#x01;\"></head>",
    );
    let dbg = format!("{:?}", h.meta);
    for bad in ["pw@", "steal", "SECRET", "PAYLOAD"] {
        assert!(!dbg.contains(bad), "{bad} in {dbg}");
    }
    assert_eq!(h.meta[0], pair("a", "https://e.org/my page"));
    assert_eq!(h.meta[1], pair("b", "javascript:"));
    assert!(h.meta[2].1.starts_with("data:text/plain;"), "{dbg}");
    assert!(h.meta[3].1.starts_with("data:image/png;"), "{dbg}");
    assert_eq!(h.meta[4], pair("e", "javascript:"));
    // A control character before plain text changes nothing: it stays text.
    let h = read("<head><meta name=\"a\" content=\"&#x01;JavaScript: the good parts\"></head>");
    assert!(
        h.meta[0].1.ends_with("JavaScript: the good parts"),
        "{:?}",
        h.meta
    );
}

#[test]
fn the_shared_address_test() {
    use htmlparts::address_form;
    for a in [
        "https://e.org/my page",
        "\u{1}https://u:pw@e.org/x",
        " \u{b}javascript:alert(1);x() ",
        "java\tscript:alert(1)",
        "ht\ntps://e.org",
        "data:image/png;\nbase64,AAAA",
        "DATA:,two words",
        "javascript:",
    ] {
        assert!(address_form(a), "{a:?}");
    }
    for t in [
        "JavaScript: the good parts",
        "\u{1}JavaScript: the good parts",
        "data: the new oil, they say",
        "data:image/png no comma",
        "Note: see https://e.org",
        "mailto:jo@e.org",
        "urn:isbn:1",
        "",
        "\u{1}",
        "ääääääääää:",
    ] {
        assert!(!address_form(t), "{t:?}");
    }
}

#[test]
fn multi_byte_characters_at_a_prefix_cut_do_not_panic() {
    // `twitter:` is 8 bytes and `ä` sits across byte 8; `og:` is 3 bytes and `ü` across byte
    // 3; `data:` is 5 bytes and `ééééé` has a character across byte 5.
    let h = read(
        "<head><meta name=\"twitterä\" content=\"x\"><meta name=\"og:ü\" content=\"y\">\
         <meta name=\"ünï\" content=\"z\"><link rel=\"alternate\" href=\"ééééé\">\
         <meta http-equiv=\"refresh\" content=\"1; url=ééééé\"></head>",
    );
    assert_eq!(h.meta, vec![pair("twitterä", "x"), pair("ünï", "z")]);
    assert_eq!(h.open_graph, vec![pair("og:ü", "y")]);
    assert_eq!(h.links.len(), 1);
    assert_eq!(h.links[0].href, "ééééé");
    assert_eq!(h.refresh, Some((1, Some("ééééé".into()))));
}
