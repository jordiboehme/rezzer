// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The neutral walk into blocks: one test per block rule, hidden content, the depth cap and
//! the bound.

use htmlparts::{
    Caps, ControlMap, HBlock, HInline, Tree, WalkOptions, Walked, hidden, parse_html, walk,
    work_steps,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn walked(html: &str) -> Walked {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || true,
    )
}

fn blocks(html: &str) -> Vec<HBlock> {
    walked(html).blocks
}

fn t(s: &str) -> Vec<HInline> {
    vec![HInline::Text {
        text: s.to_owned(),
        em: false,
        strong: false,
        strike: false,
        code: false,
    }]
}

fn p(s: &str) -> HBlock {
    HBlock::Paragraph {
        inlines: t(s),
        role: None,
        id: None,
    }
}

fn texts(b: &[HBlock]) -> String {
    format!("{b:?}")
}

#[test]
fn headings_keep_their_level_and_id() {
    assert_eq!(
        blocks("<h1>Title</h1><h3 id=sub>Sub  title</h3><h2></h2>"),
        vec![
            HBlock::Heading {
                level: 1,
                inlines: t("Title"),
                id: None
            },
            HBlock::Heading {
                level: 3,
                inlines: t("Sub title"),
                id: Some("sub".into())
            },
        ]
    );
}

#[test]
fn paragraphs_fold_white_space_and_keep_their_id() {
    assert_eq!(
        blocks("<p id=a>  One\n  two </p>\n<p>   </p><p>Three<br></p>"),
        vec![
            HBlock::Paragraph {
                inlines: t("One two"),
                role: None,
                id: Some("a".into())
            },
            p("Three"),
        ]
    );
}

#[test]
fn line_breaks_inside_a_paragraph_stay() {
    let mut inl = t("A");
    inl.push(HInline::Break);
    inl.extend(t("B"));
    assert_eq!(
        blocks("<p>A<br>\nB</p>"),
        vec![HBlock::Paragraph {
            inlines: inl,
            role: None,
            id: None
        }]
    );
}

#[test]
fn a_block_inside_a_paragraph_closes_it_and_a_new_one_opens_after_it() {
    assert_eq!(
        blocks("<span>A <div>B</div> C</span>"),
        vec![p("A"), p("B"), p("C")]
    );
    assert_eq!(
        blocks("<p><span>A<div>B</div>C</span></p>"),
        vec![p("A"), p("B"), p("C")]
    );
}

#[test]
fn dl_is_a_list_of_term_definition_items() {
    let got = blocks(
        "<dl id=g><dt>Color</dt><dd>red</dd><dd>blue</dd>\
         <div><dt>Size</dt><dt>Width</dt><dd>large</dd></div>\
         <dt>Alone</dt><dd><ul><li>x</li></ul></dd></dl><dl><dd>Only a definition</dd></dl>",
    );
    assert_eq!(
        got,
        vec![
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![
                    vec![p("Color: red"), p("blue")],
                    vec![p("Size, Width: large")],
                    vec![
                        p("Alone:"),
                        HBlock::List {
                            ordered: false,
                            start: None,
                            numbers: None,
                            items: vec![vec![p("x")]],
                            id: None
                        }
                    ],
                ],
                id: Some("g".into())
            },
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![p("Only a definition")]],
                id: None
            },
        ]
    );
}

#[test]
fn a_term_that_ends_in_a_colon_gets_no_second_one() {
    // The text of the first paragraph of each item of the first list.
    let firsts = |html: &str| -> Vec<String> {
        let Some(HBlock::List { items, .. }) = blocks(html).into_iter().next() else {
            panic!("no list");
        };
        items
            .iter()
            .map(|item| match &item[0] {
                HBlock::Paragraph { inlines, .. } => inlines
                    .iter()
                    .map(|i| match i {
                        HInline::Text { text, .. } => text.as_str(),
                        _ => "",
                    })
                    .collect(),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    // "By:" stays "By: Ann", not "By:: Ann"; a full-width colon counts too, and so does a
    // colon in a marked run with white space after it. A term without a colon gets one.
    assert_eq!(
        firsts(
            "<dl><dt>By:</dt><dd>Ann</dd><dt>Date\u{ff1a}</dt><dd>today</dd>\
             <dt><b>Tags: </b></dt><dd>x</dd><dt>Plain</dt><dd>y</dd></dl>"
        ),
        ["By: Ann", "Date\u{ff1a} today", "Tags: x", "Plain: y"]
    );
    // Before a block definition the term keeps its own colon and gets none added.
    assert_eq!(
        firsts(
            "<dl><dt>Parts:</dt><dd><ul><li>a</li></ul></dd>\
             <dt>Rest</dt><dd><ul><li>b</li></ul></dd></dl>"
        ),
        ["Parts:", "Rest:"]
    );
}

#[test]
fn a_term_without_definition_is_an_item() {
    assert_eq!(
        blocks("<dl><dt>Term</dt></dl>"),
        vec![HBlock::List {
            ordered: false,
            start: None,
            numbers: None,
            items: vec![vec![p("Term")]],
            id: None
        }]
    );
}

#[test]
fn lists_keep_order_start_and_stray_content() {
    assert_eq!(
        blocks("<ol start=3 id=o><li>a</li><li><p>b</p><ul><li>c</li></ul></li><li></li></ol>"),
        vec![HBlock::List {
            ordered: true,
            start: Some(3),
            numbers: None,
            items: vec![
                vec![p("a")],
                vec![
                    p("b"),
                    HBlock::List {
                        ordered: false,
                        start: None,
                        numbers: None,
                        items: vec![vec![p("c")]],
                        id: None
                    }
                ],
                vec![],
            ],
            id: Some("o".into())
        }]
    );
    // A list put straight into a list (a common mistake) goes with the item before it.
    assert_eq!(
        blocks("<ul><li>a</li><ul><li>b</li></ul></ul>"),
        vec![HBlock::List {
            ordered: false,
            start: None,
            numbers: None,
            items: vec![vec![
                p("a"),
                HBlock::List {
                    ordered: false,
                    start: None,
                    numbers: None,
                    items: vec![vec![p("b")]],
                    id: None
                }
            ]],
            id: None
        }]
    );
    assert_eq!(
        blocks("<ol start=-2><li>a</li><li>b</li></ol>"),
        vec![HBlock::List {
            ordered: true,
            start: None,
            numbers: Some(vec![-2, -1]),
            items: vec![vec![p("a")], vec![p("b")]],
            id: None
        }]
    );
}

#[test]
fn item_numbers_follow_empty_items_values_and_reversed() {
    let ol = |numbers: Option<Vec<i64>>, items: Vec<Vec<HBlock>>| HBlock::List {
        ordered: true,
        start: None,
        numbers,
        items,
        id: None,
    };
    // An empty item still takes its number: B stays item 2.
    assert_eq!(
        blocks("<ol><li></li><li>B</li></ol>"),
        vec![ol(None, vec![vec![], vec![p("B")]])]
    );
    assert_eq!(
        blocks("<ol><li>a</li><li value=10>b</li><li>c</li></ol>"),
        vec![ol(
            Some(vec![1, 10, 11]),
            vec![vec![p("a")], vec![p("b")], vec![p("c")]]
        )]
    );
    assert_eq!(
        blocks("<ol reversed><li>a</li><li>b</li><li>c</li></ol>"),
        vec![ol(
            Some(vec![3, 2, 1]),
            vec![vec![p("a")], vec![p("b")], vec![p("c")]]
        )]
    );
    assert_eq!(
        blocks("<ol reversed start=10><li>a</li><li value=4>b</li><li>c</li></ol>"),
        vec![HBlock::List {
            ordered: true,
            start: Some(10),
            numbers: Some(vec![10, 4, 3]),
            items: vec![vec![p("a")], vec![p("b")], vec![p("c")]],
            id: None
        }]
    );
    // A value on an item of an unordered list numbers nothing.
    assert_eq!(
        blocks("<ul><li value=5>a</li></ul>"),
        vec![HBlock::List {
            ordered: false,
            start: None,
            numbers: None,
            items: vec![vec![p("a")]],
            id: None
        }]
    );
}

#[test]
fn text_in_a_list_before_the_first_item_is_a_paragraph_before_the_list() {
    assert_eq!(
        blocks("<ul>Intro<li>A</li>after</ul>"),
        vec![
            p("Intro"),
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![p("A"), p("after")]],
                id: None
            }
        ]
    );
}

#[test]
fn menu_is_a_list() {
    assert_eq!(
        blocks("<menu><li>Copy</li><li>Paste</li></menu>"),
        vec![HBlock::List {
            ordered: false,
            start: None,
            numbers: None,
            items: vec![vec![p("Copy")], vec![p("Paste")]],
            id: None
        }]
    );
}

#[test]
fn pre_language_comes_from_code_then_from_pre() {
    assert_eq!(
        blocks(
            "<pre class=\"language-js\"><code class=\"hl language-rust\">fn main() {}</code></pre>"
        ),
        vec![HBlock::Code {
            lang: Some("rust".into()),
            text: "fn main() {}".into(),
            id: None
        }]
    );
    assert_eq!(
        blocks("<pre id=c class=\"x language-python\"><code>x = 1</code></pre>"),
        vec![HBlock::Code {
            lang: Some("python".into()),
            text: "x = 1".into(),
            id: Some("c".into())
        }]
    );
    // Vendor forms are not read: no language is a lost hint, never a wrong one.
    assert_eq!(
        blocks("<pre class=\"lang-js brush: js\">x</pre>"),
        vec![HBlock::Code {
            lang: None,
            text: "x".into(),
            id: None
        }]
    );
}

#[test]
fn pre_unwraps_highlight_spans_and_keeps_the_text_exact() {
    assert_eq!(
        blocks(
            "<pre><code><span class=k>let</span>  <span class=n>x</span> =\t1;\n\
             <span class=c>// two  spaces</span><br>end\n</code></pre>"
        ),
        vec![HBlock::Code {
            lang: None,
            text: "let  x =\t1;\n// two  spaces\nend\n".into(),
            id: None
        }]
    );
}

#[test]
fn a_block_inside_pre_breaks_the_line() {
    assert_eq!(
        blocks("<pre>A<div>H</div>B</pre>"),
        vec![HBlock::Code {
            lang: None,
            text: "A\nH\nB".into(),
            id: None
        }]
    );
}

#[test]
fn details_keep_summary_and_open() {
    assert_eq!(
        blocks(
            "<details open id=d><summary>More</summary><p>Body</p></details>\
             <details><summary>Closed</summary>Text<summary>Second</summary></details>"
        ),
        vec![
            HBlock::Details {
                summary: t("More"),
                open: true,
                blocks: vec![p("Body")],
                id: Some("d".into())
            },
            HBlock::Details {
                summary: t("Closed"),
                open: false,
                blocks: vec![p("Text"), p("Second")],
                id: None
            },
        ]
    );
}

#[test]
fn details_without_summary_keep_their_content() {
    assert_eq!(
        blocks("<details><p>Body</p></details>"),
        vec![HBlock::Details {
            summary: vec![],
            open: false,
            blocks: vec![p("Body")],
            id: None
        }]
    );
}

#[test]
fn a_block_inside_summary_heading_or_caption_is_a_space() {
    assert_eq!(
        blocks("<details><summary><h2>Title</h2>more</summary>x</details>"),
        vec![HBlock::Details {
            summary: t("Title more"),
            open: false,
            blocks: vec![p("x")],
            id: None
        }]
    );
    assert_eq!(
        blocks("<h2>One<div>Two</div></h2>"),
        vec![HBlock::Heading {
            level: 2,
            inlines: t("One Two"),
            id: None
        }]
    );
}

#[test]
fn figure_keeps_its_caption() {
    assert_eq!(
        blocks("<figure id=f><p>Body</p><figcaption>The <b>caption</b></figcaption></figure>"),
        vec![HBlock::Figure {
            blocks: vec![p("Body")],
            caption: vec![
                t("The ").remove(0),
                HInline::Text {
                    text: "caption".into(),
                    em: false,
                    strong: true,
                    strike: false,
                    code: false
                }
            ],
            id: Some("f".into())
        }]
    );
}

#[test]
fn aside_is_an_aside() {
    assert_eq!(
        blocks("<p>Main</p><aside id=s><p>Side</p></aside>"),
        vec![
            p("Main"),
            HBlock::Aside {
                blocks: vec![p("Side")],
                id: Some("s".into())
            }
        ]
    );
}

#[test]
fn hr_is_a_rule() {
    assert_eq!(
        blocks("<p>A</p><hr><p>B</p>"),
        vec![p("A"), HBlock::Rule, p("B")]
    );
}

#[test]
fn hgroup_keeps_its_children() {
    assert_eq!(
        blocks("<hgroup><h1>Title</h1><p>Subtitle</p></hgroup>"),
        vec![
            HBlock::Heading {
                level: 1,
                inlines: t("Title"),
                id: None
            },
            p("Subtitle"),
        ]
    );
}

#[test]
fn address_paragraphs_have_role_address() {
    let a = |s: &str| HBlock::Paragraph {
        inlines: t(s),
        role: Some("address"),
        id: None,
    };
    assert_eq!(
        blocks("<address>Ann Example<p>Street 1</p></address><p>After</p>"),
        vec![a("Ann Example"), p("Street 1"), p("After")]
    );
    // The first paragraph of the address itself; a list item inside it gets no role.
    assert_eq!(
        blocks("<address><ul><li>x</li></ul><p>Ann</p><p>Street 1</p></address>"),
        vec![
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![p("x")]],
                id: None
            },
            a("Ann"),
            p("Street 1"),
        ]
    );
}

#[test]
fn blockquote_cite_goes_into_the_quote() {
    assert_eq!(
        blocks("<blockquote cite=\"https://example.org/a\" id=q><p>Said</p></blockquote>"),
        vec![HBlock::Quote {
            blocks: vec![p("Said")],
            cite: Some("https://example.org/a".into()),
            mail: false,
            id: Some("q".into())
        }]
    );
}

#[test]
fn unknown_and_custom_elements_give_their_content() {
    assert_eq!(
        blocks(
            "<p>Hello <x-name>Bob</x-name>!</p><my-card><p>Inside</p></my-card><blink>Old</blink>"
        ),
        vec![p("Hello Bob!"), p("Inside"), p("Old")]
    );
}

#[test]
fn gmail_reply_header_div_stays_its_own_paragraph_before_the_blockquote() {
    let got = blocks(
        "<div dir=\"ltr\">Thanks!</div><br><div class=\"gmail_quote\">\
         <div dir=\"ltr\" class=\"gmail_attr\">On Mon, Nov 23, 2026 at 9:00 AM Ann \
         &lt;ann@example.org&gt; wrote:<br></div>\
         <blockquote class=\"gmail_quote\" style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;\
         padding-left:1ex\">Original</blockquote></div>",
    );
    assert_eq!(
        got,
        vec![
            p("Thanks!"),
            p("On Mon, Nov 23, 2026 at 9:00 AM Ann <ann@example.org> wrote:"),
            HBlock::Quote {
                blocks: vec![p("Original")],
                cite: None,
                mail: false,
                id: None
            },
        ]
    );
    // Without the wrapper the text before the quote is its own paragraph too.
    assert_eq!(
        blocks("On Mon, Ann wrote:<blockquote>Original</blockquote>"),
        vec![
            p("On Mon, Ann wrote:"),
            HBlock::Quote {
                blocks: vec![p("Original")],
                cite: None,
                mail: false,
                id: None
            },
        ]
    );
}

#[test]
fn hidden_content_is_left_out_and_counted() {
    let w = walked(
        "<p>Shown</p><div hidden><p>Secret plan</p></div><p style=\"display:none\">Gone</p>\
         <ul><li>a</li><li hidden>b</li></ul><script>var token = 'SESSION123';</script>\
         <p>After<span hidden>X</span></p>",
    );
    let dump = texts(&w.blocks);
    assert!(!dump.contains("Secret"), "{dump}");
    assert!(!dump.contains("Gone"), "{dump}");
    assert!(!dump.contains("SESSION123"), "{dump}");
    assert!(!dump.contains('X'), "{dump}");
    assert_eq!(
        w.blocks,
        vec![
            p("Shown"),
            HBlock::List {
                ordered: false,
                start: None,
                numbers: None,
                items: vec![vec![p("a")]],
                id: None
            },
            p("After"),
        ]
    );
    assert_eq!(w.facts.hidden, 4);
    assert_eq!(w.facts.hidden_first.as_deref(), Some("Secret plan"));
}

#[test]
fn walk_is_the_same_for_the_same_tree() {
    let html = "<h1>T</h1><dl><dt>a</dt><dd>b</dd></dl><pre class=language-c>x</pre>\
                <details><summary>s</summary>d</details><ol><li>1</li></ol>";
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    let run = || {
        walk(
            &t,
            &h,
            &ControlMap::default(),
            &WalkOptions::default(),
            &Caps::default(),
            &mut || true,
        )
    };
    let first = run();
    assert_eq!(first, run());
    assert_eq!(first.blocks, blocks(html));
}

#[test]
fn content_later_tasks_read_is_not_shown_as_text() {
    // iframe content (raw markup) and form values (C2): not read here. svg and math are read
    // as a picture and a formula (B7c): their text, styles and TeX are facts of those, never
    // text runs, and an SVG script is nowhere.
    let b = blocks(
        "<p>Before</p><svg><script>SVGSCRIPT</script><style>.a{}</style><text>SVGTEXT</text></svg>\
         <math><mi>x</mi><annotation encoding=\"application/x-tex\">LATEX</annotation></math>\
         <iframe><p>FRAMEMARKUP</p></iframe><select><option>OPTION</option></select>\
         <textarea>TYPED</textarea><p>After</p>",
    );
    let dump = texts(&b);
    for s in ["SVGSCRIPT", "FRAMEMARKUP", "OPTION", "TYPED"] {
        assert!(!dump.contains(s), "{s} in {dump}");
    }
    let mut runs = String::new();
    for x in &b {
        if let HBlock::Paragraph { inlines, .. } = x {
            for i in inlines {
                if let HInline::Text { text, .. } = i {
                    runs.push_str(text);
                    runs.push('|');
                }
            }
        }
    }
    for s in ["SVGTEXT", "LATEX", ".a"] {
        assert!(!runs.contains(s), "{s} in {runs}");
    }
    assert!(runs.contains("Before") && runs.contains("After"), "{runs}");
}

#[test]
fn content_later_tasks_read_is_counted() {
    // Each select and textarea left out here is counted, so nothing is silent; svg and math
    // are read (B7c), so they are no longer counted.
    let w = walked(
        "<svg><text>a</text></svg><p>x<math><mi>y</mi></math></p><select><option>o</option>\
         </select><textarea>t</textarea><div hidden><svg></svg></div>",
    );
    assert_eq!(w.facts.not_read, 2);
}

#[test]
fn frameset_noframes_markup_is_read_never_shown_as_tags() {
    // noframes holds raw text in the HTML parser; in a frameset page the parser reads it again
    // as HTML (listed.rs `frameset_reads_noframes`), so its markup is never shown as text.
    let w = walked(
        "<html><head></head><frameset><frame src=a.html></frameset>\
         <noframes><p>Only text</p></noframes></html>",
    );
    let dump = texts(&w.blocks);
    assert!(!dump.contains("<p>"), "{dump}");
    assert_eq!(w.blocks, vec![p("Only text")]);
    // Plain text without markup is the text a reader sees.
    let w = walked(
        "<html><head></head><frameset><frame src=a.html></frameset>\
         <noframes>Your browser has no frames.</noframes></html>",
    );
    assert_eq!(w.blocks, vec![p("Your browser has no frames.")]);
}

#[test]
fn frameset_noframes_inside_head_is_read() {
    let w = walked(
        "<html><head><title>T</title><noframes>Plain words.</noframes></head>\
         <frameset><frame src=a.html></frameset></html>",
    );
    assert_eq!(w.blocks, vec![p("Plain words.")]);
}

#[test]
fn noembed_and_noframes_outside_a_frameset_are_hidden() {
    let w = walked("<p>A</p><noembed><p>N</p></noembed><noframes>F</noframes>");
    assert_eq!(w.blocks, vec![p("A")]);
}

#[test]
fn below_the_depth_cap_a_hidden_run_does_not_glue_or_lead_with_a_break() {
    // 300 levels: the content is lifted flat under the element at the cap. The break the cap
    // keeps between the runs still splits the blocks, and the first shown text does not
    // start with it.
    let deep = "<div>".repeat(300);
    assert_eq!(
        blocks(&format!("<body>{deep}<div>X<div hidden>H</div></div>B")),
        vec![p("X"), p("B")]
    );
    assert_eq!(
        blocks(&format!("<body>{deep}<div hidden>H</div>B")),
        vec![p("B")]
    );
}

#[test]
fn below_the_depth_cap_a_hidden_element_breaks_no_line() {
    // The same page above and below the cap reads the same: a hidden element between two
    // runs adds no line break and does not split the paragraph.
    for levels in [10, 300] {
        let deep = "<div>".repeat(levels);
        assert_eq!(
            blocks(&format!("<body>{deep}<div>A<div hidden>H</div>B</div>")),
            vec![p("AB")],
            "{levels}"
        );
    }
    for levels in [10, 252] {
        let deep = "<div>".repeat(levels);
        assert_eq!(
            blocks(&format!("<body>{deep}<pre>A<div hidden>H</div>B</pre>")),
            vec![HBlock::Code {
                lang: None,
                text: "AB".into(),
                id: None
            }],
            "{levels}"
        );
    }
}

#[test]
fn below_the_depth_cap_a_source_line_break_after_inline_markup_is_white_space() {
    // Runs of different parents stay apart below the cap; only an inline element stood
    // between these, so the page's own line break is white space, not a block boundary.
    let deep = "<div>".repeat(300);
    assert_eq!(
        blocks(&format!("<body>{deep}<b>A</b>\nB")),
        vec![HBlock::Paragraph {
            inlines: vec![
                HInline::Text {
                    text: "A".into(),
                    em: false,
                    strong: true,
                    strike: false,
                    code: false
                },
                t(" B").remove(0)
            ],
            role: None,
            id: None
        }]
    );
}

#[test]
fn below_the_depth_cap_pre_keeps_the_page_own_blank_lines() {
    let deep = "<div>".repeat(252);
    assert_eq!(
        blocks(&format!(
            "<body>{deep}<pre><span>}}</span>\n\n<span>fn</span></pre>"
        )),
        vec![HBlock::Code {
            lang: None,
            text: "}\n\nfn".into(),
            id: None
        }]
    );
}

#[test]
fn below_the_depth_cap_pre_does_not_double_a_break() {
    // body is at depth 2, so 252 divs put the pre at 255, one above the cap of 256: its
    // content is flattened into it.
    let deep = "<div>".repeat(252);
    let code = |text: &str| HBlock::Code {
        lang: None,
        text: text.into(),
        id: None,
    };
    assert_eq!(
        blocks(&format!("<body>{deep}<pre>A<div hidden>H</div>\nB</pre>")),
        vec![code("A\nB")]
    );
    assert_eq!(
        blocks(&format!("<body>{deep}<pre><div hidden>H</div>B</pre>")),
        vec![code("B")]
    );
    assert_eq!(
        blocks(&format!(
            "<body>{deep}<pre><div>X<div hidden>H</div></div>B</pre>"
        )),
        vec![code("X\nB")]
    );
}

#[test]
fn the_walk_stops_when_tick_says_so_with_what_was_done() {
    let t = tree("<p>One</p><blockquote><p>Two</p><p>Three</p></blockquote><p>Four</p>");
    let h = hidden(&t, &[], &|_| false);
    // Count the nodes a full walk visits, then stop a few before the end.
    let mut n = 0u32;
    let full = walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || {
            n += 1;
            true
        },
    );
    assert!(!full.facts.stopped);
    let mut left = n - 4;
    let part = walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &Caps::default(),
        &mut || {
            if left == 0 {
                return false;
            }
            left -= 1;
            true
        },
    );
    assert!(part.facts.stopped);
    // The open quote is closed with what it had; nothing after the stop is in.
    let dump = texts(&part.blocks);
    assert!(dump.contains("One") && dump.contains("Two"), "{dump}");
    assert!(!dump.contains("Four"), "{dump}");
    assert!(
        matches!(part.blocks.get(1), Some(HBlock::Quote { .. })),
        "{dump}"
    );
}

#[test]
fn walk_work_is_one_step_per_node() {
    let small = tree(&"<p>a <b>b</b></p>".repeat(100));
    let large = tree(&"<p>a <b>b</b></p>".repeat(1000));
    let cost = |t: &Tree| {
        let h = hidden(t, &[], &|_| false);
        let before = work_steps();
        walk(
            t,
            &h,
            &ControlMap::default(),
            &WalkOptions::default(),
            &Caps::default(),
            &mut || true,
        );
        work_steps().zip(before).map(|(a, b)| a - b)
    };
    if let (Some(s), Some(l)) = (cost(&small), cost(&large)) {
        assert!(s > 0);
        // 4 nodes per repeat; ten times the page costs about ten times the work.
        assert!(l <= s * 11, "{s} {l}");
        assert!(l as usize <= large.len() * 2, "{l} {}", large.len());
    }
}

/// Which tables a generated fragment holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tables {
    No,
    /// Tables whose cells hold text, lists, forms and tables. Below the depth cap a list
    /// reads as paragraphs, but the table decision is the same.
    Flat,
    /// Also headings in cells, which the depth cap reads as paragraphs.
    Blocks,
}

/// A small fixed-seed generator for the metamorphic test (xorshift64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A short sequence of shown and hidden block and inline elements (`div`, `p`, `span`, marks,
/// links, raised text, ruby, `abbr`, `q`, `time`, `data`, `meter`, empty elements with an id)
/// and text, at most two levels deep; with `tables`, also tables with hidden cells and rows,
/// spans, ids and sort keys. Words are
/// numbered, so a glued or lost word shows; some are bare numbers, so raised text maps to
/// Unicode, the others take the `^(...)` form.
fn fragment(rng: &mut Rng, depth: u32, word: &mut u32, tables: Tables) -> String {
    const TAGS: [(&str, &str); 15] = [
        ("div", ""),
        ("p", ""),
        ("span", ""),
        ("em", ""),
        ("strong", ""),
        ("a", " href=u"),
        ("sub", ""),
        ("sup", ""),
        ("abbr", " title=T"),
        ("q", ""),
        ("ruby", ""),
        ("b", ""),
        ("time", " datetime=D"),
        ("data", " value=V"),
        ("meter", " value=1 max=2"),
    ];
    let mut out = String::new();
    for _ in 0..=rng.below(4) {
        if rng.below(8) == 0 {
            // An empty element with an id: it marks a place, with no content of its own.
            *word += 1;
            let tag = ["span", "div"][rng.below(2) as usize];
            out.push_str(&format!("<{tag} id=i{word}></{tag}>"));
            continue;
        }
        if depth == 0 || rng.below(3) == 0 {
            *word += 1;
            if rng.below(4) == 0 {
                out.push_str(&format!(" {word} "));
            } else {
                out.push_str(&format!("w{word}"));
            }
            continue;
        }
        if tables != Tables::No && rng.below(4) == 0 {
            out.push_str(&table(rng, depth - 1, word, tables));
            continue;
        }
        let (tag, attrs) = TAGS[rng.below(TAGS.len() as u64) as usize];
        let attr = if rng.below(3) == 0 { " hidden" } else { "" };
        let inner = fragment(rng, depth - 1, word, tables);
        if tag == "ruby" {
            let reading = fragment(rng, depth - 1, word, tables);
            out.push_str(&format!(
                "<ruby{attr}>{inner}<rp>(</rp><rt>{reading}</rt><rp>)</rp></ruby>"
            ));
        } else {
            out.push_str(&format!("<{tag}{attrs}{attr}>{inner}</{tag}>"));
        }
    }
    out
}

/// A small table: an optional role, caption and row group, one to three rows of one to three
/// cells (some `th`, some hidden, some with spans, ids or a sort key), some rows hidden, each
/// cell holding a fragment, some also a list next to it, a form or a nested table (with
/// [`Tables::Blocks`] also a heading), so data tables, layout tables and nested tables all
/// come up.
fn table(rng: &mut Rng, depth: u32, word: &mut u32, tables: Tables) -> String {
    let role = ["", "", "", " role=presentation", " role=table"][rng.below(5) as usize];
    let mut out = format!("<table{role}>");
    if rng.below(3) == 0 {
        *word += 1;
        out.push_str(&format!("<caption>c{word}</caption>"));
    }
    let group = ["", "tbody", "thead"][rng.below(3) as usize];
    if !group.is_empty() {
        out.push_str(&format!("<{group}>"));
    }
    for _ in 0..=rng.below(3) {
        let hide = if rng.below(6) == 0 { " hidden" } else { "" };
        let id = if rng.below(6) == 0 {
            *word += 1;
            format!(" id=r{word}")
        } else {
            String::new()
        };
        out.push_str(&format!("<tr{hide}{id}>"));
        for _ in 0..=rng.below(3) {
            let tag = ["td", "td", "td", "th"][rng.below(4) as usize];
            let mut attrs = String::new();
            match rng.below(10) {
                0 => attrs.push_str(" hidden"),
                1 => attrs.push_str(" rowspan=2"),
                2 => attrs.push_str(" colspan=2"),
                3 => attrs.push_str(" rowspan=0"),
                4 => {
                    *word += 1;
                    attrs.push_str(&format!(" id=c{word}"));
                }
                5 => attrs.push_str(" data-sort-value=k"),
                _ => {}
            }
            let mut inner = if depth == 0 {
                *word += 1;
                format!("w{word}")
            } else {
                fragment(rng, depth, word, Tables::No)
            };
            *word += 1;
            match rng.below(10) {
                0 if tables == Tables::Blocks => {
                    inner.insert_str(0, &format!("<h3>h{word}</h3>"));
                }
                1 => inner.push_str(&format!("<ul><li>l{word}</li></ul>")),
                2 => inner.push_str(&format!("<form>f{word}</form>")),
                3 if depth > 0 => inner.push_str(&table(rng, depth - 1, word, tables)),
                _ => {}
            }
            out.push_str(&format!("<{tag}{attrs}>{inner}</{tag}>"));
        }
        out.push_str("</tr>");
    }
    if !group.is_empty() {
        out.push_str(&format!("</{group}>"));
    }
    out.push_str("</table>");
    out
}

/// Metamorphic: a page nested past the depth cap reads like the same page above it. The
/// reviewer's probes come first, then generated sequences.
#[test]
fn below_the_depth_cap_shown_and_hidden_runs_read_as_above_it() {
    let mut cases: Vec<String> = [
        "<div>X</div><div hidden>H</div>B",
        "<p>X</p><div hidden>H</div>B",
        "<div>X</div><p hidden>H</p>B",
        "<div>A<p>M</p><div hidden>H</div>B</div>",
        "<div>A<div hidden>H</div>B</div>",
        "<div>X<div hidden>H</div></div>B",
        "<b>A</b> B",
        "<p>a <em>b <strong>c</strong></em> d</p>",
        "<a href=u>x<div>y</div>z</a>",
        "<p>A<br>B<wbr>C</p>",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let mut rng = Rng(0x5eed_b3a2);
    for _ in 0..400 {
        let mut word = 0;
        cases.push(fragment(&mut rng, 2, &mut word, Tables::No));
    }
    // Tables: the cap cuts them at the table, its row group, a row or a cell, wherever it
    // falls in the 300 levels and in `pre`.
    let mut rng = Rng(0x7ab1_e5b4);
    for _ in 0..200 {
        let mut word = 0;
        cases.push(fragment(&mut rng, 2, &mut word, Tables::Flat));
    }
    // Below the cap a list reads as paragraphs (in flow too), so with lists the table
    // decisions are compared, not the blocks.
    let decision = |html: &str| {
        let w = walked(html);
        let tables = w
            .blocks
            .iter()
            .filter(|b| matches!(b, HBlock::Table(_)))
            .count();
        (tables, w.facts.layout_tables, w.facts.nested_tables)
    };
    for case in &cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        if case.contains("<ul") {
            for levels in [249, 250, 251, 252, 253, 300] {
                assert_eq!(
                    decision(&page(levels)),
                    decision(&page(10)),
                    "{levels}: {case}"
                );
            }
            continue;
        }
        assert_eq!(blocks(&page(300)), blocks(&page(10)), "flow: {case}");
        if case.contains("<table") {
            // The cap at the table, its row group, a row or a cell.
            for levels in 249..=253 {
                assert_eq!(blocks(&page(levels)), blocks(&page(10)), "{levels}: {case}");
            }
        }
        // In `pre`: 252 divs put it one above the cap, so its content is flattened into it.
        let pre = |levels: usize| format!("<body>{}<pre>{case}</pre>", "<div>".repeat(levels));
        assert_eq!(blocks(&pre(252)), blocks(&pre(10)), "pre: {case}");
    }
}

/// Metamorphic: content wrapped in a markless 1x1 table (page layout, no role) reads as the
/// content alone: the table is unwrapped and its content read as flow again, values of `data`
/// and `time` included.
#[test]
fn a_markless_one_cell_table_reads_as_its_content() {
    let mut cases: Vec<String> = [
        "<data value=5>five</data> and <data value=6>6</data>",
        "<span id=a></span><data value=V></data><p>x</p>",
        "<em>x <data value=V>y</data> </em>z",
        "<a href=u><data value=W>w</data></a> tail",
        "<p>a</p><p id=b>b</p>",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let mut rng = Rng(0x1a70_07b4);
    for _ in 0..300 {
        let mut word = 0;
        cases.push(fragment(&mut rng, 2, &mut word, Tables::No));
    }
    let mut rng = Rng(0x0e57_ed7a);
    for _ in 0..100 {
        let mut word = 0;
        cases.push(fragment(&mut rng, 2, &mut word, Tables::Blocks));
    }
    for case in &cases {
        // Nothing follows: an id at the end of a cell stays in the cell, it never goes into
        // a block after the table.
        let alone = blocks(&format!("<body>{case}"));
        let wrapped = blocks(&format!("<body><table><tr><td>{case}</td></tr></table>"));
        assert_eq!(wrapped, alone, "{case}");
    }
}

/// Metamorphic: in a data table a `data` value is the cell's sort key and is never written,
/// so a cell reads as the same cell with each `data` element turned into a `span`.
#[test]
fn a_data_value_in_a_data_cell_is_not_written() {
    let mut cases: Vec<String> = [
        "<a href=u><data value=W></data></a>x",
        "<sup><data value=3>2</data></sup>",
        "<abbr title=T>A<data value=V>v</data></abbr> <abbr title=T>A</abbr>",
        "<em>x <data value=V>y</data> </em>z",
        // Shapes the generator found: a space before ids, at a line start, at a line end,
        // and across marks.
        "<span> 1 <data value=V> 2 <span id=i3></span></data>w4w5</span>",
        "<data value=V><abbr title=T hidden> 1 w2</abbr></data> 5 <span id=i6></span>w7",
        "<div>w1</div> 10 <data value=V><abbr title=T hidden>w11</abbr></data>",
        "<data value=V>w1 2 <em>w4 5 </em></data><span id=i6></span> 7 w8",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let mut rng = Rng(0xda7a_5e11);
    for _ in 0..800 {
        let mut word = 0;
        cases.push(fragment(&mut rng, 2, &mut word, Tables::No));
    }
    let rows = |b: Vec<HBlock>| -> Vec<Vec<Vec<Vec<HInline>>>> {
        b.into_iter()
            .filter_map(|b| match b {
                HBlock::Table(t) => Some(
                    t.rows
                        .into_iter()
                        .map(|r| r.into_iter().map(|c| c.inlines).collect())
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    };
    for case in &cases {
        if !case.contains("<data") {
            continue;
        }
        let page =
            |c: &str| format!("<body><table><tr><th>K</th></tr><tr><td>{c}</td></tr></table>");
        let spans = case
            .replace("<data value=V", "<span")
            .replace("<data value=W", "<span")
            .replace("<data value=3", "<span")
            .replace("</data>", "</span>");
        assert_eq!(
            rows(blocks(&page(case))),
            rows(blocks(&page(&spans))),
            "{case}"
        );
    }
}

#[test]
fn a_blockquote_of_type_cite_is_marked_as_mail() {
    let mail = |html: &str| match blocks(html).as_slice() {
        [HBlock::Quote { mail, .. }] => *mail,
        other => panic!("{other:?}"),
    };
    assert!(mail(
        "<blockquote type=\"cite\"><p>Earlier</p></blockquote>"
    ));
    assert!(mail(
        "<blockquote type=\" CITE \"><p>Earlier</p></blockquote>"
    ));
    assert!(!mail("<blockquote><p>Said</p></blockquote>"));
    assert!(!mail("<blockquote type=\"quote\"><p>Said</p></blockquote>"));
    assert!(!mail("<blockquote cite=\"cite\"><p>Said</p></blockquote>"));
}

/// A no-break space in the shown text (a spacer such as `&nbsp;` after a flag) does not make
/// it differ from a value or a full form: the comparison folds Unicode white space. The
/// written text keeps it.
#[test]
fn a_no_break_space_does_not_make_a_value_differ() {
    let b = blocks("<p><data value=\"5\">\u{a0}5</data></p>");
    assert_eq!(b, vec![p("\u{a0}5")], "{b:?}");
    let b = blocks("<p><abbr title=\"NATO\">NATO\u{a0}</abbr></p>");
    assert!(!texts(&b).contains("(NATO)"), "{b:?}");
    // A value that really differs is still written.
    let b = blocks("<p><data value=\"6\">\u{a0}5</data></p>");
    assert!(texts(&b).contains("(6)"), "{b:?}");
    let b = blocks("<p><abbr title=\"North Atlantic\">NATO\u{a0}</abbr></p>");
    assert!(texts(&b).contains("(North Atlantic)"), "{b:?}");
}
