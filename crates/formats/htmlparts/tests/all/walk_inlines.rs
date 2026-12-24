// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The neutral walk of inline markup: one test per rule, the abbr scope, hidden inline
//! content and the depth cap.

use htmlparts::{
    Caps, ControlMap, HBlock, HInline, Tree, WalkOptions, Walked, hidden, parse_html, parse_page,
    walk, work_steps,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn walk_tree(t: &Tree) -> Walked {
    let h = hidden(t, &[], &|_| false);
    walk(
        t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    )
}

fn blocks(html: &str) -> Vec<HBlock> {
    walk_tree(&tree(html)).blocks
}

/// The inlines of a page that reads as one paragraph.
fn inlines(html: &str) -> Vec<HInline> {
    match blocks(html).as_slice() {
        [HBlock::Paragraph { inlines, .. }] => inlines.clone(),
        other => panic!("not one paragraph: {other:?}"),
    }
}

fn text(s: &str, em: bool, strong: bool, strike: bool, code: bool) -> HInline {
    HInline::Text {
        text: s.to_owned(),
        em,
        strong,
        strike,
        code,
    }
}

fn plain(s: &str) -> HInline {
    text(s, false, false, false, false)
}

fn em(s: &str) -> HInline {
    text(s, true, false, false, false)
}

fn strong(s: &str) -> HInline {
    text(s, false, true, false, false)
}

fn strike(s: &str) -> HInline {
    text(s, false, false, true, false)
}

fn code(s: &str) -> HInline {
    text(s, false, false, false, true)
}

fn link(href: &str, inlines: Vec<HInline>) -> HInline {
    HInline::Link {
        href: href.to_owned(),
        title: None,
        rel: Vec::new(),
        inlines,
        note: None,
    }
}

fn para(inlines: Vec<HInline>) -> HBlock {
    HBlock::Paragraph {
        inlines,
        role: None,
        id: None,
    }
}

#[test]
fn white_space_folds_and_pre_keeps_it() {
    assert_eq!(
        inlines("<p>  a  <em> b </em>\n\n c  </p>"),
        vec![plain("a "), em("b"), plain(" c")]
    );
    assert_eq!(
        blocks("<pre>a  <b>b</b>\n c</pre>"),
        vec![HBlock::Code {
            lang: None,
            text: "a  b\n c".into(),
            id: None
        }]
    );
}

#[test]
fn emphasis_strong_strike_and_code_are_marks() {
    assert_eq!(
        inlines(
            "<p><em>a</em><i>b</i> <strong>c</strong><b>d</b> <s>e</s><strike>f</strike><del>g</del> \
             <code>h</code></p>"
        ),
        vec![
            em("ab"),
            plain(" "),
            strong("cd"),
            plain(" "),
            strike("efg"),
            plain(" "),
            code("h")
        ]
    );
    // Marks add up.
    assert_eq!(
        inlines("<p><b>a <i>b</i></b></p>"),
        vec![strong("a "), text("b", true, true, false, false)]
    );
}

#[test]
fn mark_is_strong() {
    assert_eq!(
        inlines("<p>a <mark>found</mark></p>"),
        vec![plain("a "), strong("found")]
    );
}

#[test]
fn kbd_samp_and_code_are_inline_code_and_var_is_emphasis() {
    assert_eq!(
        inlines("<p><kbd>Ctrl</kbd>+<samp>out</samp> <var>x</var></p>"),
        vec![code("Ctrl"), plain("+"), code("out"), plain(" "), em("x")]
    );
}

#[test]
fn links_keep_the_raw_href_and_the_title() {
    assert_eq!(
        inlines("<p>See <a href=\"../x?a=1#f\" title=\"The doc\">the <b>doc</b></a>.</p>"),
        vec![
            plain("See "),
            HInline::Link {
                href: "../x?a=1#f".into(),
                title: Some("The doc".into()),
                rel: vec![],
                inlines: vec![plain("the "), strong("doc")],
                note: None,
            },
            plain(".")
        ]
    );
    // White space at the edges stays outside the link; `a` without `href` is its content.
    assert_eq!(
        inlines("<p>a <a href=u> b </a> c <a>d</a></p>"),
        vec![plain("a "), link("u", vec![plain("b")]), plain(" c d")]
    );
}

#[test]
fn a_block_inside_a_link_splits_the_link_and_keeps_it_on_both_sides() {
    assert_eq!(
        blocks("<a href=u>A<div>B</div>C</a>"),
        vec![
            para(vec![link("u", vec![plain("A")])]),
            para(vec![link("u", vec![plain("B")])]),
            para(vec![link("u", vec![plain("C")])]),
        ]
    );
    assert_eq!(
        blocks("<a href=/post><h2>Title</h2></a>"),
        vec![HBlock::Heading {
            level: 2,
            inlines: vec![link("/post", vec![plain("Title")])],
            id: None
        }]
    );
}

#[test]
fn sub_and_sup_are_unicode_only_when_every_character_has_one() {
    assert_eq!(
        inlines(
            "<p>H<sub>2</sub>O x<sup>2</sup> e<sup>-(n+1)</sup> 1<sup>st</sup> a<sub>i,j</sub></p>"
        ),
        vec![plain(
            "H\u{2082}O x\u{b2} e\u{207b}\u{207d}\u{207f}\u{207a}\u{b9}\u{207e} 1^(st) a_(i,j)"
        )]
    );
    // A partial mapping is never used: `2a` has no superscript `a` in the block.
    assert_eq!(inlines("<p>x<sup>2a</sup></p>"), vec![plain("x^(2a)")]);
    // Marks inside stay.
    assert_eq!(
        inlines("<p>x<sup><b>2</b></sup></p>"),
        vec![plain("x"), strong("\u{b2}")]
    );
    assert_eq!(inlines("<p>x<sup></sup>y</p>"), vec![plain("xy")]);
}

#[test]
fn ruby_gives_the_base_then_the_reading_in_parentheses() {
    assert_eq!(
        inlines("<p><ruby>\u{6f22}<rp>(</rp><rt>kan</rt><rp>)</rp>\u{5b57}<rt>ji</rt></ruby></p>"),
        vec![plain("\u{6f22}(kan)\u{5b57}(ji)")]
    );
    assert_eq!(
        inlines("<p><ruby><rb>A</rb><rt></rt></ruby></p>"),
        vec![plain("A")]
    );
}

#[test]
fn time_and_data_give_the_value_when_it_differs() {
    assert_eq!(
        inlines(
            "<p><time datetime=\"2026-10-20\">last Tuesday</time>, \
             <time datetime=\"2026-10-20\">2026-10-20</time>, \
             <data value=\"42\">forty-two</data>, <data value=\"7\">7</data>, \
             <time>noon</time>, <time datetime=\"2026\"></time></p>"
        ),
        vec![plain(
            "last Tuesday (2026-10-20), 2026-10-20, forty-two (42), 7, noon, 2026"
        )]
    );
}

#[test]
fn abbr_gives_the_full_form_at_its_first_use() {
    assert_eq!(
        inlines(
            "<p><abbr title=\"World Health Organization\">WHO</abbr> and \
             <abbr title=\"World Health Organization\">WHO</abbr>, <abbr>EU</abbr>, \
             <abbr title=\"ISO\">ISO</abbr></p>"
        ),
        vec![plain("WHO (World Health Organization) and WHO, EU, ISO")]
    );
}

#[test]
fn abbr_first_use_is_per_walk() {
    let t = tree(
        "<p><abbr title=\"HyperText Markup Language\">HTML</abbr> and <abbr title=\"HyperText Markup Language\">HTML</abbr></p>",
    );
    let want = vec![para(vec![plain(
        "HTML (HyperText Markup Language) and HTML",
    )])];
    assert_eq!(walk_tree(&t).blocks, want);
    // A second walk of the same tree is a new scope.
    assert_eq!(walk_tree(&t).blocks, want);
}

#[test]
fn a_hidden_abbr_is_not_its_first_use() {
    assert_eq!(
        inlines("<p><abbr hidden title=\"Full\">F</abbr>a <abbr title=\"Full\">F</abbr></p>"),
        vec![plain("a F (Full)")]
    );
}

#[test]
fn q_is_in_quotation_marks() {
    assert_eq!(
        inlines("<p>She said <q>hi <q>there</q></q>.</p>"),
        vec![plain("She said \"hi \"there\"\".")]
    );
}

#[test]
fn wbr_gives_nothing() {
    assert_eq!(inlines("<p>long<wbr>word</p>"), vec![plain("longword")]);
}

#[test]
fn old_presentational_elements_give_their_content() {
    assert_eq!(
        inlines(
            "<p><font color=red>a</font><big>b</big><small>c</small><tt>d</tt>\
             <blink>e</blink><u>f</u><nobr>g</nobr></p>"
        ),
        vec![plain("abcdefg")]
    );
    assert_eq!(
        blocks("<center>c</center><marquee>m</marquee>"),
        vec![para(vec![plain("c")]), para(vec![plain("m")])]
    );
}

#[test]
fn meter_and_progress_give_their_text_else_value_of_max() {
    assert_eq!(
        inlines(
            "<p><meter value=0.6>60%</meter>; <meter value=3 max=5></meter>; \
             <progress value=70 max=100></progress>; <progress value=0.5></progress>; \
             <meter value=x></meter>; <progress></progress>.</p>"
        ),
        vec![plain("60%; 3 of 5; 70 of 100; 0.5 of 1; 0 of 1; .")]
    );
}

#[test]
fn a_name_that_is_also_an_id_gives_way_to_the_id() {
    // A browser finds an element by its id first, and an `a` by its name only after.
    assert_eq!(
        inlines("<p><a name=x>a</a> <span id=x>b</span> <a name=y>c</a></p>"),
        vec![
            plain("a "),
            HInline::Id("x".into()),
            plain("b "),
            HInline::Id("y".into()),
            plain("c"),
        ]
    );
}

#[test]
fn ids_and_names_mark_where_they_start() {
    assert_eq!(
        inlines("<p>a <span id=x>b</span> <a name=n>c</a> <a id=l href=u>d</a></p>"),
        vec![
            plain("a "),
            HInline::Id("x".into()),
            plain("b "),
            HInline::Id("n".into()),
            plain("c "),
            HInline::Id("l".into()),
            link("u", vec![plain("d")]),
        ]
    );
    // A block without an id of its own gives it to the next block's empty id slot when that
    // follows directly, else to a paragraph of its own; text after it takes it in line.
    assert_eq!(
        blocks("<div id=top><p>Hi</p></div><section id=end></section>"),
        vec![
            HBlock::Paragraph {
                inlines: vec![plain("Hi")],
                role: None,
                id: Some("top".into())
            },
            para(vec![HInline::Id("end".into())]),
        ]
    );
    assert_eq!(
        blocks("<div id=d></div>Text"),
        vec![para(vec![HInline::Id("d".into()), plain("Text")])]
    );
}

#[test]
fn hidden_inline_content_is_never_shown() {
    assert_eq!(
        inlines(
            "<p>a<span hidden>H</span>b <a hidden href=u>L</a><em style=\"display:none\">E</em>c</p>"
        ),
        vec![plain("ab c")]
    );
}

#[test]
fn inline_markup_inside_a_heading_and_a_term() {
    assert_eq!(
        blocks("<h2>The <em>best</em> <sup>2</sup></h2><dl><dt><b>T</b></dt><dd>d</dd></dl>"),
        vec![
            HBlock::Heading {
                level: 2,
                inlines: vec![plain("The "), em("best"), plain(" \u{b2}")],
                id: None
            },
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![para(vec![strong("T"), plain(": d")])]],
                id: None
            },
        ]
    );
}

#[test]
fn below_the_depth_cap_inline_markup_reads_as_above_it() {
    for case in [
        "<p>a <em>b <strong>c</strong></em> d</p>",
        "<p><a href=u>x <b>y</b></a> z</p>",
        "<p>H<sub>2</sub>O and <sup>st</sup></p>",
        "<p><ruby>A<rp>(</rp><rt>a</rt><rp>)</rp></ruby></p>",
        "<p><abbr title=T>X</abbr> <abbr title=T>X</abbr></p>",
        "<p><q>a</q> <meter value=1 max=2></meter></p>",
        "<p>A<br>B</p>",
        "<p>A<wbr>B</p>",
        "<p>a<marquee>m</marquee><acronym title=T>X</acronym>b</p>",
        "<p>t</p><span id=x></span><p>a</p><div id=y></div>b",
        "<div><time datetime=X>X<div>b</div></time></div>",
        "<div id=i14></div><p><span id=i15></span><div id=i16></div></p>",
    ] {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let above = blocks(&page(10));
        assert_eq!(blocks(&page(300)), above, "{case}");
        assert!(
            format!("{above:?}").contains("Text") || case.contains("id="),
            "{case}"
        );
    }
    // In `pre`: 252 levels put it one above the cap, so its content is flattened into it.
    let pre = |levels: usize| {
        format!(
            "<body>{}<pre>10<sup>6</sup> <q>a</q> <ruby>A<rt>a</rt></ruby></pre>",
            "<div>".repeat(levels)
        )
    };
    assert_eq!(blocks(&pre(252)), blocks(&pre(10)));
}

#[test]
fn an_empty_paragraph_keeps_its_id() {
    // The parser closes the `p` at the `div`, so both `p` are empty: no id is lost, and none
    // moves past the heading after them.
    assert_eq!(
        blocks("<div id=a></div><p><span id=b></span><div id=c></div></p><p id=d></p><h2>H</h2>"),
        vec![
            para(vec![HInline::Id("a".into()), HInline::Id("b".into())]),
            para(vec![HInline::Id("c".into())]),
            para(vec![HInline::Id("d".into())]),
            heading(2, "H"),
        ]
    );
}

/// Walks a page read with a small depth cap.
fn blocks_capped(html: &str, max_depth: u32) -> Vec<HBlock> {
    let caps = Caps {
        max_depth,
        ..Caps::default()
    };
    let t = parse_html(html, &caps, &mut || true).tree;
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &caps,
        &mut || true,
    )
    .blocks
}

#[test]
fn open_ranges_are_held_at_the_depth_cap() {
    // As many links, raised runs, readings and values may be open at once as the tree may be
    // deep; past that an element gives its content only, and no text is lost.
    let page = |n: usize| format!("<p>{}x{}</p>", "<sup>".repeat(n), "</sup>".repeat(n));
    let raised = |b: &[HBlock]| format!("{b:?}").matches("^(").count();
    let below = blocks_capped(&page(10), 20);
    assert_eq!(raised(&below), 10, "{below:?}");
    let above = blocks_capped(&page(40), 20);
    assert_eq!(raised(&above), 20, "{above:?}");
    assert_eq!(format!("{above:?}").matches("x)").count(), 1, "{above:?}");
}

#[test]
fn a_link_inside_a_link_ends_the_outer_one_where_it_starts() {
    // Only XHTML can nest links. Each run keeps the target a click on it opens.
    let (parsed, _) = parse_page(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>\
         <a href=\"o\">a <b>b <a href=\"i\">c</a> d</b> e</a></p></body></html>",
        true,
        &Caps::default(),
        &mut || true,
    );
    assert_eq!(
        walk_tree(&parsed.tree).blocks,
        vec![para(vec![
            link("o", vec![plain("a "), strong("b")]),
            strong(" "),
            link("i", vec![strong("c")]),
            strong(" "),
            link("o", vec![strong("d"), plain(" e")]),
        ])]
    );
}

fn heading(level: u8, s: &str) -> HBlock {
    HBlock::Heading {
        level,
        inlines: vec![plain(s)],
        id: None,
    }
}

#[test]
fn ids_never_cross_a_block() {
    // An id with no content after it stays where it is: a link to it must find the heading
    // before it, never a later one.
    assert_eq!(
        blocks("<p>t</p><span id=x></span><ul><li>a</li></ul><h2>B</h2>"),
        vec![
            para(vec![plain("t")]),
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![para(vec![plain("a")])]],
                id: Some("x".into())
            },
            heading(2, "B"),
        ]
    );
    // A heading's slot is not used: the id would then name the heading after it.
    assert_eq!(
        blocks("<h2>A</h2><p>t</p><div id=x></div><h2>B</h2><p>more</p>"),
        vec![
            heading(2, "A"),
            para(vec![plain("t")]),
            para(vec![HInline::Id("x".into())]),
            heading(2, "B"),
            para(vec![plain("more")]),
        ]
    );
    // Two ids before a block with one slot: a paragraph of their own.
    assert_eq!(
        blocks("<span id=a></span><span id=b></span><blockquote>q</blockquote>"),
        vec![
            para(vec![HInline::Id("a".into()), HInline::Id("b".into())]),
            HBlock::Quote {
                blocks: vec![para(vec![plain("q")])],
                cite: None,
                mail: false,
                id: None
            },
        ]
    );
}

#[test]
fn ids_inside_pre_stay_with_the_code_block() {
    assert_eq!(
        blocks("<h2>A</h2><pre>l1\n<span id=y>l2</span></pre><h2>B</h2><p>more</p>"),
        vec![
            heading(2, "A"),
            HBlock::Code {
                lang: None,
                text: "l1\nl2".into(),
                id: Some("y".into())
            },
            heading(2, "B"),
            para(vec![plain("more")]),
        ]
    );
    // The block has an id of its own: the others follow it right after.
    assert_eq!(
        blocks("<pre id=c>l1<span id=y>l2</span></pre><h2>B</h2>"),
        vec![
            HBlock::Code {
                lang: None,
                text: "l1l2".into(),
                id: Some("c".into())
            },
            para(vec![HInline::Id("y".into())]),
            heading(2, "B"),
        ]
    );
}

#[test]
fn id_handling_is_linear() {
    let cost = |n: usize| {
        let page: String = (0..n).map(|i| format!("<div id=d{i}></div>")).collect();
        let t = tree(&format!("{page}<p>end</p>"));
        let before = work_steps();
        let w = walk_tree(&t);
        assert!(format!("{:?}", w.blocks).contains("end"));
        work_steps().zip(before).map(|(a, b)| a - b)
    };
    if let (Some(s), Some(l)) = (cost(500), cost(5000)) {
        assert!(s > 0);
        assert!(l <= s * 11, "{s} {l}");
    }
}

#[test]
fn sub_sup_q_and_ruby_inside_pre_keep_their_meaning() {
    assert_eq!(
        blocks(
            "<pre>10<sup>6</sup> H<sub>2</sub>O <sup>x+</sup> <q>a</q> \
             <ruby>\u{6f22}<rt>kan</rt></ruby></pre>"
        ),
        vec![HBlock::Code {
            lang: None,
            text: "10\u{2076} H\u{2082}O ^(x+) \"a\" \u{6f22}(kan)".into(),
            id: None
        }]
    );
}

#[test]
fn a_value_element_split_by_a_block_decides_once_on_its_whole_text() {
    assert_eq!(
        blocks("<div><time datetime=2026>last<div>year</div></time></div>"),
        vec![para(vec![plain("last")]), para(vec![plain("year (2026)")])]
    );
    assert_eq!(
        blocks("<div><time datetime=X>X<div>b</div></time></div>"),
        vec![para(vec![plain("X")]), para(vec![plain("b (X)")])]
    );
    assert_eq!(
        blocks("<div><data value=\"1 2\">1<div>2</div></data></div>"),
        vec![para(vec![plain("1")]), para(vec![plain("2")])]
    );
    assert_eq!(
        blocks("<div><abbr title=Full>F<div>b</div></abbr></div>"),
        vec![para(vec![plain("F (Full)")]), para(vec![plain("b")])]
    );
    assert_eq!(
        blocks("<div><abbr title=Full><div>F</div>b</abbr></div>"),
        vec![para(vec![plain("F (Full)")]), para(vec![plain("b")])]
    );
    assert_eq!(
        blocks("<meter value=1 max=2>a<div>b</div></meter>"),
        vec![para(vec![plain("a")]), para(vec![plain("b")])]
    );
}

#[test]
fn meter_max_is_used_as_written() {
    assert_eq!(
        inlines(
            "<p><meter min=-10 max=0 value=-5></meter>; <progress value=1 max=x></progress></p>"
        ),
        vec![plain("-5 of 0; 1 of 1")]
    );
}

#[test]
fn rtc_text_is_a_reading_of_its_own() {
    assert_eq!(
        inlines("<p><ruby>base<rtc>annot</rtc></ruby> <ruby>b<rtc><rt>x</rt></rtc></ruby></p>"),
        vec![plain("base(annot) b(x)")]
    );
}

#[test]
fn rel_words_are_lowercased_once_and_capped() {
    let got = inlines("<p><a href=u rel=\"NoFollow ugc nofollow\">x</a></p>");
    assert_eq!(
        got,
        vec![HInline::Link {
            href: "u".into(),
            title: None,
            rel: vec!["nofollow".into(), "ugc".into()],
            inlines: vec![plain("x")],
            note: None,
        }]
    );
    let many: String = (0..20).map(|i| format!("w{i} ")).collect();
    let at = htmlparts::MAX_REL_WORDS;
    let HInline::Link { rel, .. } = &inlines(&format!("<p><a href=u rel=\"{many}\">x</a></p>"))[0]
    else {
        panic!("a link");
    };
    assert_eq!(rel.len(), at);
    let few: String = (0..at).map(|i| format!("w{i} ")).collect();
    let HInline::Link { rel, .. } = &inlines(&format!("<p><a href=u rel=\"{few}\">x</a></p>"))[0]
    else {
        panic!("a link");
    };
    assert_eq!(rel.len(), at);
    let fewer: String = (0..at - 1).map(|i| format!("w{i} ")).collect();
    let HInline::Link { rel, .. } = &inlines(&format!("<p><a href=u rel=\"{fewer}\">x</a></p>"))[0]
    else {
        panic!("a link");
    };
    assert_eq!(rel.len(), at - 1);
}

#[test]
fn a_rel_word_over_the_byte_cap_is_dropped_both_ways() {
    let at = "a".repeat(htmlparts::MAX_REL_WORD_BYTES);
    let over = "b".repeat(htmlparts::MAX_REL_WORD_BYTES + 1);
    let got = inlines(&format!("<p><a href=u rel=\"{at} {over} ok\">x</a></p>"));
    let HInline::Link { rel, .. } = &got[0] else {
        panic!("a link");
    };
    assert_eq!(rel, &[at, "ok".to_string()]);
}
