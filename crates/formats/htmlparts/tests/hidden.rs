// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hidden check: what the author hid is left out, counted and named; what is not content
//! is left out silently; what must never be lost is kept.

use htmlparts::{
    Caps, Hidden, NodeId, NodeKind, ScopedSheet, Tree, hidden, parse_html, style_sheet, work_steps,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn sheet(css: &str, scope: Option<NodeId>) -> ScopedSheet {
    ScopedSheet {
        sheet: style_sheet(css, &Caps::default()).0,
        scope,
        noframes: false,
    }
}

fn check(tree: &Tree, sheets: &[ScopedSheet]) -> Hidden {
    hidden(tree, sheets, &|_| false)
}

/// Every node reachable from the document, shadow roots included, in pre-order.
fn nodes(tree: &Tree) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![tree.document()];
    while let Some(id) = stack.pop() {
        out.push(id);
        let mut next = tree.children(id).to_vec();
        if let Some(e) = tree.element(id) {
            next.extend(e.shadow);
        }
        stack.extend(next.into_iter().rev());
    }
    out
}

/// The element with this `id` attribute.
fn by_id(tree: &Tree, id: &str) -> NodeId {
    nodes(tree)
        .into_iter()
        .find(|&n| tree.attr(n, "id") == Some(id))
        .unwrap_or_else(|| panic!("no element with id {id}"))
}

fn first(tree: &Tree, local: &str) -> NodeId {
    nodes(tree)
        .into_iter()
        .find(|&n| tree.element(n).is_some_and(|e| e.local == local))
        .unwrap_or_else(|| panic!("no {local}"))
}

/// The text node holding this text.
fn text_node(tree: &Tree, needle: &str) -> NodeId {
    nodes(tree)
        .into_iter()
        .find(|&n| matches!(tree.kind(n), NodeKind::Text(t) if t.contains(needle)))
        .unwrap_or_else(|| panic!("no text {needle}"))
}

/// The shadow root of the element with this id.
fn shadow_of(tree: &Tree, id: &str) -> NodeId {
    tree.element(by_id(tree, id))
        .and_then(|e| e.shadow)
        .expect("a shadow root")
}

/// Asserts that the element `id` and every node below it are hidden.
fn all_hidden(tree: &Tree, h: &Hidden, id: NodeId) {
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        assert!(h.is_hidden(n), "{:?} under {id:?} is shown", tree.kind(n));
        stack.extend(tree.children(n));
    }
}

// Author-hidden: counted and named.

#[test]
fn hidden_attribute_hides_counts_and_names() {
    let t = tree("<p>Shown</p><div id=h hidden><p>Secret   plan\n here</p></div><p>After</p>");
    let h = check(&t, &[]);
    all_hidden(&t, &h, by_id(&t, "h"));
    assert!(!h.is_hidden(text_node(&t, "Shown")));
    assert!(!h.is_hidden(text_node(&t, "After")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Secret plan here"));
}

#[test]
fn until_found_is_kept() {
    let t = tree(
        "<div id=a hidden=until-found>Find me</div><div id=b HIDDEN=\"Until-Found\">Too</div>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(by_id(&t, "a")));
    assert!(!h.is_hidden(by_id(&t, "b")));
    assert_eq!(h.count(), 0);
    assert_eq!(h.first_hidden_text(), None);
    // A sheet rule on `[hidden]` still matches the attribute, as in a browser.
    let h = check(&t, &[sheet("[hidden]{display:none}", None)]);
    assert!(h.is_hidden(by_id(&t, "a")));
    assert_eq!(h.count(), 2);
}

#[test]
fn inline_style_hides() {
    let t = tree(
        "<p id=a style=\"display: none\">One</p><p id=b style=\"visibility:hidden\">Two</p>\
         <p id=c style=\"display:block\">Three</p>",
    );
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "a")));
    assert!(h.is_hidden(by_id(&t, "b")));
    assert!(!h.is_hidden(by_id(&t, "c")));
    assert_eq!(h.count(), 2);
    assert_eq!(h.first_hidden_text().as_deref(), Some("One"));
}

#[test]
fn sheet_rule_hides() {
    let t = tree("<div class=\"x gone\" id=a>Gone</div><div class=x id=b>Here</div>");
    let h = check(&t, &[sheet(".gone{display:none}", None)]);
    assert!(h.is_hidden(by_id(&t, "a")));
    assert!(!h.is_hidden(by_id(&t, "b")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Gone"));
}

#[test]
fn closed_dialog_is_hidden_and_an_open_one_is_not() {
    let t = tree("<dialog id=c>Accept cookies?</dialog><dialog id=o open>Open one</dialog>");
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "c")));
    assert!(!h.is_hidden(by_id(&t, "o")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Accept cookies?"));
}

#[test]
fn noembed_is_hidden() {
    let t = tree("<p>x</p><noembed id=n>No plugin</noembed>");
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "n")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("No plugin"));
}

#[test]
fn noframes_is_hidden_outside_a_frameset_page() {
    let t = tree("<body><p>x</p><noframes id=n>Use frames</noframes></body>");
    let h = check(&t, &[]);
    assert!(h.is_hidden(first(&t, "noframes")));
    assert_eq!(h.count(), 1);
}

#[test]
fn noframes_is_kept_in_a_frameset_page() {
    let t = tree(
        "<html><frameset><frame src=a.html></frameset><noframes><p>Only text</p></noframes></html>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(first(&t, "noframes")));
    assert_eq!(h.count(), 0);
}

#[test]
fn unassigned_slot_children_are_hidden() {
    let t = tree(
        "<my-card id=host><template shadowrootmode=open><slot name=title></slot></template>\
         <span slot=title id=in>Title</span><span slot=other id=out>Lost</span>Loose text \
         </my-card>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(by_id(&t, "in")));
    assert!(h.is_hidden(by_id(&t, "out")));
    assert!(
        h.is_hidden(text_node(&t, "Loose")),
        "no unnamed slot: text is unassigned"
    );
    assert_eq!(h.count(), 2);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Lost"));
    // With an unnamed slot the loose text is assigned to it.
    let t = tree(
        "<my-card id=host><template shadowrootmode=open><slot name=title></slot><slot></slot>\
         </template><span slot=title>Title</span>Loose text</my-card>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(text_node(&t, "Loose")));
    assert_eq!(h.count(), 0);
}

#[test]
fn a_child_assigned_to_a_hidden_slot_is_hidden() {
    let t = tree(
        "<my-card id=host><template shadowrootmode=open><div hidden><slot></slot></div>\
         </template><span id=in>Inside</span></my-card>",
    );
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "in")));
    assert_eq!(h.count(), 2, "the hidden div and the child it holds back");
}

#[test]
fn slots_of_a_nested_shadow_root_do_not_count_for_the_outer_host() {
    let t = tree(
        "<outer-el id=host><template shadowrootmode=open><inner-el>\
         <template shadowrootmode=open><slot></slot></template></inner-el></template>\
         <span id=light>Light</span></outer-el>",
    );
    let h = check(&t, &[]);
    assert!(
        h.is_hidden(by_id(&t, "light")),
        "the outer shadow tree has no slot"
    );
}

#[test]
fn outer_hidden_element_is_counted_once() {
    let t = tree("<div hidden><p hidden>a</p><dialog>b</dialog></div><section hidden>c</section>");
    let h = check(&t, &[]);
    assert_eq!(h.count(), 2);
    assert_eq!(h.first_hidden_text().as_deref(), Some("a b"));
}

#[test]
fn the_first_named_passage_is_the_first_with_text() {
    let t = tree("<div hidden></div><div hidden> \n </div><div hidden>Named</div>");
    let h = check(&t, &[]);
    assert_eq!(h.count(), 3);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Named"));
}

#[test]
fn the_first_passage_is_cut_at_80_characters() {
    let eighty = "\u{e9}".repeat(80);
    let t = tree(&format!("<div hidden>{eighty}</div>"));
    let h = check(&t, &[]);
    assert_eq!(h.first_hidden_text().as_deref(), Some(eighty.as_str()));
    let t = tree(&format!("<div hidden>{eighty}x</div>"));
    let h = check(&t, &[]);
    assert_eq!(
        h.first_hidden_text(),
        Some(format!("{eighty}...")),
        "81 characters are cut"
    );
    // Words from several text nodes, one space between them.
    let t = tree("<div hidden><b>one</b><i>two</i>\n\nthree</div>");
    assert_eq!(
        check(&t, &[]).first_hidden_text().as_deref(),
        Some("one two three")
    );
}

// Not content: left out, never counted, never named.

#[test]
fn head_and_script_are_neither_counted_nor_named() {
    let t = tree(
        "<head><title>Title</title><script>token='HEADSECRET'</script></head>\
         <body><script>var s='BODYSECRET'</script><p>Text</p>\
         <div hidden><script>var t='INNERSECRET'</script>Visible name</div></body>",
    );
    let h = check(&t, &[]);
    assert!(h.is_hidden(first(&t, "head")));
    assert!(h.is_hidden(first(&t, "script")));
    assert!(h.is_hidden(text_node(&t, "BODYSECRET")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Visible name"));
    // A hidden passage holding only a script is counted but has no name.
    let t = tree("<div hidden><script>var t='ONLYSECRET'</script></div>");
    let h = check(&t, &[]);
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text(), None);
    // A page with only head content and scripts has nothing hidden to report.
    let t = tree("<head><style>p{}</style></head><body><script>x()</script><p>a</p></body>");
    let h = check(&t, &[]);
    assert_eq!((h.count(), h.first_hidden_text()), (0, None));
}

#[test]
fn other_elements_that_are_not_content() {
    let t = tree(
        "<p>a</p><style>.q{}</style><template id=tp><p>Clone me</p></template>\
         <input type=HIDDEN id=hi value=tok><object><param id=pa name=x value=y></object>\
         <datalist id=dl><option>Opt</option></datalist><map><area id=ar></map>\
         <ruby>X<rp id=rp>(</rp><rt>x</rt><rp>)</rp></ruby>",
    );
    let h = check(&t, &[]);
    for id in ["tp", "hi", "pa", "dl", "ar", "rp"] {
        assert!(h.is_hidden(by_id(&t, id)), "{id}");
    }
    assert!(h.is_hidden(first(&t, "style")));
    assert!(!h.is_hidden(first(&t, "rt")));
    assert!(!h.is_hidden(first(&t, "ruby")));
    assert_eq!(h.count(), 0);
    assert_eq!(h.first_hidden_text(), None);
    // A visible input is content.
    let t = tree("<input id=i type=text>");
    assert!(!check(&t, &[]).is_hidden(by_id(&t, "i")));
}

// Never hidden.

#[test]
fn mediawiki_hidden_math_is_kept() {
    // Inline formula: the hidden wrapper is a span inside the paragraph.
    let t = tree(
        "<p id=p>So <span id=w class=\"mwe-math-element\"><span id=a11y \
         class=\"mwe-math-mathml-inline mwe-math-mathml-a11y\" style=\"display: none;\">\
         <math alttext=\"{\\displaystyle a^{2}}\"><mi>a</mi></math></span>\
         <img class=\"mwe-math-fallback-image-inline\" alt=\"{\\displaystyle a^{2}}\"></span>.</p>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(by_id(&t, "a11y")));
    assert!(!h.is_hidden(first(&t, "math")));
    assert!(!h.is_hidden(first(&t, "mi")));
    assert_eq!(h.count(), 0);
    // Display formula in the older form: the hidden wrapper is a div, the nearest block
    // above the formula, and it is kept with it.
    let t = tree(
        "<div class=\"mwe-math-element\"><div id=d class=\"mwe-math-mathml-display \
         mwe-math-mathml-a11y\" style=\"display: none;\"><math display=\"block\"><mi>b</mi>\
         </math></div><img alt=\"b\"></div>",
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(by_id(&t, "d")));
    assert!(!h.is_hidden(first(&t, "math")));
    assert_eq!(h.count(), 0);
}

#[test]
fn math_stays_hidden_under_a_hidden_element_above_its_block() {
    let t = tree("<section id=s hidden><p><math><mi>c</mi></math></p></section>");
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "s")));
    assert!(h.is_hidden(first(&t, "math")));
    assert_eq!(h.count(), 1);
}

#[test]
fn nothing_inside_math_is_hidden() {
    let t = tree("<p><math><mi id=m style=\"display:none\">x</mi><mo class=gone>+</mo></math></p>");
    let h = check(&t, &[sheet(".gone{display:none}", None)]);
    assert!(!h.is_hidden(by_id(&t, "m")));
    assert!(!h.is_hidden(first(&t, "mo")));
    assert_eq!(h.count(), 0);
}

#[test]
fn skip_link_target_is_kept() {
    let t = tree(
        "<a href=\"#main\">Skip to content</a><div id=main style=\"display:none\">Main text</div>\
         <div id=other style=\"display:none\">Other</div>",
    );
    let h = hidden(&t, &[], &|id| id == "main");
    assert!(!h.is_hidden(by_id(&t, "main")));
    assert!(!h.is_hidden(text_node(&t, "Main text")));
    assert!(h.is_hidden(by_id(&t, "other")));
    assert_eq!(h.count(), 1);
    // `keep` is asked only about elements that would be hidden.
    let asked = std::cell::RefCell::new(Vec::new());
    let _ = hidden(&t, &[], &|id| {
        asked.borrow_mut().push(id.to_owned());
        false
    });
    assert_eq!(*asked.borrow(), ["main", "other"]);
}

#[test]
fn noscript_content_is_never_hidden() {
    let t = tree(
        "<body><p>x</p><noscript id=n><p>Enable JavaScript</p><p id=inner hidden>Inner</p>\
         </noscript></body>",
    );
    let h = check(&t, &[sheet("noscript{display:none}", None)]);
    assert!(!h.is_hidden(by_id(&t, "n")));
    assert!(!h.is_hidden(text_node(&t, "Enable")));
    // Inside it, what the author hid stays hidden.
    assert!(h.is_hidden(by_id(&t, "inner")));
    assert_eq!(h.count(), 1);
}

#[test]
fn aria_hidden_is_not_hidden() {
    let t = tree("<span id=a aria-hidden=true>Icon label</span>");
    let h = check(&t, &[]);
    assert!(!h.is_hidden(by_id(&t, "a")));
    assert_eq!(h.count(), 0);
}

#[test]
fn visually_hidden_clip_pattern_is_not_hidden() {
    let t = tree("<span id=a class=sr-only>For screen readers</span>");
    let css = ".sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;\
               overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}";
    let h = check(&t, &[sheet(css, None)]);
    assert!(!h.is_hidden(by_id(&t, "a")));
    assert_eq!(h.count(), 0);
}

// Scope of style sheets.

#[test]
fn shadow_scoped_sheet_does_not_reach_light_content() {
    let t = tree(
        "<my-el id=host><template shadowrootmode=open><p class=x id=sx>Shadow</p><slot></slot>\
         </template><p class=x id=lx>Light</p></my-el><p class=x id=dx>Document</p>",
    );
    let root = shadow_of(&t, "host");
    let h = check(&t, &[sheet(".x{display:none}", Some(root))]);
    assert!(h.is_hidden(by_id(&t, "sx")));
    assert!(!h.is_hidden(by_id(&t, "lx")));
    assert!(!h.is_hidden(by_id(&t, "dx")));
    assert_eq!(h.count(), 1);
    assert_eq!(h.first_hidden_text().as_deref(), Some("Shadow"));
}

#[test]
fn document_sheet_does_not_reach_into_a_shadow_tree() {
    let t = tree(
        "<my-el id=host><template shadowrootmode=open><p class=x id=sx>Shadow</p><slot></slot>\
         </template><p class=x id=lx>Light</p></my-el>",
    );
    let h = check(&t, &[sheet(".x{display:none}", None)]);
    assert!(!h.is_hidden(by_id(&t, "sx")));
    assert!(h.is_hidden(by_id(&t, "lx")));
    assert_eq!(h.count(), 1);
}

// The page root.

#[test]
fn the_page_root_is_never_hidden_and_is_flagged() {
    for (html, css) in [
        ("<body style=\"display:none\"><p>a</p></body>", ""),
        ("<body hidden><p>a</p></body>", ""),
        (
            "<html class=loading><body><p>a</p></body></html>",
            ".loading{display:none}",
        ),
        (
            "<html><body class=wait><p>a</p></body></html>",
            ".wait{visibility:hidden}",
        ),
    ] {
        let t = tree(html);
        let h = check(&t, &[sheet(css, None)]);
        assert!(h.page_root_hidden(), "{html}");
        assert!(!h.is_hidden(first(&t, "body")), "{html}");
        assert!(!h.is_hidden(first(&t, "p")), "{html}");
        assert_eq!(h.count(), 0, "{html}");
    }
    let t = tree("<body class=ok><p>a</p></body>");
    assert!(!check(&t, &[sheet(".loading{display:none}", None)]).page_root_hidden());
}

// Caps.

#[test]
fn an_element_whose_check_stopped_is_counted_not_hidden() {
    let css: String = (0..5)
        .map(|i| format!("[a^=\"{i}\"]{{display:none}}"))
        .collect();
    let t = tree("<div a=zz>Kept</div><p>x</p>");
    let run = |max_css_checks: usize| {
        let caps = Caps {
            max_css_checks,
            ..Caps::default()
        };
        let s = ScopedSheet {
            sheet: style_sheet(&css, &caps).0,
            scope: None,
            noframes: false,
        };
        check(&t, &[s])
    };
    // `<div`, `[a` and its five rules, `[a=zz`, `[a|zz`, `[a~zz`: 10 checks.
    let h = run(9);
    assert!(!h.is_hidden(first(&t, "div")));
    assert_eq!(h.not_checked(), 1);
    let hit = h.cut().iter().find(|c| c.cap == "css_checks").unwrap();
    assert_eq!((hit.max, hit.dropped), (9, 1));
    assert_eq!(h.count(), 0);
    let h = run(10);
    assert_eq!(h.not_checked(), 0);
    assert!(h.cut().is_empty());
}

#[test]
fn class_words_past_the_key_cap_are_counted() {
    let t = tree("<div id=d class=\"a b c\">Text</div>");
    let run = |max_css_keys: usize| {
        let caps = Caps {
            max_css_keys,
            ..Caps::default()
        };
        let s = ScopedSheet {
            sheet: style_sheet(".c{display:none}", &caps).0,
            scope: None,
            noframes: false,
        };
        check(&t, &[s])
    };
    let h = run(2);
    assert!(!h.is_hidden(by_id(&t, "d")));
    assert_eq!(h.not_checked(), 1);
    let hit = h.cut().iter().find(|c| c.cap == "css_keys").unwrap();
    assert_eq!((hit.value, hit.max, hit.dropped), (5, 2, 3));
    let h = run(3);
    assert!(h.is_hidden(by_id(&t, "d")));
    assert_eq!(h.not_checked(), 0);
    assert!(h.cut().iter().all(|c| c.cap != "css_keys"));
}

#[test]
fn checks_are_added_up_for_the_work_budget() {
    let t = tree("<p class=a>1</p><p class=b>2</p>");
    let h = check(&t, &[sheet(".a{display:none}", None)]);
    assert!(h.checks() > 0);
    assert_eq!(check(&t, &[]).checks(), 0);
}

#[test]
fn work_grows_with_the_nodes() {
    let Some(_) = work_steps() else { return };
    let page = |n: usize| tree(&"<div class=k><span hidden>x</span>y</div>".repeat(n));
    let sheets = [sheet(".k{display:none}.q{display:none}", None)];
    let steps = |t: &Tree| {
        let before = work_steps().unwrap();
        let _ = check(t, &sheets);
        work_steps().unwrap() - before
    };
    let (small, big) = (page(1000), page(4000));
    let (ws, wb) = (steps(&small), steps(&big));
    assert!(wb >= big.len() as u64, "{wb} steps for {} nodes", big.len());
    assert!(wb <= 5 * ws, "{ws} then {wb}");
}

#[test]
fn template_contents_are_not_walked() {
    let t = tree("<template id=tp><p hidden>In template</p></template><p>x</p>");
    let h = check(&t, &[]);
    assert!(h.is_hidden(by_id(&t, "tp")));
    let contents = t.element(by_id(&t, "tp")).and_then(|e| e.template).unwrap();
    let p = t.children(contents)[0];
    assert!(!h.is_hidden(p), "inert contents are never reached");
    assert_eq!(h.count(), 0);
}

// Fix round 1.

#[test]
fn only_the_path_to_the_math_is_kept() {
    let m = "<math><mi>x</mi></math>";
    for page in [
        format!("<div style=\"display:none\"><p>SECRET para</p>{m}</div>"),
        format!("<div hidden>SECRET answer is {m}</div>"),
        format!("<dialog><p>SECRET cookie banner</p>{m}</dialog>"),
        format!("<div class=spoiler style=\"display:none\">SECRET spoiler <span>{m}</span></div>"),
    ] {
        let t = tree(&page);
        let h = check(&t, &[]);
        assert!(!h.is_hidden(first(&t, "math")), "{page}");
        assert!(!h.is_hidden(first(&t, "mi")), "{page}");
        assert!(h.is_hidden(text_node(&t, "SECRET")), "{page}");
        if page.contains("<p>") {
            assert!(
                h.is_hidden(first(&t, "p")),
                "the element off the path: {page}"
            );
        }
        assert_eq!(h.count(), 1, "{page}");
        assert!(
            h.first_hidden_text()
                .is_some_and(|n| n.starts_with("SECRET")),
            "{page}: {:?}",
            h.first_hidden_text()
        );
    }
}

#[test]
fn parts_with_text_are_counted_apart() {
    let t = tree(
        "<div hidden></div><div hidden>Text</div><svg style=\"display:none\"><symbol id=i>\
         </symbol></svg><img hidden src=a.png>",
    );
    let h = check(&t, &[]);
    assert_eq!(h.count(), 4);
    assert_eq!(h.parts_with_text(), 1);
    assert_eq!(check(&tree("<p>a</p>"), &[]).parts_with_text(), 0);
}

#[test]
fn noframes_in_the_head_of_a_frameset_page_is_content() {
    let t = tree(
        "<html><head><title>T</title><noframes>Only text</noframes></head>\
         <frameset><frame src=a.html></frameset></html>",
    );
    let nf = first(&t, "noframes");
    assert_eq!(
        t.element(t.parent(nf).unwrap()).map(|e| e.local.as_str()),
        Some("head")
    );
    let h = check(&t, &[]);
    assert!(!h.is_hidden(nf));
    assert!(!h.is_hidden(text_node(&t, "Only text")));
    assert!(
        h.is_hidden(first(&t, "title")),
        "the rest of head is still not content"
    );
    assert_eq!(h.count(), 0);
}

#[test]
fn an_a_name_target_is_kept() {
    let t = tree("<a name=top style=\"display:none\">Top</a><a name=other hidden>Other</a>");
    let h = hidden(&t, &[], &|n| n == "top");
    assert!(!h.is_hidden(first(&t, "a")));
    assert!(h.is_hidden(text_node(&t, "Other")));
    assert_eq!(h.count(), 1);
}

#[test]
fn a_cap_is_recorded_only_when_the_answer_stayed_incomplete() {
    let caps = Caps {
        max_css_checks: 3,
        ..Caps::default()
    };
    let css: String = (0..5)
        .map(|i| format!("[a^=\"{i}\"]{{display:none}}"))
        .collect();
    let stops = ScopedSheet {
        sheet: style_sheet(&css, &caps).0,
        scope: None,
        noframes: false,
    };
    let t = tree("<div class=x a=zz>Gone</div>");
    let h = check(&t, &[stops.clone(), sheet(".x{display:none}", None)]);
    assert!(h.is_hidden(first(&t, "div")));
    assert_eq!(h.not_checked(), 0);
    assert!(h.cut().is_empty(), "{:?}", h.cut());
    // Without the deciding sheet, the stop is counted and recorded.
    let h = check(&t, &[stops]);
    assert_eq!(h.not_checked(), 1);
    assert_eq!(h.cut().len(), 1);
}

/// `k` sheets of one rule each, built with `max_nodes` as the page's probe budget.
fn many_sheets(k: usize, max_nodes: usize) -> Vec<ScopedSheet> {
    let caps = Caps {
        max_nodes,
        ..Caps::default()
    };
    (0..k)
        .map(|i| ScopedSheet {
            sheet: style_sheet(&format!(".a{i}{{display:none}}"), &caps).0,
            scope: None,
            noframes: false,
        })
        .collect()
}

#[test]
fn sheet_probes_per_page_are_capped_both_ways() {
    // Ten elements and three sheets: 30 probes.
    let t = tree(&"<p class=b>x</p>".repeat(10));
    let h = check(&t, &many_sheets(3, 30));
    assert_eq!(h.not_checked(), 0);
    assert!(h.cut().is_empty(), "{:?}", h.cut());
    let h = check(&t, &many_sheets(3, 29));
    assert_eq!(h.not_checked(), 1, "the last element missed its last sheet");
    let hit = h.cut().iter().find(|c| c.cap == "css_probes").unwrap();
    assert_eq!((hit.max, hit.dropped), (29, 1));
    assert!(!h.is_hidden(first(&t, "p")));
}

#[test]
fn checks_stay_bounded_over_sheets_times_elements() {
    // 1,000 elements: each probe of one sheet costs 6 checks (`<p`, `.b`, `[class` and the
    // three value keys). With a budget of 2,000 probes the checks stay at most 12,000
    // however many sheets come; without it they grow with sheets times elements.
    let t = tree(&"<p class=b>x</p>".repeat(1000));
    let mut seen = Vec::new();
    for k in [1usize, 10, 100] {
        let h = check(&t, &many_sheets(k, 2000));
        assert!(h.checks() <= 12_000, "{k} sheets: {} checks", h.checks());
        seen.push((k, h.checks(), h.not_checked()));
    }
    assert_eq!(seen[0], (1, 6000, 0));
    assert_eq!(
        seen[2].2,
        1000 - 2000 / 100,
        "elements past the budget: {seen:?}"
    );
    let Some(_) = work_steps() else { return };
    let steps = |k: usize| {
        let sheets = many_sheets(k, 2000);
        let before = work_steps().unwrap();
        let _ = check(&t, &sheets);
        work_steps().unwrap() - before
    };
    let (w10, w100) = (steps(10), steps(100));
    assert!(
        w100 <= 2 * w10,
        "10 sheets: {w10} steps, 100 sheets: {w100}"
    );
}

#[test]
fn content_below_the_depth_cap_keeps_the_state_of_its_lost_ancestors() {
    // 300 levels: everything below the cap (256) is lifted flat under one element, so the
    // script and the hidden divs are no longer ancestors of their text in the tree.
    let page = format!(
        "<body>{}<p>VISIBLE one</p><script>var tok='SCRIPTSECRET'</script>\
         <div style=\"display:none\"><p>HIDDENTEXT</p></div><div class=gone><b>SHEETTEXT</b>\
         </div>VISIBLE two<span hidden>HIDDENRUN</span>VISIBLE three",
        "<div>".repeat(300)
    );
    let t = tree(&page);
    let h = check(&t, &[sheet(".gone{display:none}", None)]);
    assert!(h.is_hidden(text_node(&t, "SCRIPTSECRET")));
    assert!(h.is_hidden(text_node(&t, "HIDDENTEXT")));
    assert!(h.is_hidden(text_node(&t, "SHEETTEXT")));
    assert!(!h.is_hidden(text_node(&t, "VISIBLE one")));
    assert!(!h.is_hidden(text_node(&t, "VISIBLE two")));
    // A hidden run next to shown text is not joined with it.
    assert!(h.is_hidden(text_node(&t, "HIDDENRUN")));
    assert!(!h.is_hidden(text_node(&t, "VISIBLE three")));
    assert_eq!(h.count(), 3);
    assert_eq!(h.first_hidden_text().as_deref(), Some("HIDDENTEXT"));
    // At 250 levels nothing is lifted, and the answer is the same.
    let t = tree(&page.replace(&"<div>".repeat(300), &"<div>".repeat(250)));
    let h = check(&t, &[sheet(".gone{display:none}", None)]);
    assert!(h.is_hidden(text_node(&t, "SCRIPTSECRET")));
    assert!(!h.is_hidden(text_node(&t, "VISIBLE three")));
    assert_eq!(h.count(), 3);
}

/// The text a reader is shown: every text node that is not hidden, in document order.
fn shown_text(tree: &Tree, h: &Hidden) -> String {
    nodes(tree)
        .into_iter()
        .filter(|&n| !h.is_hidden(n))
        .filter_map(|n| match tree.kind(n) {
            NodeKind::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Carry 2 (B3a ruling, B8b): below the depth cap a flattened shadow tree keeps its scope and
/// its slots, so it reads as above the cap (this replaces the B2b rule that counted such nodes
/// as not checked).
#[test]
fn shadow_content_below_the_depth_cap_keeps_its_scope_and_slots() {
    let page = format!(
        "<body>{}<my-el id=host><template shadowrootmode=open>\
         <style>.x{{display:none}}</style><p class=\"x y\">SHADOWHIDDEN</p><slot name=s></slot>\
         </template><i>UNSLOTTED</i><b slot=s>SLOTTED</b></my-el><p class=x>LIGHTX</p>",
        "<div>".repeat(300)
    );
    let t = tree(&page);
    let style = first(&t, "style");
    assert!(t.lifted_from_shadow(style));
    let root = t.lifted_scope(style).expect("the shadow root");
    assert_eq!(t.lifted_scope(text_node(&t, "SHADOWHIDDEN")), Some(root));
    assert_eq!(t.lifted_scope(text_node(&t, "LIGHTX")), None);
    let h = check(
        &t,
        &[
            sheet(".y{display:none}", None),
            sheet(".x{display:none}", Some(root)),
        ],
    );
    // The shadow sheet hides inside its tree; a document rule does not reach into it.
    assert!(h.is_hidden(text_node(&t, "SHADOWHIDDEN")));
    assert!(!h.is_hidden(text_node(&t, "LIGHTX")));
    // The slot takes its light child; the other light child is hidden.
    assert!(!h.is_hidden(text_node(&t, "SLOTTED")));
    assert!(h.is_hidden(text_node(&t, "UNSLOTTED")));
    assert_eq!(h.not_checked(), 0);
    assert!(h.cut().is_empty(), "{:?}", h.cut());
    assert_eq!(h.count(), 2);
    assert_eq!(h.first_hidden_text().as_deref(), Some("SHADOWHIDDEN"));
}

#[test]
fn a_hidden_run_below_the_depth_cap_does_not_glue_shown_words() {
    for inner in ["<span hidden>X</span>", "<script>var x=1</script>"] {
        let page = format!("<body>{}<div>Name{inner}</div>Smith", "<div>".repeat(300));
        let t = tree(&page);
        let h = check(&t, &[]);
        assert_eq!(shown_text(&t, &h), "Name\nSmith", "{inner}");
    }
}

#[test]
fn a_stop_leaves_the_rest_unchecked_and_keeps_scripts_out() {
    let t = tree("<p class=x>A</p><p class=x>B</p><script>SECRET</script><p class=x>C</p>");
    let sheets = [sheet(".x{display:none}", None)];
    // No stop: all three are hidden.
    let h = htmlparts::hidden_with(&t, &sheets, &|_| false, &mut || true);
    assert_eq!(h.count(), 3);
    // A stop at once: nothing is probed, each `p` is counted as not checked, and the script
    // stays out.
    let h = htmlparts::hidden_with(&t, &sheets, &|_| false, &mut || false);
    assert_eq!(h.count(), 0);
    assert_eq!(h.not_checked(), 3);
    let hit = h
        .cut()
        .iter()
        .find(|c| c.cap == "stopped")
        .expect("a stop hit");
    assert_eq!(hit.dropped, 3);
    assert!(!shown_text(&t, &h).contains("SECRET"));
    assert!(shown_text(&t, &h).contains('C'));
}

#[test]
fn raw_text_with_markup_never_names_a_hidden_part() {
    for page in [
        "<p>A</p><div hidden><iframe><script>TOKS</script><b>RAWTAG</b></iframe></div>",
        "<p>A</p><div hidden><noembed><script>TOKS</script></noembed></div>",
        "<p>A</p><div hidden><textarea>&lt;script>TOKS</textarea></div>",
        "<p>A</p><div hidden><xmp><script>TOKS</script></xmp></div>",
        // The text of an SVG script or style never names a part either.
        "<p>A</p><div hidden><svg><script>TOKS</script></svg></div>",
        "<p>A</p><div hidden><svg><style>p{}TOKS</style></svg></div>",
    ] {
        let t = tree(page);
        let h = check(&t, &[]);
        assert_eq!(h.count(), 1, "{page}");
        assert_eq!(h.first_hidden_text(), None, "{page}");
    }
    // Hidden by a style sheet: named by its other text only.
    let t = tree("<p>A</p><div class=\"h\">x<svg><script>var t='TOKS'</script></svg></div>");
    let h = check(&t, &[sheet(".h{display:none}", None)]);
    assert_eq!(h.first_hidden_text().as_deref(), Some("x"));
    // Plain words in raw text may name the part.
    let t = tree("<p>A</p><div hidden><iframe>No frames here</iframe></div>");
    let h = check(&t, &[]);
    assert_eq!(h.first_hidden_text().as_deref(), Some("No frames here"));
}
