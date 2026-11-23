// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The capped tree built through html5ever: what is kept, what is counted, and that every cap
//! holds on both sides of its value.

use htmlparts::{
    CapHit, Caps, NodeId, NodeKind, Ns, Parsed, Tree, WORK_ALLOWANCE, parse_html, work_steps,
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
            NodeKind::ProcessingInstruction => "<?pi?>".to_owned(),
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
    assert_eq!(kids.len(), 15 + 1 + 1 + 1, "15 divs, the text, b, the text");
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
    assert_eq!(WORK_ALLOWANCE, 1 << 16);
}

/// Work steps of one parse; `None` in a release build, which does not count them.
fn steps_of(html: &str, caps: &Caps) -> Option<(u64, Parsed)> {
    let before = work_steps()?;
    let parsed = parse_with(html, caps);
    Some((work_steps()? - before, parsed))
}

fn skip_in_release(test: &str) -> bool {
    if work_steps().is_none() {
        println!("SKIP {test}: work steps are counted in debug builds only");
        return true;
    }
    false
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
    if skip_in_release("work_cap_cuts_both_ways") {
        return;
    }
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
    if skip_in_release("kept_text_is_an_in_order_prefix_after_a_work_freeze") {
        return;
    }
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

/// The hostile shapes of spec section 21. Before the work cap, nested divs and misnested
/// `<a><b>` took work growing with the square of the input (100,000 divs: 1.0e10 steps,
/// 20,002 per byte, 41 s in a debug build) because html5ever's scope checks walk its whole
/// stack of open elements. With the cap, the work is at most `max_work_per_byte` per byte
/// plus the allowance at every size, so it grows linearly.
#[test]
fn hostile_shapes_take_bounded_counted_work() {
    if skip_in_release("hostile_shapes_take_bounded_counted_work") {
        return;
    }
    let caps = Caps::default();
    for n in [10_000usize, 100_000] {
        let shapes = [
            ("nested div", "<div>".repeat(n), true),
            ("nested table", "<table><tr><td>".repeat(n), false),
            ("misnested a b", misnested(n), true),
        ];
        for (name, page, closes) in shapes {
            let (steps, p) = steps_of(&page, &caps).unwrap();
            let bound = caps.max_work_per_byte * page.len() as u64 + WORK_ALLOWANCE;
            assert!(steps <= bound, "{name} {n}: {steps} steps over {bound}");
            assert_eq!(
                !hits(&p.facts.cut, "work").is_empty(),
                closes,
                "{name} {n}: {:?}",
                p.facts.cut
            );
            for (id, depth) in walk(&p.tree) {
                assert!(
                    depth <= caps.max_depth,
                    "{name} {n}: node {id:?} at {depth}"
                );
            }
            assert!(text(&p.tree, p.tree.document()).len() <= page.len());
        }
    }
    // Nested tables are linear in html5ever already (each cell is a scope boundary): pinned
    // at the ratio measured 2026-11-23, 1.80 steps per byte at both sizes.
    let page = "<table><tr><td>".repeat(10_000);
    let (steps, _) = steps_of(&page, &caps).unwrap();
    assert!(
        steps * 100 <= 185 * page.len() as u64,
        "{steps} steps for {} bytes",
        page.len()
    );
}
