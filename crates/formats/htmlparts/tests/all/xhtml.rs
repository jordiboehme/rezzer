// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! XHTML through xml5ever with the html5ever fallback (spec 4.3): the prolog, the parser
//! choice, the internal subset, the shared work budget, and the caps of the XML path.

use htmlparts::{
    CapHit, Caps, NodeId, NodeKind, Ns, Parsed, ParserUsed, Prolog, Tree, WORK_ALLOWANCE,
    parse_html, parse_page, prolog, wants_xml, work_steps, xml_parser_steps, xml_token_work_bound,
};

const XHTML: &str = "http://www.w3.org/1999/xhtml";

fn page(xml: &str) -> (Parsed, ParserUsed) {
    parse_page(xml, true, &Caps::default(), &mut || true)
}

fn walk(tree: &Tree) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![tree.document()];
    while let Some(id) = stack.pop() {
        out.push(id);
        let mut kids = tree.children(id).to_vec();
        if let Some(e) = tree.element(id) {
            kids.extend(e.template);
        }
        stack.extend(kids.into_iter().rev());
    }
    out
}

fn elements(tree: &Tree, local: &str) -> Vec<NodeId> {
    walk(tree)
        .into_iter()
        .filter(|&id| tree.element(id).is_some_and(|e| e.local == local))
        .collect()
}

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

fn hits<'a>(cut: &'a [CapHit], cap: &str) -> Vec<&'a CapHit> {
    cut.iter().filter(|h| h.cap == cap).collect()
}

fn xhtml_doc(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"{XHTML}\"><head><title>t</title></head><body>{body}</body></html>\n"
    )
}

#[test]
fn self_closing_anchor_in_xhtml_does_not_swallow_the_text() {
    let doc = xhtml_doc("<p><a id=\"x\"/>Text after the anchor</p><p>Second</p>");
    let (p, used) = page(&doc);
    assert_eq!(used, ParserUsed::Xml);
    assert_eq!(used.name(), "xml");
    let a = elements(&p.tree, "a");
    assert_eq!(a.len(), 1);
    assert!(p.tree.children(a[0]).is_empty(), "the anchor is empty");
    assert_eq!(p.tree.element(a[0]).unwrap().ns, Ns::Html);
    let ps = elements(&p.tree, "p");
    assert_eq!(text(&p.tree, ps[0]), "Text after the anchor");
    // The same page through html5ever: the anchor stays open and takes the text.
    let (h, used) = parse_page(&doc, false, &Caps::default(), &mut || true);
    assert_eq!(used, ParserUsed::Html);
    let a = elements(&h.tree, "a");
    assert!(text(&h.tree, a[0]).contains("Text after the anchor"));
}

#[test]
fn not_well_formed_xhtml_is_read_as_html_with_the_error_count() {
    let doc = xhtml_doc("<p>One<br>Two</p><p>Three &nbsp; four</p>");
    let (p, used) = page(&doc);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
    assert_eq!(used.name(), "xml-then-html");
    let body = elements(&p.tree, "body")[0];
    assert_eq!(text(&p.tree, body).trim_end(), "OneTwoThree \u{a0} four");
    assert_eq!(elements(&p.tree, "br").len(), 1);
    // A truncated page: elements left open at the end are one error.
    let cut = &doc[..doc.find("Two").unwrap()];
    let (p, used) = page(cut);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
    assert_eq!(text(&p.tree, elements(&p.tree, "body")[0]), "One");
    // One tag with three undeclared prefixes: three errors in the token that stops the read,
    // none from the tokens after it.
    let doc = xhtml_doc("<p a:x=\"1\" b:y=\"2\" c:z=\"3\">t</p><q>u</r>");
    let (_, used) = page(&doc);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 3 });
}

#[test]
fn xhtml_doctype_without_xml_evidence_uses_html5ever() {
    let doc = format!(
        "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Strict//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-strict.dtd\">\n<html xmlns=\"{XHTML}\"><head><title>t</title></head><body><p>a<br>b&nbsp;c</p></body></html>"
    );
    let p = prolog(&doc);
    assert!(p.xhtml_root && p.html_root && !p.xml_declaration);
    assert_eq!(p.doctype.as_deref(), Some("html"));
    assert!(!wants_xml(&p, None, "page.html"));
    assert!(!wants_xml(
        &p,
        Some("text/html; charset=utf-8"),
        "page.xhtml"
    ));
    assert!(wants_xml(
        &p,
        Some("Application/XHTML+XML ; charset=utf-8"),
        "page.html"
    ));
    assert!(wants_xml(&p, None, "PAGE.XHT"));
    let (parsed, used) = parse_page(
        &doc,
        wants_xml(&p, None, "page.html"),
        &Caps::default(),
        &mut || true,
    );
    assert_eq!(used, ParserUsed::Html);
    assert_eq!(used.name(), "html");
    assert_eq!(elements(&parsed.tree, "br").len(), 1);
    // With an XML declaration the same root is read as XML.
    let decl = format!("<?xml version='1.0' encoding='ISO-8859-1'?>{doc}");
    let p = prolog(&decl);
    assert!(p.xml_declaration);
    assert_eq!(p.xml_encoding.as_deref(), Some("ISO-8859-1"));
    assert!(wants_xml(&p, Some("text/html"), "page.html"));
    // An HTML root without the XHTML namespace is never read as XML.
    let plain = prolog("<?xml version=\"1.0\"?><html><body/></html>");
    assert!(plain.html_root && !plain.xhtml_root);
    assert!(!wants_xml(&plain, Some("application/xhtml+xml"), "a.xhtml"));
}

#[test]
fn prefixed_xhtml_root_is_an_xhtml_root() {
    let p = prolog(&format!(
        "<?xml version=\"1.0\"?>\n<h:html xmlns:h=\"{XHTML}\"><h:body/></h:html>"
    ));
    assert!(p.html_root && p.xhtml_root);
    let p = prolog("<h:html><h:body/></h:html>");
    assert!(!p.html_root && !p.xhtml_root);
    let p = prolog("<x:html xmlns:x=\"urn:other\"/>");
    assert!(!p.html_root && !p.xhtml_root);
    let p = prolog("<body>x</body>");
    assert_eq!(p, Prolog::default());
}

fn laughs(xhtml: bool) -> String {
    let mut subset = String::from("[\n<!ENTITY lol \"lol\">\n");
    for i in 1..=9 {
        let prev = if i == 1 {
            "lol".to_string()
        } else {
            format!("lol{}", i - 1)
        };
        subset.push_str(&format!(
            "<!ENTITY lol{i} \"{}\">\n",
            format!("&{prev};").repeat(10)
        ));
    }
    subset.push(']');
    let root = if xhtml {
        format!("<html xmlns=\"{XHTML}\">")
    } else {
        "<html>".to_string()
    };
    let decl = if xhtml {
        "<?xml version=\"1.0\"?>\n"
    } else {
        ""
    };
    format!("{decl}<!DOCTYPE html {subset}>\n{root}<body><p>&lol9;</p></body></html>")
}

#[test]
fn billion_laughs_subset_stays_literal() {
    for xhtml in [true, false] {
        let doc = laughs(xhtml);
        let pr = prolog(&doc);
        assert!(pr.internal_subset.is_some(), "xhtml {xhtml}");
        let (p, used) = parse_page(&doc, xhtml, &Caps::default(), &mut || true);
        assert!(p.facts.subset_dropped, "xhtml {xhtml} {used:?}");
        let ps = elements(&p.tree, "p");
        assert_eq!(text(&p.tree, ps[0]), "&lol9;", "xhtml {xhtml} {used:?}");
        assert!(p.tree.len() < 100, "xhtml {xhtml}: {} nodes", p.tree.len());
        // Nothing of the subset reached the tree: no text holds an entity declaration.
        let body = elements(&p.tree, "body")[0];
        assert!(!text(&p.tree, body).contains("ENTITY"));
        assert_eq!(p.facts.doctype.as_deref(), Some("html"));
    }
    // Without a subset nothing is dropped.
    let (p, _) = page(&xhtml_doc("<p>x</p>"));
    assert!(!p.facts.subset_dropped);
}

#[test]
fn a_tick_stop_keeps_the_xml_read() {
    let doc = xhtml_doc(&"<p>para</p>".repeat(200));
    let caps = Caps {
        chunk_bytes: 256,
        ..Caps::default()
    };
    let mut ticks = 0;
    let (p, used) = parse_page(&doc, true, &caps, &mut || {
        ticks += 1;
        ticks < 3
    });
    assert_eq!(used, ParserUsed::Xml, "a stop is no XML error");
    assert!(p.stopped);
    assert!(!elements(&p.tree, "p").is_empty());
}

#[test]
fn a_work_freeze_keeps_the_xml_read() {
    // Distinct names nested 2,000 deep: every end tag walks the stack from its bottom and
    // every start tag looks its namespace up through every scope.
    let n = 2000;
    let mut body = String::new();
    for i in 0..n {
        body.push_str(&format!("<d{i}>"));
    }
    for i in (0..n).rev() {
        body.push_str(&format!("</d{i}>"));
    }
    let (p, used) = page(&xhtml_doc(&body));
    assert_eq!(
        used,
        ParserUsed::Xml,
        "a cap is no XML error: {:?}",
        p.facts.cut
    );
    assert_eq!(hits(&p.facts.cut, "work").len(), 1, "{:?}", p.facts.cut);
}

#[test]
fn a_truncated_large_page_falls_back_with_all_its_text() {
    // About 2 MB of plain XHTML, cut before its end tags: the XML read costs a few steps per
    // byte, and the fallback still has the rest of the page's budget.
    let para = "<p class=\"c\">Some words of text in a paragraph.</p>\n";
    let n = 2_000_000 / para.len();
    let full = xhtml_doc(&para.repeat(n));
    let cut = &full[..full.rfind("</body>").unwrap()];
    let (p, used) = page(cut);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
    assert!(hits(&p.facts.cut, "work").is_empty(), "{:?}", p.facts.cut);
    assert_eq!(elements(&p.tree, "p").len(), n);
}

/// A page whose XML read is valid up to an error at its very end: the fallback's work and
/// the XML work share one budget.
#[test]
fn both_parses_share_one_work_budget() {
    let mut body = String::new();
    for i in 0..300 {
        body.push_str(&format!("<s{i}><b>x</b>"));
    }
    for i in (0..300).rev() {
        body.push_str(&format!("</s{i}>"));
    }
    body.push_str("<p>end</q>");
    let doc = xhtml_doc(&body);
    let with = |w: u64| Caps {
        max_work_per_byte: w,
        ..Caps::default()
    };
    let cut = |w: u64, xml: bool| {
        let (p, used) = parse_page(&doc, xml, &with(w), &mut || true);
        (!hits(&p.facts.cut, "work").is_empty(), used)
    };
    // The smallest per-byte cap that reads the page through the fallback without a cut.
    let (mut lo, mut hi) = (1u64, 1u64 << 20);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if cut(mid, true).0 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let both = lo;
    assert!(both > 1);
    assert_eq!(cut(both, true).1, ParserUsed::XmlThenHtml { errors: 1 });
    assert!(cut(both - 1, true).0);
    // The HTML read alone fits in a smaller cap: the XML work counted against the fallback.
    assert!(
        !cut(both - 1, false).0,
        "the HTML read alone needs {both} too"
    );
}

#[test]
fn xml_prefix_cap_cuts_both_ways() {
    let doc = |p: &str| {
        xhtml_doc(&format!(
            "<x xmlns:{p}=\"urn:x\"><{p}:y {p}:a=\"1\">t</{p}:y></x>"
        ))
    };
    let caps = Caps::default();
    assert_eq!(caps.max_xml_prefix_bytes, 32);
    // The longest real prefix measured (ODF's `presentation`, see the cap's reason) reads as
    // XML with the default cap.
    let (p, used) = parse_page(&doc("presentation"), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
    assert!(hits(&p.facts.cut, "xml_prefix_bytes").is_empty());
    // At the cap it still reads as XML; one byte over, the page is read as HTML.
    let (_, used) = parse_page(&doc(&"p".repeat(32)), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
    let (p, used) = parse_page(&doc(&"p".repeat(33)), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
    let h = hits(&p.facts.cut, "xml_prefix_bytes");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    assert_eq!((h[0].value, h[0].max), (33, 32));
    // A declared prefix is a scope key too: over the cap in `xmlns:NAME` alone.
    let decl = |n: usize| xhtml_doc(&format!("<x xmlns:{}=\"urn:x\">t</x>", "q".repeat(n)));
    let (_, used) = parse_page(&decl(33), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
    let (_, used) = parse_page(&decl(32), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
}

#[test]
fn xml_open_elements_cap_cuts_both_ways() {
    let deep = |n: usize| xhtml_doc(&format!("{}t{}", "<d>".repeat(n), "</d>".repeat(n)));
    let caps = Caps {
        max_open_elements: 40,
        max_work_per_byte: 1 << 30,
        ..Caps::default()
    };
    // html, body and 38 d: 40 open elements, within the cap.
    let (p, used) = parse_page(&deep(38), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
    assert!(
        hits(&p.facts.cut, "open_elements").is_empty(),
        "{:?}",
        p.facts.cut
    );
    let (p, used) = parse_page(&deep(39), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
    let h = hits(&p.facts.cut, "open_elements");
    assert_eq!(h.len(), 1, "{:?}", p.facts.cut);
    assert!(h[0].unread > 0);
}

#[test]
fn tag_attrs_cap_holds_on_the_xml_path() {
    let tag = |k: usize| {
        let attrs: String = (0..k).map(|i| format!(" a{i}=\"v\"")).collect();
        xhtml_doc(&format!("<p{attrs}>t</p>"))
    };
    let caps = Caps {
        max_tag_attrs: 10,
        ..Caps::default()
    };
    let (p, used) = parse_page(&tag(10), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml);
    assert!(hits(&p.facts.cut, "tag_attrs").is_empty());
    let (p, used) = parse_page(&tag(11), true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::Xml, "a cap is no XML error");
    assert_eq!(
        hits(&p.facts.cut, "tag_attrs").len(),
        1,
        "{:?}",
        p.facts.cut
    );
}

/// Counted steps of one XML-path parse: xml5ever's counter in every build, plus the sink's in
/// a debug build.
fn counted(doc: &str, caps: &Caps) -> (u64, Parsed, ParserUsed) {
    let x = xml_parser_steps();
    let s = work_steps().unwrap_or(0);
    let (p, used) = parse_page(doc, true, caps, &mut || true);
    let steps = (xml_parser_steps() - x) + (work_steps().unwrap_or(0) - s);
    (steps, p, used)
}

fn allowed(caps: &Caps, bytes: usize) -> u64 {
    caps.max_work_per_byte * bytes as u64 + WORK_ALLOWANCE
}

/// B1: every tag looks its namespace up through every open scope. Past the cut, the counted
/// steps per byte do not grow with the input, and the cut is where it should be: the work cap
/// with default caps, the open element cap with a small one and a large work cap.
#[test]
fn deep_nesting_is_cut_and_stays_linear() {
    for (caps, cap) in [
        (Caps::default(), "work"),
        (
            Caps {
                max_open_elements: 300,
                max_work_per_byte: 1 << 20,
                ..Caps::default()
            },
            "open_elements",
        ),
    ] {
        let mut per_byte = Vec::new();
        for n in [20_000usize, 80_000] {
            let doc = xhtml_doc(&"<a>".repeat(n));
            let (steps, p, used) = counted(&doc, &caps);
            assert_eq!(used, ParserUsed::Xml);
            assert_eq!(
                hits(&p.facts.cut, cap).len(),
                1,
                "{cap} {n}: {:?}",
                p.facts.cut
            );
            assert!(steps <= allowed(&caps, doc.len()) + xml_token_work_bound(&caps));
            per_byte.push(steps as f64 / doc.len() as f64);
        }
        assert!(per_byte[1] <= per_byte[0] * 1.05, "{cap}: {per_byte:?}");
    }
}

/// B2: an end tag walks the stack of open elements from its bottom. Distinct names keep the
/// page well-formed, so every end tag walks; the work cap stops it, and the steps per byte do
/// not grow. An unmatched end tag stops the XML read at its first error.
#[test]
fn end_tag_walks_are_cut_and_stay_linear() {
    let caps = Caps::default();
    let mut per_byte = Vec::new();
    for n in [3_000usize, 12_000] {
        let mut body = String::new();
        for i in 0..n {
            body.push_str(&format!("<e{i}>"));
        }
        for i in (0..n).rev() {
            body.push_str(&format!("</e{i}>"));
        }
        let doc = xhtml_doc(&body);
        let (steps, p, used) = counted(&doc, &caps);
        assert_eq!(used, ParserUsed::Xml);
        assert_eq!(
            hits(&p.facts.cut, "work").len(),
            1,
            "{n}: {:?}",
            p.facts.cut
        );
        per_byte.push(steps as f64 / doc.len() as f64);
    }
    assert!(per_byte[1] <= per_byte[0] * 1.05, "{per_byte:?}");
    let unmatched = xhtml_doc(&format!("{}{}", "<a>".repeat(500), "</b>".repeat(50_000)));
    let (_, _, used) = counted(&unmatched, &caps);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 });
}

/// T1 and T2: the tokenizer compares every attribute with the earlier ones, and moves every
/// attribute for each namespace declaration. A tag over `max_tag_attrs` never reaches it; at
/// the cap the steps per byte do not grow with the number of tags.
#[test]
fn many_attributes_are_cut_and_stay_linear() {
    let caps = Caps::default();
    for decl in [false, true] {
        let attr = |i: usize| {
            if decl {
                format!(" xmlns:n{i}=\"urn:{i}\"")
            } else {
                format!(" a{i}=\"v\"")
            }
        };
        for k in [1_000usize, 4_000] {
            let attrs: String = (0..k).map(attr).collect();
            let doc = xhtml_doc(&format!("<p{attrs}>t</p>"));
            let (steps, p, _) = counted(&doc, &caps);
            assert_eq!(hits(&p.facts.cut, "tag_attrs").len(), 1, "decl {decl} {k}");
            assert!(
                steps < 20_000,
                "decl {decl} {k}: {steps} steps before the tag"
            );
        }
        let mut per_byte = Vec::new();
        for tags in [20usize, 80] {
            let attrs: String = (0..256).map(attr).collect();
            let doc = xhtml_doc(&format!("<p{attrs}>t</p>").repeat(tags));
            let (steps, p, used) = counted(&doc, &caps);
            assert!(hits(&p.facts.cut, "tag_attrs").is_empty(), "decl {decl}");
            assert!(matches!(
                used,
                ParserUsed::Xml | ParserUsed::XmlThenHtml { .. }
            ));
            per_byte.push(steps as f64 / doc.len() as f64);
        }
        assert!(
            per_byte[1] <= per_byte[0] * 1.05,
            "decl {decl}: {per_byte:?}"
        );
    }
}

#[test]
fn xml_token_work_bound_is_a_constant_of_the_caps() {
    let caps = Caps::default();
    let bound = xml_token_work_bound(&caps);
    let small = xml_token_work_bound(&Caps {
        max_open_elements: 64,
        ..Caps::default()
    });
    assert!(small < bound);
    // Pinned, so a change to the formula is seen in review.
    assert_eq!(bound, 1_148_909_816);
}

#[test]
fn html_parse_is_unchanged_by_the_page_entry() {
    let doc = "<!doctype html><p>a<b>b</p>c";
    let a = parse_html(doc, &Caps::default(), &mut || true);
    let (b, used) = parse_page(doc, false, &Caps::default(), &mut || true);
    assert_eq!(used, ParserUsed::Html);
    assert_eq!(a.tree.len(), b.tree.len());
    assert_eq!(a.facts, b.facts);
}

/// Found by the fuzz target: the sink copies an attribute's prefix and colon too, so the debug
/// check of one token counts them as the token's own bytes. Under the fuzz target's small caps
/// the slack of the bound did not cover them.
#[test]
fn prefixed_attribute_copies_are_within_the_token_bound() {
    let data: &[u8] = &[
        0x3c, 0x24, 0x04, 0x3a, 0x88, 0x0d, 0x3c, 0x3a, 0x3c, 0xb1, 0xd2, 0x0d, 0x3c, 0x3f, 0x04,
        0x3a, 0x88, 0x0d, 0x0d, 0x0d, 0x3c, 0x3c, 0x3c, 0xb1, 0x3a, 0xd2, 0x3c, 0x3e, 0x3c, 0x3c,
        0x3a, 0x00, 0x3a, 0x3f,
    ];
    let text = String::from_utf8_lossy(data);
    let caps = Caps {
        max_nodes: 300,
        max_depth: 12,
        max_attrs: 4,
        max_attr_bytes: 32,
        max_data_url_bytes: 64,
        chunk_bytes: 17,
        max_tag_attrs: 8,
        max_formatting_attrs: 2,
        max_formatting_attr_bytes: 16,
        max_work_per_byte: 8,
        max_open_elements: 24,
        max_formatting_entries: 6,
        max_pending_table_text: 5,
        max_xml_prefix_bytes: 6,
        max_label_bytes: 8,
        max_css_bytes: 256,
        max_css_rules: 8,
        max_import_depth: 2,
        max_css_depth: 4,
        max_css_parts: 3,
        max_css_bucket: 4,
        max_css_keys: 4,
        max_css_checks: 16,
        max_col_span: 4,
        max_row_span: 4,
        max_links: 4,
        max_internal_links: 4,
        max_link_bytes: 64,
        max_address_bytes: 256,
        max_caption_bytes: 256,
        max_svg_bytes: 256,
        max_meta: 2,
        max_value_chars: 8,
        max_forms: 2,
        max_fields: 2,
        max_options: 2,
        max_json_ld_bytes: 64,
        max_json_ld_blocks: 2,
        max_json_depth: 2,
        max_json_ld_raw_bytes: 8,
        max_entities: 2,
        max_properties: 2,
        max_entity_bytes: 64,
        max_items: 2,
        max_itemref_steps: 2,
        max_item_text_nodes: 2,
    };
    let (_, used) = parse_page(&text, true, &caps, &mut || true);
    assert_ne!(used, ParserUsed::Html);
    // A plain shape of the same: a root with prefixed attributes under small caps.
    let doc = "<r p:a=\"1\" q:b=\"2\" s:c=\"3\" t:d=\"4\"/>";
    let (_, used) = parse_page(doc, true, &caps, &mut || true);
    assert_eq!(used, ParserUsed::XmlThenHtml { errors: 4 });
}

/// XML 1.0 allows every character of its `Char` production as a character reference
/// (#x9, #xA, #xD, #x20-#xD7FF, #xE000-#xFFFD, #x10000-#x10FFFF): such a page is well-formed and
/// reads as XML, with the referenced character itself (no HTML replacement of C1 controls).
/// Anything outside is an error, and the page is read as HTML.
#[test]
fn character_references_follow_xml_char() {
    for (reference, ch) in [
        ("&#x0D;", '\r'),
        ("&#x9;", '\t'),
        ("&#xA;", '\n'),
        ("&#x85;", '\u{85}'),
        ("&#x80;", '\u{80}'),
        ("&#xD7FF;", '\u{D7FF}'),
        ("&#xE000;", '\u{E000}'),
        ("&#xFFFD;", '\u{FFFD}'),
        ("&#x10FFFF;", '\u{10FFFF}'),
        ("&#13;", '\r'),
    ] {
        let doc = xhtml_doc(&format!("<p title=\"a{reference}b\">a{reference}b</p>"));
        let (p, used) = page(&doc);
        assert_eq!(used, ParserUsed::Xml, "{reference}");
        let para = elements(&p.tree, "p")[0];
        assert_eq!(text(&p.tree, para), format!("a{ch}b"), "{reference}");
        assert_eq!(p.tree.attr(para, "title"), Some(format!("a{ch}b").as_str()));
    }
    for reference in [
        "&#x0;",
        "&#x1;",
        "&#x1F;",
        "&#xFFFE;",
        "&#xFFFF;",
        "&#xD800;",
        "&#xDFFF;",
        "&#x110000;",
    ] {
        let doc = xhtml_doc(&format!("<p>a{reference}b</p>"));
        let (_, used) = page(&doc);
        assert_eq!(used, ParserUsed::XmlThenHtml { errors: 1 }, "{reference}");
    }
}
