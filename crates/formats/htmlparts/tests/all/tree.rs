// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The capped tree built through html5ever: what is kept, what is counted, and that every cap
//! holds on both sides of its value.

use htmlparts::{
    CapHit, Caps, NodeId, NodeKind, Ns, Parsed, Tree, WORK_ALLOWANCE, parse_html, parser_steps,
    probe, token_work_bound, work_steps,
};

fn parse_with(html: &str, caps: &Caps) -> Parsed {
    parse_html(html, caps, &mut || true)
}

fn parse(html: &str) -> Parsed {
    parse_with(html, &Caps::default())
}

/// The child slots of a node in document order: its children, then its template contents and
/// its shadow root (both fragments hang off the element, not in its children).
fn slots(tree: &Tree, id: NodeId) -> Vec<NodeId> {
    let mut out = tree.children(id).to_vec();
    if let Some(e) = tree.element(id) {
        out.extend(e.template);
        out.extend(e.shadow);
    }
    out
}

/// Every node reachable from the document with its depth (the document is depth 0), in
/// pre-order. Iterative, so a deep tree cannot overflow the test's stack.
fn walk(tree: &Tree) -> Vec<(NodeId, u32)> {
    let mut out = Vec::new();
    let mut stack = vec![(tree.document(), 0u32)];
    while let Some((id, depth)) = stack.pop() {
        out.push((id, depth));
        for c in slots(tree, id).into_iter().rev() {
            stack.push((c, depth + 1));
        }
    }
    out
}

fn elements(tree: &Tree, local: &str) -> Vec<NodeId> {
    walk(tree)
        .into_iter()
        .map(|(id, _)| id)
        .filter(|&id| tree.element(id).is_some_and(|e| e.local == local))
        .collect()
}

/// The text below a node (children only, not template contents or shadow roots).
fn text(tree: &Tree, id: NodeId) -> String {
    let mut out = String::new();
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        if let NodeKind::Text(t) = tree.kind(n) {
            out.push_str(t);
        }
        stack.extend(tree.children(n).iter().rev());
    }
    out
}

/// A readable dump of the reachable tree, for comparing two parses.
fn dump(tree: &Tree) -> String {
    let mut out = String::new();
    for (id, depth) in walk(tree) {
        let pad = " ".repeat(depth as usize);
        let line = match tree.kind(id) {
            NodeKind::Document => "#document".to_owned(),
            NodeKind::Doctype {
                name,
                public_id,
                system_id,
            } => {
                format!("<!doctype {name:?} {public_id:?} {system_id:?}>")
            }
            NodeKind::Element(e) => {
                format!("<{:?} {} {:?} {:?}>", e.ns, e.local, e.prefix, e.attrs)
            }
            NodeKind::Text(t) => format!("{t:?}"),
            NodeKind::ProcessingInstruction { .. } => "<?pi?>".to_owned(),
        };
        out.push_str(&pad);
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn hits<'a>(cut: &'a [CapHit], cap: &str) -> Vec<&'a CapHit> {
    cut.iter().filter(|h| h.cap == cap).collect()
}

#[test]
fn noscript_is_parsed_as_markup() {
    let p = parse("<!doctype html><body><noscript><p>Turn on <b>scripts</b></p></noscript>");
    let ns = elements(&p.tree, "noscript");
    assert_eq!(ns.len(), 1);
    let kids: Vec<&str> = p
        .tree
        .children(ns[0])
        .iter()
        .filter_map(|&c| p.tree.element(c).map(|e| e.local.as_str()))
        .collect();
    assert_eq!(
        kids,
        ["p"],
        "with scripting off, noscript holds elements, not raw text"
    );
    assert_eq!(elements(&p.tree, "b").len(), 1);
    assert_eq!(text(&p.tree, ns[0]), "Turn on scripts");
}

#[test]
fn declarative_shadow_root_is_kept_under_its_host() {
    let p = parse(concat!(
        "<!doctype html><body><my-card>",
        "<template shadowrootmode=\"open\"><p>Inside</p><slot></slot></template>",
        "<span>light</span></my-card>"
    ));
    let host = elements(&p.tree, "my-card")[0];
    let root = p
        .tree
        .element(host)
        .unwrap()
        .shadow
        .expect("the shadow root is kept");
    assert!(matches!(p.tree.kind(root), NodeKind::Document));
    assert_eq!(p.tree.parent(root), Some(host));
    assert_eq!(text(&p.tree, root), "Inside");
    let light: Vec<&str> = p
        .tree
        .children(host)
        .iter()
        .filter_map(|&c| p.tree.element(c).map(|e| e.local.as_str()))
        .collect();
    assert_eq!(
        light,
        ["span"],
        "the template is not a light child of the host"
    );

    // Without shadowrootmode it is a plain template with inert contents.
    let p = parse("<body><div><template><p>Later</p></template></div>");
    let t = elements(&p.tree, "template")[0];
    let contents = p
        .tree
        .element(t)
        .unwrap()
        .template
        .expect("template contents");
    assert_eq!(text(&p.tree, contents), "Later");
    assert!(
        p.tree
            .element(elements(&p.tree, "div")[0])
            .unwrap()
            .shadow
            .is_none()
    );
}

#[test]
fn comments_are_counted_not_kept() {
    let p = parse("<!-- one --><!doctype html><p>a<!-- two -->b</p><!--three-->");
    assert_eq!(p.facts.comments, 3);
    for (id, _) in walk(&p.tree) {
        if let NodeKind::Text(t) = p.tree.kind(id) {
            assert!(!t.contains("one") && !t.contains("two") && !t.contains("three"));
        }
    }
    let para = elements(&p.tree, "p")[0];
    assert_eq!(
        p.tree.children(para).len(),
        1,
        "text on both sides of a comment joins"
    );
    assert_eq!(text(&p.tree, para), "ab");
}

#[test]
fn doctype_quirks_and_errors_are_facts() {
    let p = parse("<!DOCTYPE html><title>t</title><p>x");
    assert_eq!(p.facts.doctype.as_deref(), Some("html"));
    assert!(!p.facts.quirks);
    assert!(!p.facts.subset_dropped);
    let p = parse("<p>no doctype</b>");
    assert_eq!(p.facts.doctype, None);
    assert!(p.facts.quirks);
    assert!(p.facts.parse_errors >= 1);
}

#[test]
fn tree_api_answers() {
    let p = parse("<html lang=\"de\"><body><svg><circle r=\"1\"/></svg><math><mi>x</mi></math>");
    let t = &p.tree;
    let html = elements(t, "html")[0];
    assert_eq!(t.attr(html, "lang"), Some("de"));
    assert_eq!(t.attr(html, "dir"), None);
    assert_eq!(t.parent(html), Some(t.document()));
    assert_eq!(t.parent(t.document()), None);
    assert_eq!(t.element(elements(t, "circle")[0]).unwrap().ns, Ns::Svg);
    assert_eq!(t.element(elements(t, "mi")[0]).unwrap().ns, Ns::MathMl);
    assert_eq!(t.element(html).unwrap().ns, Ns::Html);
    assert!(t.element(t.document()).is_none());
    assert!(t.len() >= 7);
}

/// `<html><head></head><body>` and `n` empty paragraphs: 4 + n nodes, the document included.
fn paragraphs(n: usize) -> String {
    format!("<html><head></head><body>{}", "<p></p>".repeat(n))
}

#[test]
fn node_cap_cuts_both_ways() {
    assert_eq!(
        parse(&paragraphs(46)).tree.len(),
        50,
        "the fixture has 50 nodes"
    );
    assert_eq!(
        parse(&paragraphs(96)).tree.len(),
        100,
        "the fixture has 100 nodes"
    );
    let caps = Caps {
        max_nodes: 50,
        ..Caps::default()
    };

    let at = parse_with(&paragraphs(46), &caps);
    assert_eq!(at.tree.len(), 50);
    assert!(at.facts.cut.is_empty(), "{:?}", at.facts.cut);

    let over = parse_with(&paragraphs(96), &caps);
    assert_eq!(over.tree.len(), 50);
    let h = hits(&over.facts.cut, "nodes");
    assert_eq!(h.len(), 1, "recorded once: {:?}", over.facts.cut);
    assert_eq!(
        (h[0].value, h[0].max),
        (100, 50),
        "the value is what the page asked for"
    );
    assert_eq!(over.facts.cut.len(), 1);
}

#[test]
fn node_cap_never_moves_kept_text() {
    // Misnested formatting makes html5ever move nodes into elements it creates later; with
    // the cap hit in the middle, those later elements are dead and must not swallow text that
    // is already in the tree.
    let mut html = String::from("<body>");
    for i in 0..200 {
        html.push_str(&format!("<a>a{i}<b>b{i}"));
    }
    let full = parse(&html);
    let full_text = text(&full.tree, full.tree.document());
    for max in [20, 57, 101, 333] {
        let capped = parse_with(
            &html,
            &Caps {
                max_nodes: max,
                ..Caps::default()
            },
        );
        assert!(capped.tree.len() <= max);
        let kept = text(&capped.tree, capped.tree.document());
        assert!(!kept.is_empty());
        assert!(
            full_text.starts_with(&kept),
            "cap {max}: kept text is not an in-order prefix: {kept:?}"
        );
        assert_eq!(hits(&capped.facts.cut, "nodes").len(), 1);
    }
}

fn nested_divs(n: usize, inner: &str) -> String {
    format!("<html><body>{}{inner}", "<div>".repeat(n))
}

#[test]
fn depth_cap_appends_deeper_content_to_the_deepest_allowed_element() {
    let caps = Caps {
        max_depth: 8,
        ..Caps::default()
    };
    // document 0, html 1, body 2, five divs 3 to 7, text 8: exactly at the cap.
    let at = parse_with(&nested_divs(5, "deep"), &caps);
    assert!(at.facts.cut.is_empty(), "{:?}", at.facts.cut);
    assert_eq!(walk(&at.tree).iter().map(|w| w.1).max(), Some(8));

    // Six divs put the text at 9: one over.
    let one = parse_with(&nested_divs(6, "deep"), &caps);
    assert_eq!(hits(&one.facts.cut, "depth").len(), 1);
    assert_eq!(text(&one.tree, one.tree.document()), "deep");

    let p = parse_with(&nested_divs(20, "deep <b>words</b> kept"), &caps);
    assert_eq!(
        text(&p.tree, p.tree.document()),
        "deep words kept",
        "text kept"
    );
    let h = hits(&p.facts.cut, "depth");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    assert_eq!(h[0].max, 8);
    assert_eq!(
        h[0].value, 24,
        "the depth the page asked for (text under b under div 20)"
    );
    assert_eq!(walk(&p.tree).iter().map(|w| w.1).max(), Some(8));
    // The deepest allowed element is the fifth div (depth 7); all deeper content is its
    // children, in document order.
    let divs = elements(&p.tree, "div");
    assert_eq!(divs.len(), 20, "no element is lost, only its nesting");
    let fifth = divs[4];
    let kids = p.tree.children(fifth);
    // "words" (in b) and " kept" (in the last div) stay two runs: text joins only text of
    // the same parent in the page, which may be hidden apart (the hidden check reads it).
    assert_eq!(
        kids.len(),
        15 + 1 + 1 + 2,
        "15 divs, the text, b, the two texts"
    );
    for &k in kids {
        assert!(p.tree.children(k).is_empty(), "content at the cap is flat");
        assert_eq!(p.tree.parent(k), Some(fifth));
    }
}

#[test]
fn attribute_caps_cut_both_ways() {
    let caps = Caps {
        max_attrs: 4,
        ..Caps::default()
    };
    let p = parse_with("<p a=1 b=2 c=3 d=4>x", &caps);
    let el = elements(&p.tree, "p")[0];
    assert_eq!(p.tree.element(el).unwrap().attrs.len(), 4);
    assert!(p.facts.cut.is_empty());
    let p = parse_with("<p a=1 b=2 c=3 d=4 e=5>x", &caps);
    let el = elements(&p.tree, "p")[0];
    let names: Vec<&str> = p
        .tree
        .element(el)
        .unwrap()
        .attrs
        .iter()
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(names, ["a", "b", "c", "d"], "the first ones are kept");
    let h = hits(&p.facts.cut, "attrs");
    assert_eq!(h.len(), 1);
    assert_eq!((h[0].value, h[0].max), (5, 4));

    let caps = Caps {
        max_attr_bytes: 10,
        ..Caps::default()
    };
    let p = parse_with("<p title=\"0123456789\">x", &caps);
    assert_eq!(
        p.tree.attr(elements(&p.tree, "p")[0], "title"),
        Some("0123456789")
    );
    assert!(p.facts.cut.is_empty());
    let p = parse_with("<p title=\"0123456789A\" id=k>x", &caps);
    let el = elements(&p.tree, "p")[0];
    assert_eq!(
        p.tree.attr(el, "title"),
        None,
        "a cut value would be wrong: dropped"
    );
    assert_eq!(p.tree.attr(el, "id"), Some("k"));
    let h = hits(&p.facts.cut, "attr_bytes");
    assert_eq!(h.len(), 1);
    assert_eq!((h[0].value, h[0].max), (11, 10));

    // A data: URL in src, href, srcset, data or poster has its own, larger cap.
    let caps = Caps {
        max_attr_bytes: 10,
        max_data_url_bytes: 30,
        ..Caps::default()
    };
    let url = |n: usize| format!("data:,{}", "x".repeat(n - 6));
    for name in ["src", "href", "srcset", "data", "poster"] {
        let p = parse_with(&format!("<img {name}=\"{}\">", url(30)), &caps);
        let el = elements(&p.tree, "img")[0];
        assert_eq!(p.tree.attr(el, name).map(str::len), Some(30), "{name}");
        assert!(p.facts.cut.is_empty(), "{name}");
        let p = parse_with(&format!("<img {name}=\"{}\">", url(31)), &caps);
        let el = elements(&p.tree, "img")[0];
        assert_eq!(p.tree.attr(el, name), None, "{name}");
        let h = hits(&p.facts.cut, "data_url_bytes");
        assert_eq!(h.len(), 1, "{name}");
        assert_eq!((h[0].value, h[0].max), (31, 30));
    }
    // Other attributes holding data: get the plain cap; other URLs in src too.
    let p = parse_with(&format!("<img alt=\"{}\">", url(20)), &caps);
    assert_eq!(hits(&p.facts.cut, "attr_bytes").len(), 1);
    let p = parse_with("<img src=\"https://example.org/a.png\">", &caps);
    assert_eq!(hits(&p.facts.cut, "attr_bytes").len(), 1);
}

/// A page with multibyte text, CRLF line ends and a long text run, so chunk borders fall
/// inside characters, between CR and LF, and inside tags.
fn mixed_page() -> String {
    let mut s = String::from("<!doctype html>\r\n<html><head><title>Ä</title></head><body>\r\n");
    for i in 0..400 {
        s.push_str(&format!(
            "<p class=\"c{i}\">Grüße, 日本語 {i} 🎉\r\n<b>fett</b> é<!-- n -->\r\n</p>\r\n"
        ));
        if i % 50 == 0 {
            s.push_str("<table><tr><td>a<td>b</table><a href=\"#x\">l<i>m</a>n</i>\r");
        }
    }
    s
}

#[test]
fn chunk_size_does_not_change_the_tree() {
    let page = mixed_page();
    assert!(page.len() > 3 * 1024);
    let big = parse(&page);
    assert!(
        big.facts.cut.is_empty(),
        "the page is under every cap: {:?}",
        big.facts.cut
    );
    for chunk in [1 << 10, 1023, 7, 1, 0] {
        let small = parse_with(
            &page,
            &Caps {
                chunk_bytes: chunk,
                ..Caps::default()
            },
        );
        assert_eq!(dump(&small.tree), dump(&big.tree), "chunk {chunk}");
        assert_eq!(small.facts, big.facts, "chunk {chunk}");
        assert!(!small.stopped);
    }
}

#[test]
fn tick_false_stops_between_chunks() {
    let page = format!(
        "<p>{}</p><p>{}</p><p>{}</p>",
        "a".repeat(90),
        "b".repeat(90),
        "c".repeat(90)
    );
    let caps = Caps {
        chunk_bytes: 100,
        ..Caps::default()
    };

    let mut calls = 0;
    let p = parse_html(&page, &caps, &mut || {
        calls += 1;
        true
    });
    assert!(!p.stopped);
    assert_eq!(
        calls, 2,
        "between the three chunks, not before the first or after the last"
    );
    let all = text(&p.tree, p.tree.document());
    assert!(all.contains('c'));

    let mut calls = 0;
    let p = parse_html(&page, &caps, &mut || {
        calls += 1;
        false
    });
    assert!(p.stopped);
    assert_eq!(calls, 1);
    let kept = text(&p.tree, p.tree.document());
    assert!(
        kept.starts_with(&"a".repeat(90)),
        "what was built is returned"
    );
    assert!(
        !kept.contains('b') && !kept.contains('c'),
        "nothing after the stop"
    );

    let mut calls = 0;
    let p = parse_html("<p>short</p>", &caps, &mut || {
        calls += 1;
        false
    });
    assert!(!p.stopped, "one chunk: no tick, nothing to stop");
    assert_eq!(calls, 0);
}

#[test]
fn caps_default_values_are_pinned() {
    let c = Caps::default();
    assert_eq!(c.max_nodes, 1_000_000);
    assert_eq!(c.max_depth, 256);
    assert_eq!(c.max_attrs, 256);
    assert_eq!(c.max_attr_bytes, 1 << 20);
    assert_eq!(c.max_data_url_bytes, 64 << 20);
    assert_eq!(c.chunk_bytes, 64 << 10);
    assert_eq!(c.max_work_per_byte, 64);
    assert_eq!(c.max_open_elements, 4096);
    assert_eq!(c.max_formatting_entries, 256);
    assert_eq!(c.max_pending_table_text, 8192);
    assert_eq!(c.max_tag_attrs, 256);
    assert_eq!(c.max_formatting_attrs, 16);
    assert_eq!(c.max_formatting_attr_bytes, 4 << 10);
    assert_eq!(c.max_label_bytes, 64);
    assert_eq!(c.max_css_bytes, 8 << 20);
    assert_eq!(c.max_css_rules, 50_000);
    assert_eq!(c.max_import_depth, 4);
    assert_eq!(c.max_css_depth, 32);
    assert_eq!(c.max_css_parts, 16);
    assert_eq!(c.max_css_bucket, 256);
    assert_eq!(c.max_css_keys, 64);
    assert_eq!(c.max_css_checks, 2048);
    assert_eq!(c.max_xml_prefix_bytes, 32);
    assert_eq!(c.max_meta, 200);
    assert_eq!(c.max_value_chars, 2_000);
    assert_eq!(c.max_forms, 1_000);
    assert_eq!(c.max_fields, 10_000);
    assert_eq!(c.max_options, 10_000);
    assert_eq!(c.max_links, 100_000);
    assert_eq!(c.max_internal_links, 1_000_000);
    assert_eq!(c.max_link_bytes, 8 << 10);
    assert_eq!(c.max_address_bytes, 16 << 20);
    assert_eq!(c.max_caption_bytes, 16 << 20);
    assert_eq!(c.max_svg_bytes, 16 << 20);
    assert_eq!(WORK_ALLOWANCE, 1 << 16);
}

/// Work steps of one parse; `None` in a release build, which does not count them.
fn steps_of(html: &str, caps: &Caps) -> Option<(u64, Parsed)> {
    let before = work_steps()?;
    let parsed = parse_with(html, caps);
    Some((work_steps()? - before, parsed))
}

/// Misnested formatting with text, so a freeze in the middle has text on both sides.
fn misnested(n: usize) -> String {
    let mut s = String::from("<body>");
    for i in 0..n {
        s.push_str(&format!("<a>a{i}<b>b{i}"));
    }
    s
}

#[test]
fn work_cap_cuts_both_ways() {
    // 600 nested divs: about 180,000 steps of html5ever scope walks over 3,000 bytes, well
    // above the allowance, so the per-byte cap decides. Find the smallest cap that keeps the
    // whole page; one less must freeze it.
    let page = format!("{}<p>end</p>", "<div>x".repeat(600));
    let open = Caps {
        max_work_per_byte: u64::MAX / 2,
        ..Caps::default()
    };
    let full = parse_with(&page, &open);
    assert!(hits(&full.facts.cut, "work").is_empty());
    let keeps = |r: u64| {
        hits(
            &parse_with(
                &page,
                &Caps {
                    max_work_per_byte: r,
                    ..Caps::default()
                },
            )
            .facts
            .cut,
            "work",
        )
        .is_empty()
    };
    let (mut lo, mut hi) = (0u64, 1u64 << 20);
    assert!(keeps(hi) && !keeps(lo));
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if keeps(mid) { hi = mid } else { lo = mid }
    }
    assert!(hi > 1, "the page needs a real per-byte allowance");

    let under = parse_with(
        &page,
        &Caps {
            max_work_per_byte: hi,
            ..Caps::default()
        },
    );
    assert_eq!(
        dump(&under.tree),
        dump(&full.tree),
        "just under the cap: everything kept"
    );

    let over = parse_with(
        &page,
        &Caps {
            max_work_per_byte: hi - 1,
            ..Caps::default()
        },
    );
    let h = hits(&over.facts.cut, "work");
    assert_eq!(h.len(), 1);
    assert!(h[0].value > h[0].max);
    assert!(
        hits(&over.facts.cut, "nodes").is_empty(),
        "the work cap is not the node cap"
    );
    let all = text(&full.tree, full.tree.document());
    let kept = text(&over.tree, over.tree.document());
    assert!(all.starts_with(&kept) && kept.len() < all.len());
}

#[test]
fn kept_text_is_an_in_order_prefix_after_a_work_freeze() {
    let page = misnested(3_000);
    let full = parse_with(
        &page,
        &Caps {
            max_work_per_byte: u64::MAX / 2,
            ..Caps::default()
        },
    );
    let all = text(&full.tree, full.tree.document());
    for r in [1, 3, 10, 40] {
        let p = parse_with(
            &page,
            &Caps {
                max_work_per_byte: r,
                ..Caps::default()
            },
        );
        assert_eq!(hits(&p.facts.cut, "work").len(), 1, "cap {r}");
        let kept = text(&p.tree, p.tree.document());
        assert!(!kept.is_empty(), "cap {r}");
        assert!(
            all.starts_with(&kept),
            "cap {r}: not an in-order prefix: {kept:?}"
        );
    }
}

/// All attribute bytes held in the arena (reachable or not): the memory the attributes take.
fn attr_bytes(tree: &Tree) -> u64 {
    (0..tree.len())
        .filter_map(|i| tree.element(NodeId(i as u32)))
        .flat_map(|e| e.attrs.iter())
        .map(|(n, v)| (n.len() + v.len()) as u64)
        .sum()
}

/// The work steps allowed for a page of `bytes` under `caps`.
fn allowed(caps: &Caps, bytes: usize) -> u64 {
    caps.max_work_per_byte * bytes as u64 + WORK_ALLOWANCE
}

/// A formatting element left open across paragraphs is reopened for each one, with a copy of
/// its attributes. Before the fix one 1 MiB attribute became 1 MiB per 8 input bytes.
#[test]
fn reopened_formatting_elements_copy_bounded_attribute_bytes() {
    let caps = Caps::default();
    let big = format!(
        "<body><p><b x=\"{}\"></p>{}",
        "v".repeat((1 << 20) - 1),
        "<p>x</p>".repeat(200)
    );
    let p = parse_with(&big, &caps);
    assert!(
        attr_bytes(&p.tree) <= 8 * big.len() as u64,
        "{} bytes held",
        attr_bytes(&p.tree)
    );
    assert_eq!(
        hits(&p.facts.cut, "formatting_attr_bytes").len(),
        1,
        "{:?}",
        p.facts.cut
    );
    assert_eq!(text(&p.tree, p.tree.document()).len(), 200);

    // Within the formatting cap the copies are charged as work: the bytes held stay within
    // an eighth of the work allowed, and the work cap closes.
    let page = format!(
        "<body><p><b x=\"{}\"></p>{}",
        "v".repeat(4000),
        "<p>x</p>".repeat(5000)
    );
    let p = parse_with(&page, &caps);
    assert!(
        attr_bytes(&p.tree) <= allowed(&caps, page.len()) / 8,
        "{}",
        attr_bytes(&p.tree)
    );
    assert_eq!(hits(&p.facts.cut, "work").len(), 1, "{:?}", p.facts.cut);

    // An img keeps a large data: picture whole.
    let pic = format!(
        "<img src=\"data:image/png;base64,{}\">",
        "A".repeat(1 << 20)
    );
    let p = parse_with(&pic, &caps);
    assert_eq!(
        p.tree
            .attr(elements(&p.tree, "img")[0], "src")
            .map(str::len),
        Some((1 << 20) + 22)
    );
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
}

#[test]
fn formatting_attribute_caps_cut_both_ways() {
    let caps = Caps {
        max_formatting_attrs: 2,
        max_formatting_attr_bytes: 10,
        ..Caps::default()
    };
    let p = parse_with("<b c=1 d=2>x</b><span e=1 f=2 g=3>y</span>", &caps);
    assert_eq!(
        p.tree
            .element(elements(&p.tree, "b")[0])
            .unwrap()
            .attrs
            .len(),
        2
    );
    assert_eq!(
        p.tree
            .element(elements(&p.tree, "span")[0])
            .unwrap()
            .attrs
            .len(),
        3
    );
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
    let p = parse_with("<b c=1 d=2 e=3>x</b>", &caps);
    let names: Vec<&str> = p
        .tree
        .element(elements(&p.tree, "b")[0])
        .unwrap()
        .attrs
        .iter()
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(names, ["c", "d"]);
    assert_eq!(hits(&p.facts.cut, "formatting_attrs")[0].value, 3);
    // Bytes: name and value, 10 in all.
    let p = parse_with("<a h=123456789>x</a>", &caps);
    assert_eq!(
        p.tree.attr(elements(&p.tree, "a")[0], "h"),
        Some("123456789")
    );
    assert!(p.facts.cut.is_empty());
    let p = parse_with("<a h=1234567890 c>x</a>", &caps);
    let a = elements(&p.tree, "a")[0];
    assert_eq!(p.tree.attr(a, "h"), None);
    assert_eq!(p.tree.attr(a, "c"), Some(""));
    assert_eq!(hits(&p.facts.cut, "formatting_attr_bytes").len(), 1);
}

/// Formatting tags with distinct attributes grow html5ever's formatting list, and each new
/// one is compared with all entries: before the fix this work was not counted (40,000 tags,
/// 430 KB, took 24 s in a release build).
#[test]
fn formatting_list_walks_are_charged() {
    let page = |n: usize| {
        let mut s = String::from("<body>");
        for i in 0..n {
            s.push_str(&format!("<b a={i}>"));
        }
        s
    };
    let caps = Caps::default();
    // The list cap stops the page first; without it, the work cap does.
    let p = parse_with(&page(20_000), &caps);
    assert_eq!(
        hits(&p.facts.cut, "formatting_entries").len(),
        1,
        "{:?}",
        p.facts.cut
    );
    let no_list_cap = Caps {
        max_formatting_entries: usize::MAX,
        ..Caps::default()
    };
    let p = parse_with(&page(20_000), &no_list_cap);
    assert_eq!(hits(&p.facts.cut, "work").len(), 1, "{:?}", p.facts.cut);
    // A page under the cap reads whole: 50 open b elements, and 5,000 closed links.
    let p = parse_with(&page(50), &caps);
    assert!(hits(&p.facts.cut, "work").is_empty(), "{:?}", p.facts.cut);
    assert_eq!(elements(&p.tree, "b").len(), 50);
    let mut links = String::from("<body><ul>");
    for i in 0..5_000 {
        links.push_str(&format!(
            "<li><a href=\"/wiki/P{i}\" title=\"P {i}\">P <b>{i}</b></a>"
        ));
    }
    let p = parse_with(&links, &caps);
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
    assert_eq!(elements(&p.tree, "a").len(), 5_000);
}

/// One tag with many attributes: the tokenizer's duplicate check is quadratic before any
/// token reaches Rezzer (40,000 attributes took 0.24 s in a release build, minutes at 10 MB).
#[test]
fn tag_attribute_cap_cuts_both_ways() {
    let tag = |n: usize| {
        let names: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
        format!("<p>before</p><p {}>inside</p><p>after</p>", names.join(" "))
    };
    let p = parse(&tag(20_000));
    let h = hits(&p.facts.cut, "tag_attrs");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    assert_eq!((h[0].value, h[0].max), (257, 256));
    assert_eq!(
        text(&p.tree, p.tree.document()),
        "before",
        "nothing from that tag on is fed"
    );

    let caps = Caps {
        max_tag_attrs: 4,
        max_attrs: 2,
        ..Caps::default()
    };
    let p = parse_with(&tag(4), &caps);
    assert!(hits(&p.facts.cut, "tag_attrs").is_empty());
    assert_eq!(
        hits(&p.facts.cut, "attrs").len(),
        1,
        "between the two caps the first are kept"
    );
    assert_eq!(text(&p.tree, p.tree.document()), "beforeinsideafter");
    let p = parse_with(&tag(5), &caps);
    assert_eq!(hits(&p.facts.cut, "tag_attrs")[0].value, 5);
    assert_eq!(text(&p.tree, p.tree.document()), "before");
    // Duplicates are counted: the tokenizer checks each one.
    let p = parse_with("<p a a a a a>x", &caps);
    assert_eq!(hits(&p.facts.cut, "tag_attrs").len(), 1);
}

/// The pre-scan agrees with the tokenizer on where tags are: markup in comments, script,
/// raw text, RCDATA and CDATA is not counted, and a real tag after any of them is.
#[test]
fn the_pre_scan_finds_the_tags_the_tokenizer_finds() {
    let caps = Caps {
        max_tag_attrs: 3,
        ..Caps::default()
    };
    let big = "<i a b c d>";
    let hidden = [
        "<!-- <i a b c d> -->",
        "<script>var s = \"<i a b c d>\";</script>",
        "<script><!--<script></script a b c d>--></script>",
        "<style>p::after{content:\"<i a b c d>\"}</style>",
        "<textarea><i a b c d></textarea>",
        "<title><i a b c d></title>",
        "<xmp><i a b c d></xmp>",
        "<svg><style><![CDATA[ <i a b c d> ]]></style></svg>",
        "<p title=\"<i a b c d>\">x</p>",
        "<!doctype html \"<i a b c d>\">",
        "<? <i a b c d ?>",
    ];
    for h in hidden {
        let p = parse_with(&format!("{h}<p>end</p>"), &caps);
        assert!(
            hits(&p.facts.cut, "tag_attrs").is_empty(),
            "{h}: {:?}",
            p.facts.cut
        );
        let p = parse_with(&format!("{h}<p>end</p>{big}"), &caps);
        assert_eq!(
            hits(&p.facts.cut, "tag_attrs").len(),
            1,
            "{h}: a real tag after it is counted"
        );
    }
    // In SVG a script element is not script data: a tag inside it is a real tag.
    let p = parse_with(&format!("<svg><script>{big}</script></svg>"), &caps);
    assert_eq!(hits(&p.facts.cut, "tag_attrs").len(), 1);
    // In HTML, <![CDATA[ is a bogus comment that ends at the first `>`.
    let p = parse_with(&format!("<p><![CDATA[ x>{big} ]]>"), &caps);
    assert_eq!(hits(&p.facts.cut, "tag_attrs").len(), 1);
    // The answer does not depend on where the pieces end.
    for chunk in [1, 2, 3, 7] {
        let small = Caps {
            chunk_bytes: chunk,
            ..caps.clone()
        };
        for h in hidden {
            let p = parse_with(&format!("{h}<p>end</p>"), &small);
            assert!(
                hits(&p.facts.cut, "tag_attrs").is_empty(),
                "{h} chunk {chunk}"
            );
        }
    }
}

#[test]
fn depth_cap_keeps_shadow_text_and_breaks_lines_between_blocks() {
    let caps = Caps {
        max_depth: 4,
        ..Caps::default()
    };
    // document 0, html 1, body 2, div 3: content of the second div goes flat under the first.
    let p = parse_with(
        "<body><div><div><div>Name</div>Smith <b>Bo</b>ld</div></div>",
        &caps,
    );
    assert_eq!(text(&p.tree, p.tree.document()), "Name\nSmith Bold");
    let p = parse_with(
        "<body><div><div><my-card><template shadowrootmode=open><p>Shadow</p></template><i>light</i></my-card></div></div>",
        &caps,
    );
    let all = text(&p.tree, p.tree.document());
    assert!(all.contains("Shadow") && all.contains("light"), "{all:?}");
    assert!(all.find("Shadow") < all.find("light"));
    for (_, depth) in walk(&p.tree) {
        assert!(depth <= 4);
    }
}

/// The hostile shapes of spec section 21 and every probe of the three reviews, at two sizes
/// ten times apart. Before the work cap, nested divs and misnested `<a><b>` took work growing
/// with the square of the input (100,000 divs: 1.0e10 steps, 41 s in a debug build); the
/// review probes took up to 47 s in a release build with no cap hit. Now each one closes its
/// cap at both sizes, and the counted work (the sink's steps plus html5ever's own counter)
/// and the attribute bytes copied stay at most `max_work_per_byte` per byte plus the
/// allowance, so the work grows linearly. The sink's steps and the byte proxy are counted in
/// debug builds only.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn hostile_shapes_take_linear_counted_work_in_debug_builds() {
    let caps = Caps::default();
    for n in [2_000usize, 20_000] {
        let mut distinct_b = String::from("<body>");
        let mut distinct_b8 = String::from("<body>");
        for i in 0..n {
            distinct_b.push_str(&format!("<b a={i}>"));
            distinct_b8.push_str(&format!("<b a={i} b c d e f g h>"));
        }
        let names: Vec<String> = (0..n).map(|i| format!("a{i}")).collect();
        let shapes = [
            ("nested div", "<div>".repeat(5 * n), Some("work")),
            ("nested table", "<table><tr><td>".repeat(5 * n), None),
            ("misnested a b", misnested(5 * n), Some("work")),
            ("distinct b", distinct_b, Some("formatting_entries")),
            ("distinct b with 8 attributes", distinct_b8, Some("work")),
            (
                "attribute tag",
                format!("<p {}>", names.join(" ")),
                Some("tag_attrs"),
            ),
            (
                "leaked markers",
                leaked_markers(n),
                Some("formatting_entries"),
            ),
            (
                "reopened b",
                format!(
                    "<body><p><b x=\"{}\"></p>{}",
                    "v".repeat(4000),
                    "<p>x</p>".repeat(5 * n)
                ),
                Some("work"),
            ),
            (
                "reopened b with 1 MiB",
                format!(
                    "<body><p><b x=\"{}\"></p>{}",
                    "v".repeat((1 << 20) - 1),
                    "<p>x</p>".repeat(n / 10)
                ),
                Some("formatting_attr_bytes"),
            ),
        ];
        for (name, page, cap) in shapes {
            let before = probe().unwrap();
            let parser_before = parser_steps();
            let (steps, p) = steps_of(&page, &caps).unwrap();
            let parser = parser_steps() - parser_before;
            let after = probe().unwrap();
            let bound = allowed(&caps, page.len());
            // The token in progress when the gate closes may finish its work, which the list
            // caps bound (`token_work_bound`); child moves and scans are small in these shapes.
            assert!(
                steps + parser <= bound + token_work_bound(&caps),
                "{name} {n}: {steps} + {parser} steps over {bound}"
            );
            let bytes = after.attr_bytes - before.attr_bytes;
            assert!(
                bytes <= bound,
                "{name} {n}: attribute bytes {bytes} over {bound}"
            );
            match cap {
                Some(cap) => assert_eq!(
                    hits(&p.facts.cut, cap).len(),
                    1,
                    "{name} {n}: {:?}",
                    p.facts.cut
                ),
                None => assert!(
                    hits(&p.facts.cut, "work").is_empty(),
                    "{name} {n}: {:?}",
                    p.facts.cut
                ),
            }
            for (id, depth) in walk(&p.tree) {
                assert!(
                    depth <= caps.max_depth,
                    "{name} {n}: node {id:?} at {depth}"
                );
            }
        }
    }
}

/// Counted work per byte of one parse (sink steps plus html5ever's counter) and its facts.
fn work_per_byte(page: &str, caps: &Caps) -> Option<(f64, Parsed)> {
    let parser_before = parser_steps();
    let (steps, p) = steps_of(page, caps)?;
    let parser = parser_steps() - parser_before;
    Some(((steps + parser) as f64 / page.len() as f64, p))
}

/// A Hacker News like front page: 2,000 stories, each a title row and a subtext row with
/// five links, in `depth` nested layout tables.
fn hn_page(depth: usize) -> String {
    let mut s = String::from("<!doctype html><html><body>");
    s.push_str(&"<table><tr><td>".repeat(depth));
    s.push_str("<table class=\"itemlist\">");
    for i in 0..2_000 {
        s.push_str(&format!(
            "<tr class=\"athing\"><td class=\"title\"><span class=\"rank\">{i}.</span></td>\
             <td class=\"title\"><a href=\"https://example.org/{i}\">Story {i}</a> \
             <span class=\"sitebit\">(<a href=\"from?site=example.org\">example.org</a>)</span></td></tr>\
             <tr><td colspan=\"2\"></td><td class=\"subtext\"><span class=\"score\">{i} points</span> by \
             <a href=\"user?id=u{i}\">u{i}</a> <a href=\"item?id={i}\">1 hour ago</a> | \
             <a href=\"hide?id={i}\">hide</a> | <a href=\"item?id={i}\">{i} comments</a></td></tr>"
        ));
    }
    s.push_str("</table>");
    s.push_str(&"</td></tr></table>".repeat(depth));
    s
}

/// Pages from real life that the outside estimates of earlier rounds froze (re-review 2):
/// with html5ever's own counter they read whole, well under the cap. The ratios are measured
/// and printed; the cap's reason in `Caps::max_work_per_byte` cites them.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn realistic_deep_pages_read_whole_in_debug_builds() {
    let caps = Caps::default();
    let under = |divs: usize, inner: &str| {
        format!(
            "<!doctype html><body>{}{inner}{}",
            "<div>".repeat(divs),
            "</div>".repeat(divs)
        )
    };
    let mut data = String::from("<table>");
    let mut cells = String::from("<table>");
    for _ in 0..2_000 {
        data.push_str(&format!("<tr>{}</tr>", "<td>1</td>".repeat(10)));
        cells.push_str("<tr><td><a href=\"#\">A</a></td><td><b>1</b></td></tr>");
    }
    data.push_str("</table>");
    cells.push_str("</table>");
    let mut links = String::from("<ul>");
    for i in 0..5_000 {
        links.push_str(&format!("<li><a href=\"/wiki/Page_{i}\">Page {i}</a></li>"));
    }
    links.push_str("</ul>");
    let pages = [
        ("HN page in 4 nested tables", hn_page(4)),
        ("HN page in 6 nested tables", hn_page(6)),
        ("HN page in 8 nested tables", hn_page(8)),
        ("data table under 100 divs", under(100, &data)),
        ("data table under 150 divs", under(150, &data)),
        ("links in cells under 60 divs", under(60, &cells)),
        ("links in cells under 100 divs", under(100, &cells)),
        ("link list under 200 divs", under(200, &links)),
        ("link list under 250 divs", under(250, &links)),
    ];
    for (name, page) in pages {
        let (ratio, p) = work_per_byte(&page, &caps).unwrap();
        println!("{name}: {ratio:.2} steps per byte");
        assert!(
            p.facts.cut.iter().all(|h| h.cap == "depth"),
            "{name}: {:?}",
            p.facts.cut
        );
        assert!(
            ratio < caps.max_work_per_byte as f64 / 2.0,
            "{name}: {ratio:.2} steps per byte"
        );
    }
}

/// The counter patch changes no parse: these trees were hashed with the unpatched html5ever
/// 0.40.1 (vendored unchanged, commit 88fb2a0a) and must hash the same with the patch.
#[test]
fn the_counter_patch_does_not_change_trees() {
    fn fnv(s: &str) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in s.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }
    fn dump(tree: &Tree) -> String {
        let mut out = String::new();
        let mut stack = vec![(tree.document(), 0usize)];
        while let Some((id, d)) = stack.pop() {
            out.push_str(&" ".repeat(d));
            match tree.kind(id) {
                NodeKind::Element(e) => {
                    out.push_str(&format!("<{:?} {} {:?}>", e.ns, e.local, e.attrs))
                }
                k => out.push_str(&format!("{k:?}")),
            }
            out.push('\n');
            let mut kids: Vec<NodeId> = tree.children(id).to_vec();
            if let Some(e) = tree.element(id) {
                kids.extend(e.template);
                kids.extend(e.shadow);
            }
            for k in kids.into_iter().rev() {
                stack.push((k, d + 1));
            }
        }
        out
    }
    let open = Caps {
        max_work_per_byte: u64::MAX / 4,
        max_nodes: usize::MAX,
        max_open_elements: usize::MAX,
        max_formatting_entries: usize::MAX,
        max_pending_table_text: usize::MAX,
        ..Caps::default()
    };
    let mut a = String::from("<body>");
    for i in 0..3000 {
        a.push_str(&format!("<a>a{i}<b>b{i}<p>p{i}<i>q</a>"));
    }
    let mut b = String::from("<body><table>");
    for i in 0..500 {
        b.push_str(&format!(
            "<tr><td><b>x{i}<td><object>o</table><table><caption>c<td>z<template><td>t</template>"
        ));
    }
    let mut c = String::from("<body><svg><foreignObject><p>x</svg><math><mi><b>y</math>");
    for i in 0..300 {
        c.push_str(&format!(
            "<select><option>o{i}<optgroup><option>p</select><nobr>n<nobr>m</nobr>"
        ));
    }
    let pinned = [
        (a, 0x013b_89db_8928_ab79u64, 50_990),
        (b, 0xd7cc_77eb_2947_b1a8, 9_006),
        (c, 0xf7ff_47f7_6131_c726, 3_012),
    ];
    for (page, hash, nodes) in pinned {
        let p = parse_with(&page, &open);
        assert_eq!(p.tree.len(), nodes);
        assert_eq!(fnv(&dump(&p.tree)), hash);
    }
}

/// Random markup soup from the pieces that switch tokenizer states. The parse driver checks
/// with a debug assertion that no tag reaches the tree builder with more attributes than the
/// pre-scan allowed, so an under-count by the scan panics here.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "the check is a debug assertion")]
fn the_pre_scan_never_counts_fewer_attributes_in_debug_builds() {
    const PIECES: [&str; 44] = [
        "<",
        ">",
        "/",
        "!",
        "-",
        "--",
        "\"",
        "'",
        "=",
        " ",
        "a",
        "b c",
        "<p",
        "<b",
        "</",
        "<!--",
        "-->",
        "--!>",
        "<!",
        "?",
        "\n",
        "]]",
        "]]>",
        "<![CDATA[",
        "<script>",
        "</script>",
        "</script ",
        "<script",
        "<style>",
        "</style>",
        "<title>",
        "</title>",
        "<textarea>",
        "<plaintext>",
        "<svg>",
        "</svg>",
        "<math>",
        "<mi>",
        "<xmp>",
        "<iframe>",
        "<!doctype",
        "<foreignObject>",
        "<!--<script>",
        "x y z w",
    ];
    let caps = Caps {
        max_tag_attrs: 3,
        chunk_bytes: 5,
        ..Caps::default()
    };
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    for _ in 0..3_000 {
        let mut page = String::new();
        for _ in 0..60 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            page.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
        }
        let _ = parse_with(&page, &caps);
    }
}

/// `<table><object></table>`: the object is foster-parented, pushes a marker on html5ever's
/// formatting list and is popped with the table without clearing it, so markers pile up.
/// Every formatting end tag then walks them all with no sink call. Before the fix this was
/// quadratic with no cap hit (4.64 MB took 47 s in a release build).
fn leaked_markers(m: usize) -> String {
    format!(
        "<body>{}{}",
        "<table><object></table>".repeat(m),
        "<b></b>".repeat(5 * m)
    )
}

#[test]
fn leaked_markers_are_charged() {
    let caps = Caps::default();
    // Without the list caps the work cap stops them; with them, the list cap does. The
    // open-elements cap is opened too, as its drop margin counts the formatting list.
    let no_list_cap = Caps {
        max_formatting_entries: usize::MAX,
        max_open_elements: usize::MAX,
        ..Caps::default()
    };
    for m in [2_000, 20_000] {
        let page = leaked_markers(m);
        for (caps, cap) in [(&no_list_cap, "work"), (&caps, "formatting_entries")] {
            let p = parse_with(&page, caps);
            assert_eq!(hits(&p.facts.cut, cap).len(), 1, "{m}: {:?}", p.facts.cut);
        }
    }
    // Objects that are closed clear their markers: a page of them reads whole.
    let page = format!(
        "<body>{}{}",
        "<object>x</object>".repeat(2_000),
        "<b>y</b>".repeat(10_000)
    );
    let p = parse_with(&page, &caps);
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
}

/// A large table with implied cell and row ends and formatting in every cell: each cell
/// close clears its marker, so the marker bound stays small and the page reads whole.
#[test]
fn tables_with_implied_cell_ends_read_whole() {
    let mut page = String::from("<body>");
    for t in 0..20 {
        page.push_str("<table><caption>T</caption>");
        for r in 0..100 {
            page.push_str("<tr>");
            for c in 0..5 {
                page.push_str(&format!(
                    "<td><a href=\"#r{r}c{c}\">x</a> <code>{t}</code><b>y</b>"
                ));
            }
        }
        page.push_str("</table>");
    }
    let p = parse(&page);
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
    assert_eq!(elements(&p.tree, "td").len(), 20 * 100 * 5);
}

/// `<body><svg>` and `n` nested `g` elements: in foreign content a start tag checks no scope,
/// so the stack of open elements grows by one per tag at constant work per tag.
fn nested_svg(n: usize) -> String {
    format!("<body><svg>{}<text>end</text>", "<g>".repeat(n))
}

/// Start tags are dropped once the stack plus the formatting list plus 6 would pass the cap
/// (`DROP_MARGIN` in parse.rs).
const DROP_MARGIN: usize = 6;

#[test]
fn open_elements_cap_drops_start_tags_both_ways() {
    let caps = Caps::default();
    let max = caps.max_open_elements;
    // `html`, `body` and `svg` are open below the `g` elements. The last start tag, `text`,
    // comes with 3 + n open elements and an empty list: it passes while 3 + n + 6 <= max.
    let whole = max - DROP_MARGIN - 3;
    let under = parse_with(&nested_svg(whole), &caps);
    assert!(
        under.facts.cut.iter().all(|h| h.cap == "depth"),
        "{:?}",
        under.facts.cut
    );
    assert_eq!(elements(&under.tree, "g").len(), whole);
    assert_eq!(elements(&under.tree, "text").len(), 1);
    let page = nested_svg(whole + 1);
    let over = parse_with(&page, &caps);
    // `text` is dropped, with its end tag; its text stays, in the last `g`.
    let at = page.find("<text>").unwrap() as u64;
    assert_eq!(
        hits(&over.facts.cut, "open_elements"),
        [&CapHit {
            cap: "open_elements",
            value: (whole + 4) as u64,
            max: max as u64,
            at: Some(at),
            unread: 0,
            dropped: 1,
            skipped: 0,
        }],
        "{:?}",
        over.facts.cut
    );
    assert!(elements(&over.tree, "text").is_empty());
    assert!(text(&over.tree, over.tree.document()).ends_with("end"));
    assert!(hits(&over.facts.cut, "work").is_empty());
}

/// `<body><svg>` and `n` nested `style` elements. In SVG a `style` is an ordinary element, but
/// the gate never drops a start tag that may switch the tokenizer to raw text, so the stack
/// can still pass the cap. The gate then stops the page there.
fn nested_svg_styles(n: usize) -> String {
    format!("<body><svg>{}<text>end</text>", "<style>".repeat(n))
}

#[test]
fn open_elements_cap_stops_the_page_as_a_backstop() {
    let caps = Caps::default();
    let max = caps.max_open_elements;
    let under = parse_with(&nested_svg_styles(max - 3), &caps);
    assert!(hits(&under.facts.cut, "open_elements")[0].unread == 0);
    assert!(text(&under.tree, under.tree.document()).ends_with("end"));
    let page = nested_svg_styles(max - 2);
    let over = parse_with(&page, &caps);
    let at = page.find("<text>").unwrap() as u64;
    assert_eq!(
        hits(&over.facts.cut, "open_elements"),
        [&CapHit {
            cap: "open_elements",
            value: max as u64 + 1,
            max: max as u64,
            at: Some(at),
            unread: page.len() as u64 - at,
            dropped: 0,
            skipped: 0,
        }],
        "{:?}",
        over.facts.cut
    );
    assert!(!text(&over.tree, over.tree.document()).contains("end"));
    assert!(hits(&over.facts.cut, "work").is_empty());
}

/// `n` objects foster-parented out of tables: each leaves a marker on html5ever's list of
/// active formatting elements at constant work per object (see `leaked_markers`).
fn markers(n: usize) -> String {
    format!("<body>{}<p>end</p>", "<table><object></table>".repeat(n))
}

#[test]
fn formatting_entries_cap_drops_start_tags_both_ways() {
    let caps = Caps::default();
    let max = caps.max_formatting_entries;
    let under = parse_with(&markers(max), &caps);
    assert!(under.facts.cut.is_empty(), "{:?}", under.facts.cut);
    assert_eq!(elements(&under.tree, "object").len(), max);
    assert!(text(&under.tree, under.tree.document()).ends_with("end"));
    let page = markers(max + 1);
    let over = parse_with(&page, &caps);
    let at = ("<body>".len() + max * "<table><object></table>".len() + "<table>".len()) as u64;
    assert_eq!(
        over.facts.cut,
        [CapHit {
            cap: "formatting_entries",
            value: max as u64,
            max: max as u64,
            at: Some(at),
            unread: 0,
            dropped: 1,
            skipped: 0,
        }],
    );
    assert_eq!(elements(&over.tree, "object").len(), max);
    assert!(text(&over.tree, over.tree.document()).ends_with("end"));
}

/// Re-review 4, M1: a page that leaves a `div` open per item goes past the open-elements
/// cap. The text after the cap is kept in the deepest kept `div`, in order; tags whose
/// content the tokenizer reads as raw text are kept, so script code never becomes text.
#[test]
fn text_after_the_open_elements_cap_is_kept() {
    let caps = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    let mut page = String::from("<body>");
    for i in 0..100 {
        page.push_str(&format!("<div>x{i:03} "));
    }
    page.push_str("<script>if (a<b) { s = \"<p>no</p>\"; }</script>");
    page.push_str("<textarea>t <i>no</i></textarea><title>T</title>");
    page.push_str("<b>bold</b> <table><tr><td>cell &amp; more</td></tr></table> end");
    let p = parse_with(&page, &caps);
    // `html` and `body` and 24 divs: the 25th comes with 26 open, 26 + 6 = 32 passes; the
    // 26th comes with 27 and is dropped.
    let first = page.find("<div>x025").unwrap() as u64;
    let h = hits(&p.facts.cut, "open_elements");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    assert_eq!(h[0].at, Some(first));
    assert_eq!(h[0].unread, 0);
    // 75 divs, the `b`, `table`, `tr` and `td`.
    assert_eq!(h[0].dropped, 79, "{:?}", h[0]);
    assert!(hits(&p.facts.cut, "work").is_empty(), "{:?}", p.facts.cut);
    assert_eq!(elements(&p.tree, "div").len(), 25);
    let all = text(&p.tree, p.tree.document());
    let expected: String = (0..100).map(|i| format!("x{i:03} ")).collect();
    assert!(all.starts_with(&expected), "{all}");
    let script = elements(&p.tree, "script");
    assert_eq!(script.len(), 1);
    assert_eq!(text(&p.tree, script[0]), "if (a<b) { s = \"<p>no</p>\"; }");
    assert!(elements(&p.tree, "p").is_empty());
    let textarea = elements(&p.tree, "textarea");
    assert_eq!(text(&p.tree, textarea[0]), "t <i>no</i>");
    assert_eq!(text(&p.tree, elements(&p.tree, "title")[0]), "T");
    assert!(all.ends_with("bold cell & more end"), "{all}");
}

/// Re-review 5, M1: a `table` near the open-elements cap is kept only with room for its
/// `tbody`, a row and a cell. Before, a table kept 3 slots below the cap dropped every row and
/// cell, held all cell text back and was stopped by the held-back text cap.
#[test]
fn a_table_near_the_open_elements_cap_keeps_its_cell_text() {
    let caps = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_pending_table_text: 10,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    let page = |spans: usize| {
        let rows: String = (0..100)
            .map(|i| format!("<tr><td>cell{i:03} </td></tr>"))
            .collect();
        format!(
            "<body>{}<table>{rows}</table><p>after</p>",
            "<span>".repeat(spans)
        )
    };
    let cells: String = (0..100).map(|i| format!("cell{i:03} ")).collect();
    // `html`, `body` and 21 spans: 23 + 9 = 32, the table is kept with its cells.
    let kept = parse_with(&page(21), &caps);
    assert!(
        kept.facts.cut.iter().all(|h| h.cap == "depth"),
        "{:?}",
        kept.facts.cut
    );
    assert_eq!(elements(&kept.tree, "td").len(), 100);
    assert_eq!(
        text(&kept.tree, kept.tree.document()),
        format!("{cells}after")
    );
    // 22 spans: the table is dropped with its rows and cells (the old margin of 6 kept it
    // and dropped only its rows and cells); the cell text flows into the last span.
    let p = page(22);
    let dropped = parse_with(&p, &caps);
    let h = hits(&dropped.facts.cut, "open_elements");
    assert_eq!(h.len(), 1, "{:?}", dropped.facts.cut);
    assert_eq!(h[0].at, Some(p.find("<table>").unwrap() as u64));
    // The table and its 100 rows and cells.
    assert_eq!(h[0].dropped, 201);
    assert_eq!(h[0].unread, 0);
    assert!(hits(&dropped.facts.cut, "pending_table_text").is_empty());
    assert!(elements(&dropped.tree, "table").is_empty());
    assert_eq!(
        text(&dropped.tree, dropped.tree.document()),
        format!("{cells}after")
    );
}

/// Re-review 5, M1 at the default caps: the reviewer's shape, 9,000 rows in a table just under
/// the cap, keeps all its cell text and reads to its end.
#[test]
fn the_reviewers_table_near_the_cap_reads_whole() {
    let page = format!(
        "<body>{}<table>{}</table><p>after</p>",
        "<span>".repeat(4_088),
        "<tr><td>cell</td></tr>".repeat(9_000)
    );
    let p = parse(&page);
    let gate: Vec<_> = p.facts.cut.iter().filter(|h| h.cap != "depth").collect();
    assert_eq!(gate.len(), 1, "{:?}", p.facts.cut);
    assert_eq!(gate[0].cap, "open_elements");
    assert_eq!(gate[0].unread, 0);
    assert_eq!(
        text(&p.tree, p.tree.document()),
        format!("{}after", "cell".repeat(9_000))
    );
}

/// Re-review 5, M2: past the drop point a dropped `template`, `svg` or `math` takes its content
/// with it, so inert template content and foreign markup never become live HTML text. The
/// skipped bytes are a named loss.
#[test]
fn dropped_containers_skip_their_content() {
    let caps = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    let parts = [
        "<template><p>inert</p><template>nested</template>still</template>",
        "<svg><style><text>Hello</text></style><![CDATA[cdata]]><svg>inner</svg>tail</svg>",
        "<math><mi>mi</mi></math>",
        "<template><script>s = \"</template>\";</script>code</template>",
    ];
    let page = format!(
        "<body>{}x{} after<svg/> end",
        "<div>".repeat(30),
        parts.concat()
    );
    let p = parse_with(&page, &caps);
    let all = text(&p.tree, p.tree.document());
    assert_eq!(all, "x after end");
    for name in ["template", "svg", "math", "mi", "style", "script", "p"] {
        assert!(elements(&p.tree, name).is_empty(), "{name}");
    }
    let h = hits(&p.facts.cut, "open_elements");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    let skipped: usize = parts.iter().map(|s| s.len()).sum();
    assert_eq!(h[0].skipped, skipped as u64, "{:?}", h[0]);
    // 5 divs (from the 26th: 2 + 25 + 6 > 32), the 4 containers and the self-closing `svg`.
    assert_eq!(h[0].dropped, 10, "{:?}", h[0]);
    assert_eq!(h[0].unread, 0);
    // A container left open is skipped to the end of the text.
    let open = format!("<body>{}x<template>a<p>b", "<div>".repeat(30));
    let p = parse_with(&open, &caps);
    assert_eq!(text(&p.tree, p.tree.document()), "x");
    let h = hits(&p.facts.cut, "open_elements");
    let from = open.find("<template>").unwrap();
    assert_eq!(h[0].skipped, (open.len() - from) as u64, "{:?}", h[0]);
}

/// Re-review 6, N1: a table dropped past the drop point and left open is stale once end tags
/// bring the stack back down; a table kept later keeps its rows, cells and end tag.
#[test]
fn a_table_kept_after_a_dropped_one_keeps_its_cells() {
    let small = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_pending_table_text: 10,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    for (caps, spans, rows) in [(small, 30, 100), (Caps::default(), 4_090, 9_000)] {
        let cells: String = (0..rows)
            .map(|i| format!("<tr><td>c{i} </td></tr>"))
            .collect();
        let page = format!(
            "<body>{}<table>A{}<table>{cells}</table>after",
            "<span>".repeat(spans),
            "</span>".repeat(20)
        );
        let p = parse_with(&page, &caps);
        assert!(
            hits(&p.facts.cut, "pending_table_text").is_empty(),
            "{spans}: {:?}",
            p.facts.cut
        );
        assert_eq!(elements(&p.tree, "td").len(), rows, "{spans}");
        let expected: String = (0..rows).map(|i| format!("c{i} ")).collect();
        // The depth pass breaks a line between the flattened blocks at the default caps.
        assert_eq!(
            text(&p.tree, p.tree.document()).replace('\n', ""),
            format!("A{expected}after"),
            "{spans}: {:?}",
            p.facts.cut
        );
    }
}

/// Re-review 7, R1: clearing a stale dropped table keeps the other dropped names, so the end
/// tag of a `div` dropped after the table is still dropped and does not close the kept `K`.
#[test]
fn clearing_a_stale_table_keeps_other_dropped_names() {
    let caps = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    let page = format!(
        "<body><div id=K>{}<table><div id=D>inD{}<p>para</p></div>AFTER</div>tail",
        "<span>".repeat(27),
        "</span>".repeat(25)
    );
    let p = parse_with(&page, &caps);
    let k: Vec<_> = elements(&p.tree, "div")
        .into_iter()
        .filter(|&d| p.tree.attr(d, "id") == Some("K"))
        .collect();
    assert_eq!(k.len(), 1);
    let in_k = text(&p.tree, k[0]);
    assert!(in_k.ends_with("AFTER"), "{in_k}");
    assert_eq!(text(&p.tree, p.tree.document()), "inDparaAFTERtail");
}

/// Re-review 6, N2 and N3: past the drop point, a self-closing `<template/>` still opens a
/// template (HTML ignores the flag on it), and `svg` or `math` inside a skipped template is
/// foreign content: CDATA is a CDATA section and an SVG `style` is no raw text, so the skip
/// ends exactly at the real `</template>`.
#[test]
fn skipped_templates_end_where_html5ever_ends_them() {
    let caps = Caps {
        max_open_elements: 32,
        max_formatting_entries: 8,
        max_work_per_byte: 1 << 20,
        ..Caps::default()
    };
    let deep = "<div>".repeat(30);
    for (tail, want) in [
        (
            "x<template/><p>inert1</p></template> mid <template><template/>y</template>\
             <p>inert2</p></template> after",
            "x mid  after",
        ),
        (
            "x<template><svg><![CDATA[ > </template> ]]><p>inert</p></svg></template> after",
            "x after",
        ),
        (
            "x<template><svg><style></template><p>after1</p> after2",
            "xafter1 after2",
        ),
        (
            "x<template><math><svg/><mi>m</mi></math><script>\"</template>\"</script>\
             </template> after",
            "x after",
        ),
    ] {
        let page = format!("<body>{deep}{tail}");
        let p = parse_with(&page, &caps);
        assert_eq!(text(&p.tree, p.tree.document()), want, "{tail}");
        assert!(elements(&p.tree, "template").is_empty(), "{tail}");
        let h = hits(&p.facts.cut, "open_elements");
        assert!(h[0].skipped > 0, "{tail}: {:?}", h[0]);
    }
}

/// Re-review 4, C2: `<b>` left open under `depth` divs and a `table`, then `x&amp;` `n` times
/// straight in the table. html5ever holds each piece of text back at no cost (one piece per
/// run of text and one per character reference) and inserts them all at `</table>`, each with
/// a walk over the stack to the `b`. A text before earns the allowance the insertion needs.
fn held_back_text(n: usize, piece: &str) -> String {
    format!(
        "<body><p>{}</p><b>{}<table>{}</table>end",
        "w ".repeat(500_000),
        "<div>".repeat(4_000),
        piece.repeat(n)
    )
}

#[test]
fn held_back_table_text_takes_bounded_work() {
    let caps = Caps::default();
    let extra = token_work_bound(&caps);
    // Pieces per repeat: `x`, `&`; and ` x`, `\n`, `&`, ` y`, `\n` (newlines and
    // character references start new tokens, and whitespace alternates with text).
    for (piece, per) in [("x&amp;", 2usize), (" x\n&amp; y\n", 5)] {
        let mut per_byte = Vec::new();
        // Below the cap the pieces are inserted at `</table>`; above it the gate stops the page
        // where the held-back text began.
        for n in [
            caps.max_pending_table_text / per,
            10 * caps.max_pending_table_text / per,
        ] {
            let page = held_back_text(n, piece);
            let (spent, p) = counted(&page, &caps);
            let bound = allowed(&caps, page.len());
            println!(
                "held back {piece:?} x {n}: {} bytes, {spent} steps, allowed {bound}, token bound {extra}, {:?}",
                page.len(),
                p.facts.cut
            );
            assert!(
                spent <= bound + extra,
                "{piece:?} {n}: {spent} over {bound} + {extra}"
            );
            let held = hits(&p.facts.cut, "pending_table_text");
            if n * per <= caps.max_pending_table_text {
                assert!(held.is_empty(), "{:?}", p.facts.cut);
            } else {
                let at = page.find("<table>").unwrap() as u64 + "<table>".len() as u64;
                assert_eq!(held.len(), 1, "{:?}", p.facts.cut);
                assert_eq!(held[0].at, Some(at));
                assert_eq!(held[0].unread, page.len() as u64 - at);
                assert!(!text(&p.tree, p.tree.document()).contains('x'));
            }
            per_byte.push(spent as f64 / page.len() as f64);
        }
        assert!(
            per_byte[1] <= per_byte[0],
            "{piece:?}: {per_byte:?} steps per byte"
        );
    }
}

/// `<body><table>`, then `x&amp;` `n` times and one more `x`: 2n + 1 held-back pieces.
fn table_text_pieces(n: usize) -> String {
    format!("<body><table>{}x</table>end", "x&amp;".repeat(n))
}

#[test]
fn pending_table_text_cap_cuts_both_ways() {
    let caps = Caps::default();
    let max = caps.max_pending_table_text;
    let under = parse_with(&table_text_pieces((max - 1) / 2), &caps);
    assert!(under.facts.cut.is_empty(), "{:?}", under.facts.cut);
    assert!(text(&under.tree, under.tree.document()).ends_with("x&x&xend"));
    let page = table_text_pieces(max.div_ceil(2));
    let over = parse_with(&page, &caps);
    assert_eq!(
        over.facts.cut,
        [CapHit {
            cap: "pending_table_text",
            value: max as u64 + 1,
            max: max as u64,
            at: Some("<body><table>".len() as u64),
            unread: (page.len() - "<body><table>".len()) as u64,
            dropped: 0,
            skipped: 0,
        }],
    );
    assert!(!text(&over.tree, over.tree.document()).contains('x'));
}

/// A broken page from real life: a text of `lines` lines, each with two entities, straight in
/// a table (a lost `<td>`), after a normal table row.
fn text_in_table(lines: usize) -> String {
    let mut s = String::from("<body><table>\n  <tr><td>head</td></tr>\n");
    for i in 0..lines {
        s.push_str(&format!(
            "Line {i} of the text, caf&eacute; and more &ndash; some words to fill it\n"
        ));
    }
    s.push_str("  <tr><td>foot</td></tr>\n</table><p>end</p>");
    s
}

#[test]
fn text_straight_in_a_table_reads_whole() {
    let p = parse(&text_in_table(300));
    assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
    let all = text(&p.tree, p.tree.document());
    assert!(
        all.contains("Line 299 of the text, café and more \u{2013} some"),
        "{all}"
    );
    assert!(all.ends_with("end"));
}

/// Re-review 3, C1: `<i><span>` pairs (Noah's Ark keeps three `i` in the list), a `div` as
/// the furthest block, more pairs, then `</b>`. The adoption agency removes every node
/// between `b` and the `div` from the stack, shifting the nodes above it each time: R x D
/// work in one token. Before the list caps, 16,000 pairs (288 KB) took 1e9 counted steps and
/// the work hit came only after the token, 444 times over the cap at 2.3 MB.
fn adoption_shifts(n: usize) -> String {
    let pairs = "<i><span>".repeat(n);
    format!("<body><b>{pairs}<div>{pairs}</b>")
}

/// Re-review 3, I1: formatting tags whose 4,000-byte values differ only at their end, so the
/// Noah's Ark check compares about 4 KiB with every entry and never removes one.
fn near_equal_b(n: usize) -> String {
    let value = "A".repeat(4_000);
    let mut s = String::from("<body>");
    for i in 0..n {
        s.push_str(&format!("<b x=\"{value}{i:08}\">"));
    }
    s
}

/// The counted work of a parse (sink steps in debug builds, html5ever's steps in every
/// build), its bytes and its facts.
fn counted(page: &str, caps: &Caps) -> (u64, Parsed) {
    let sink = work_steps();
    let parser = parser_steps();
    let p = parse_with(page, caps);
    let sink = sink.map_or(0, |s| work_steps().unwrap() - s);
    (sink + parser_steps() - parser, p)
}

#[test]
fn one_token_takes_bounded_work() {
    let caps = Caps::default();
    let extra = token_work_bound(&caps);
    // With the default caps one token may take at most about 0.8 G steps (doc of
    // `token_work_bound`).
    assert!(extra < 1 << 30, "{extra}");
    type Shape = (&'static str, fn(usize) -> String, [usize; 2], &'static str);
    let shapes: [Shape; 2] = [
        // 1,023 pairs fill the stack to the cap of 4,096 when `</b>` arrives, less the start
        // tags dropped near it, so the costly token runs at the largest stack the gate lets
        // through; at 4 times that the later pairs and the `div` are dropped, so `</b>` finds
        // no furthest block and the page reads to its end.
        ("adoption shifts", adoption_shifts, [1_023, 4_092], "work"),
        ("near-equal b", near_equal_b, [500, 2_000], "work"),
    ];
    for (name, page, sizes, first_cap) in shapes {
        let mut per_byte = Vec::new();
        for n in sizes {
            let page = page(n);
            let (spent, p) = counted(&page, &caps);
            let bound = allowed(&caps, page.len());
            println!(
                "{name} {n}: {} bytes, {spent} steps, allowed {bound}, over by {}, token bound {extra}, {:?}",
                page.len(),
                spent.saturating_sub(bound),
                p.facts.cut
            );
            assert!(
                spent <= bound + extra,
                "{name} {n}: {spent} steps over {bound} + {extra}"
            );
            // The gate stopped once; start tags dropped near a list cap do not stop it.
            let gate: Vec<_> = p
                .facts
                .cut
                .iter()
                .filter(|h| h.cap != "depth" && h.dropped == 0)
                .collect();
            assert!(gate.len() <= 1, "{name} {n}: {:?}", p.facts.cut);
            if n == sizes[0] {
                assert_eq!(gate.len(), 1, "{name} {n}: {:?}", p.facts.cut);
                assert_eq!(gate[0].cap, first_cap, "{name} {n}");
            }
            per_byte.push(spent as f64 / page.len() as f64);
        }
        // Four times the bytes: the work per byte must not grow.
        assert!(
            per_byte[1] <= per_byte[0],
            "{name}: {per_byte:?} steps per byte"
        );
    }
}

/// `<b><div>`, `n` children, `</b>`, repeated: each `</b>` moves the div's children to a new
/// `b` (the sink's `reparent_children`). Every child moved was appended to the div before, and
/// a moved child never goes back under a special element, so the moves stay linear.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn reparented_children_cost_linear_work_in_debug_builds() {
    let caps = Caps::default();
    let mut per_byte = Vec::new();
    for n in [1_000usize, 4_000] {
        let page = format!(
            "<body>{}",
            format!("<b><div>{}</b>", "x<br>".repeat(n)).repeat(20)
        );
        let (spent, p) = counted(&page, &caps);
        assert!(
            p.facts.cut.iter().all(|h| h.cap == "depth"),
            "{n}: {:?}",
            p.facts.cut
        );
        per_byte.push(spent as f64 / page.len() as f64);
    }
    println!("reparented children: {per_byte:?} steps per byte");
    assert!(per_byte[1] <= per_byte[0] * 1.1, "{per_byte:?}");
}

#[test]
fn a_lifted_node_names_the_element_it_came_from() {
    let caps = Caps {
        max_depth: 8,
        ..Caps::default()
    };
    let html = format!(
        "{}<style>.x{{display:none}}</style><p>y</p>",
        "<div>".repeat(20)
    );
    let p = parse_with(&html, &caps);
    let tree = &p.tree;
    let style = elements(tree, "style")[0];
    let lifted: Vec<NodeId> = walk(tree)
        .into_iter()
        .map(|(id, _)| id)
        .filter(|&id| tree.lifted_from(id) == Some(style))
        .collect();
    assert_eq!(lifted.len(), 1, "{}", dump(tree));
    assert!(matches!(tree.kind(lifted[0]), NodeKind::Text(t) if t.contains("display:none")));
    assert_eq!(tree.lifted_from(elements(tree, "body")[0]), None);
}
