// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scripts, data blocks, frames, templates and custom elements (spec 12.6 and 13): listed or
//! counted, never run or loaded; the text of a script never reaches the blocks or the list.

use htmlparts::{
    Caps, ControlMap, HBlock, Listed, MAX_CUSTOM_NAME_BYTES, MAX_CUSTOM_NAMES, Tree, WalkOptions,
    Walked, hidden, parse_html, parse_page, walk, work_steps,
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

fn walked(html: &str) -> Walked {
    walk_tree(&tree(html))
}

fn dump(w: &Walked) -> String {
    format!("{w:?}")
}

fn frame(kind: &'static str, target: Option<&str>) -> Listed {
    Listed::Frame {
        kind,
        target: target.map(str::to_owned),
        title: None,
        width: None,
        height: None,
        srcdoc_bytes: None,
    }
}

#[test]
fn inline_script_text_appears_nowhere() {
    let w = walked(
        "<html><head><script>var head = 'TOKENHEAD';</script></head><body>\
         <script>var s = 'TOKENBODY';</script>\
         <script id=\"__NEXT_DATA__\" type=\"application/json\">{\"t\":\"TOKENNEXT\"}</script>\
         <p onclick=\"steal('TOKENHANDLER')\">Shown</p>\
         <noscript><p>No script text</p></noscript></body></html>",
    );
    let d = dump(&w);
    for token in ["TOKENHEAD", "TOKENBODY", "TOKENNEXT", "TOKENHANDLER"] {
        assert!(!d.contains(token), "{token} in {d}");
    }
    assert!(d.contains("Shown"), "{d}");
    assert!(d.contains("No script text"), "{d}");
    assert_eq!(
        w.listed,
        vec![
            Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(23),
                cut_by: None,
            },
            Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(20),
                cut_by: None,
            },
            Listed::DataBlock {
                media_type: "application/json".into(),
                id: Some("__NEXT_DATA__".into()),
                bytes: Some(17),
                cut_by: None,
            },
        ]
    );
    assert_eq!(w.facts.handlers, 1);
    assert!(w.json_ld.is_empty());
    // A `noframes` inside `noframes` content stays raw text: never shown, never named, at
    // every depth cap. It is counted as left out.
    for depth in [1, 2, 3, 4, 5, 6, 8, 256] {
        let w = walk_capped(NESTED_NOFRAMES, depth);
        let d = dump(&w);
        for token in ["NF_TOK", "RAWTAG"] {
            assert!(!d.contains(token), "{token} at depth {depth} in {d}");
        }
        assert!(dump_blocks(&w.blocks).contains("Outer"), "{d}");
        assert_eq!(w.facts.noframes_raw, 1, "depth {depth}");
    }
}

/// A frameset page whose `noframes` content holds a `noframes` of its own: the inner one is
/// raw text in the content parse too.
const NESTED_NOFRAMES: &str = "<html><frameset><frame src=\"a.html\"></frameset><noframes>\
                               <p>Outer</p><noframes><b>RAWTAG</b> &amp;amp; \
                               <script>NF_TOK</script></noframes></html>";

#[test]
fn script_types_follow_the_html_standard() {
    let w = walked(
        "<script src=\"a.js\"></script>\
         <script type=\" TEXT/JavaScript \">1</script>\
         <script type=\"module\" src=\"m.js\"></script>\
         <script type=\"\">22</script>\
         <script language=\"JavaScript1.5\">333</script>\
         <script type=\"text/javascript; charset=utf-8\">4444</script>\
         <script type=\"importmap\">{}</script>\
         <script type=\"speculationrules\">{}</script>\
         <script language=\"vbscript\">x</script>",
    );
    let script = |t: Option<&str>, src: Option<&str>, n: u64| Listed::Script {
        media_type: t.map(str::to_owned),
        src: src.map(str::to_owned),
        inline_bytes: Some(n),
        cut_by: None,
    };
    let data = |t: &str, n: u64| Listed::DataBlock {
        media_type: t.into(),
        id: None,
        bytes: Some(n),
        cut_by: None,
    };
    assert_eq!(
        w.listed,
        vec![
            script(None, Some("a.js"), 0),
            script(Some("TEXT/JavaScript"), None, 1),
            script(Some("module"), Some("m.js"), 0),
            script(None, None, 2),
            script(None, None, 3),
            // A type with parameters is no JavaScript type: a browser does not run it.
            data("text/javascript; charset=utf-8", 4),
            data("importmap", 2),
            data("speculationrules", 2),
            // `language` names the type `text/vbscript`: a data block, never run.
            data("text/vbscript", 1),
        ]
    );
}

#[test]
fn data_block_is_listed_with_size() {
    let next = "{\"props\":{\"page\":\"x\"}}";
    let w = walked(&format!(
        "<p>Before</p><script id=\" __NEXT_DATA__ \" type=\"application/json\">{next}</script>\
         <p>After</p>"
    ));
    assert_eq!(
        w.listed,
        vec![Listed::DataBlock {
            media_type: "application/json".into(),
            id: Some(" __NEXT_DATA__ ".into()),
            bytes: Some(next.len() as u64),
            cut_by: None,
        }]
    );
    assert!(!dump(&w).contains("props"));
    assert!(w.json_ld.is_empty());
}

#[test]
fn json_ld_text_goes_only_to_json_ld() {
    let ld = "{\"@type\":\"Article\",\"name\":\"LDNAME\"}";
    let w = walked(&format!(
        "<html><head><script type=\"application/ld+json\">{ld}</script>\
         <script type=\"Application/LD+JSON; charset=utf-8\">[1]</script>\
         <script>var notld = 'SCRIPTTEXT';</script></head>\
         <body><p>Body</p></body></html>"
    ));
    assert_eq!(w.json_ld, vec![ld.to_string(), "[1]".to_string()]);
    // Listed as data blocks with their size; the text is in `json_ld` only.
    assert_eq!(
        w.listed[0],
        Listed::DataBlock {
            media_type: "application/ld+json".into(),
            id: None,
            bytes: Some(ld.len() as u64),
            cut_by: None,
        }
    );
    let rest = format!("{:?} {:?} {:?}", w.blocks, w.listed, w.facts);
    assert!(!rest.contains("LDNAME"), "{rest}");
    assert!(!format!("{w:?}").contains("SCRIPTTEXT"));
}

#[test]
fn iframe_is_listed_never_loaded() {
    let w = walked(
        "<p>Watch <iframe id=\"player\" src=\"https://video.example/embed/1\" title=\"Clip\" \
         width=\"640\" height=\"360\">RAWFRAMETEXT</iframe> here.</p>\
         <iframe name=\"side\" src=\"side.html\"></iframe>\
         <div hidden><iframe src=\"https://track.example/\"></iframe></div>",
    );
    assert_eq!(
        w.listed,
        vec![
            Listed::Frame {
                kind: "iframe",
                target: Some("https://video.example/embed/1".into()),
                title: Some("Clip".into()),
                width: Some("640".into()),
                height: Some("360".into()),
                srcdoc_bytes: None,
            },
            // No title: its name.
            Listed::Frame {
                kind: "iframe",
                target: Some("side.html".into()),
                title: Some("side".into()),
                width: None,
                height: None,
                srcdoc_bytes: None,
            },
        ]
    );
    let d = dump(&w);
    assert!(!d.contains("RAWFRAMETEXT"), "{d}");
    // Its id is a place a link can land on.
    assert!(d.contains("Id(\"player\")"), "{d}");
}

#[test]
fn frame_content_in_xhtml_is_not_read() {
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
                <iframe src=\"a.html\"><p id=\"inside\">INSIDEFRAME</p>\
                <script>INSIDESCRIPT</script></iframe><p>After</p></body></html>";
    let (parsed, _) = parse_page(page, true, &Caps::default(), &mut || true);
    let w = walk_tree(&parsed.tree);
    let d = dump(&w);
    assert!(!d.contains("INSIDEFRAME"), "{d}");
    assert!(!d.contains("INSIDESCRIPT"), "{d}");
    // The script inside is still counted.
    assert_eq!(
        w.listed,
        vec![
            frame("iframe", Some("a.html")),
            Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(12),
                cut_by: None,
            },
        ]
    );
}

#[test]
fn object_fallback_text_is_read() {
    let w = walked(
        "<object data=\"movie.swf\" type=\"application/x-shockwave-flash\" width=\"400\">\
         <p>Fallback words</p></object>\
         <canvas width=\"300\" height=\"150\">Canvas fallback</canvas>\
         <embed src=\"tune.mid\" height=\"20\"><object data=\"javascript:alert(1)\">JS fallback</object>",
    );
    assert_eq!(
        w.listed,
        vec![
            Listed::Frame {
                kind: "object",
                target: Some("movie.swf".into()),
                title: None,
                width: Some("400".into()),
                height: None,
                srcdoc_bytes: None,
            },
            Listed::Frame {
                kind: "canvas",
                target: None,
                title: None,
                width: Some("300".into()),
                height: Some("150".into()),
                srcdoc_bytes: None,
            },
            Listed::Frame {
                kind: "embed",
                target: Some("tune.mid".into()),
                title: None,
                width: None,
                height: Some("20".into()),
                srcdoc_bytes: None,
            },
            frame("object", Some("javascript:alert(1)")),
        ]
    );
    let d = dump_blocks(&w.blocks);
    assert!(d.contains("Fallback words"), "{d}");
    assert!(d.contains("Canvas fallback"), "{d}");
    assert!(d.contains("JS fallback"), "{d}");
}

fn dump_blocks(b: &[HBlock]) -> String {
    format!("{b:?}")
}

#[test]
fn srcdoc_is_listed_with_its_length() {
    let w = walked(
        "<iframe srcdoc=\"&lt;p&gt;SRCDOCTEXT&lt;/p&gt;\" src=\"x.html\"></iframe>\
         <iframe srcdoc=\"\"></iframe>",
    );
    assert_eq!(
        w.listed,
        vec![
            Listed::Frame {
                kind: "iframe",
                target: Some("x.html".into()),
                title: None,
                width: None,
                height: None,
                srcdoc_bytes: Some(17),
            },
            Listed::Frame {
                kind: "iframe",
                target: None,
                title: None,
                width: None,
                height: None,
                srcdoc_bytes: Some(0),
            },
        ]
    );
    assert!(!dump(&w).contains("SRCDOCTEXT"));
}

#[test]
fn frameset_reads_noframes() {
    let w = walked(
        "<html><head><title>T</title></head><frameset cols=\"50%,50%\">\
         <frame src=\"left.html\" name=\"left\"><frame src=\"right.html\" title=\"Right side\">\
         </frameset><noframes><h1>Welcome</h1><p>Tom &amp; Jerry <b>read</b> \
         <a href=\"left.html\">this</a>.</p><script>NOFRAMESSCRIPT</script></noframes></html>",
    );
    let d = dump_blocks(&w.blocks);
    assert!(d.contains("Welcome"), "{d}");
    assert!(d.contains("Tom & Jerry "), "{d}");
    assert!(!d.contains("&amp;"), "{d}");
    assert!(!d.contains("<p>"), "{d}");
    assert!(!d.contains("NOFRAMESSCRIPT"), "{d}");
    assert!(
        matches!(w.blocks[0], HBlock::Heading { level: 1, .. }),
        "{d}"
    );
    assert_eq!(
        w.listed,
        vec![
            Listed::Frame {
                kind: "frame",
                target: Some("left.html".into()),
                title: Some("left".into()),
                width: None,
                height: None,
                srcdoc_bytes: None,
            },
            Listed::Frame {
                kind: "frame",
                target: Some("right.html".into()),
                title: Some("Right side".into()),
                width: None,
                height: None,
                srcdoc_bytes: None,
            },
            Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(14),
                cut_by: None,
            },
        ]
    );
}

#[test]
fn noframes_in_the_head_of_a_frameset_page_is_read_as_html() {
    let w = walked(
        "<html><head><title>T</title><noframes><p>First &lt;words&gt;</p></noframes></head>\
         <frameset><frame src=\"a.html\"></frameset></html>",
    );
    let d = dump_blocks(&w.blocks);
    assert!(d.contains("First <words>"), "{d}");
    assert!(!d.contains("<p>"), "{d}");
}

#[test]
fn noframes_outside_a_frameset_page_stays_hidden() {
    let w = walked("<p>A</p><noframes><p>NOFRAMESBODY</p></noframes>");
    // Hidden: left out and counted; its raw text never names the hidden part.
    assert!(!dump(&w).contains("NOFRAMESBODY"));
    assert_eq!(w.facts.hidden, 1);
    // Not read again as HTML: nothing in it is listed, and no script text is named.
    let w = walked(
        "<p>A</p><noframes><script>NFSCRIPT</script><base href=\"https://m.example/\">\
         </noframes><noembed><script>NESCRIPT</script></noembed>",
    );
    assert!(w.listed.is_empty(), "{:?}", w.listed);
    let d = dump(&w);
    assert!(!d.contains("NFSCRIPT"), "{d}");
    assert!(!d.contains("NESCRIPT"), "{d}");
    assert_eq!(w.facts.hidden, 2);
    assert_eq!(w.facts.noframes_raw, 0);
}

#[test]
fn xhtml_noframes_text_is_never_parsed_again() {
    // In XHTML `noframes` holds elements and text; escaped markup in its text is text.
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\">\
                <head><title>T</title></head><frameset><frame src=\"a.html\"/></frameset>\
                <noframes><p>Use &lt;b&gt;frames&lt;/b&gt;</p></noframes></html>";
    let (parsed, used) = parse_page(page, true, &Caps::default(), &mut || true);
    assert_eq!(used.name(), "xml");
    let w = walk_tree(&parsed.tree);
    let d = dump_blocks(&w.blocks);
    assert!(d.contains("Use <b>frames</b>"), "{d}");
}

#[test]
fn noframes_is_read_within_the_node_cap() {
    let html = "<html><frameset><frame src=\"a.html\"></frameset><noframes><p>One</p><p>Two</p>\
                <p>Three</p></noframes></html>";
    // With the noframes content read: 9 nodes more than the frame page (its `html`, `head`
    // and `body`, and three paragraphs with their text).
    let whole = tree(html).len();
    let caps = Caps {
        max_nodes: whole + 64,
        ..Caps::default()
    };
    let p = parse_html(html, &caps, &mut || true);
    let w = walk_tree(&p.tree);
    assert!(dump_blocks(&w.blocks).contains("Three"));
    assert!(!p.facts.cut.iter().any(|h| h.cap == "nodes"));
    // Room for the frame page and a few nodes only: the read stops at the cap, which is
    // reported, and no markup is shown as text.
    let caps = Caps {
        max_nodes: whole - 3,
        ..Caps::default()
    };
    let p = parse_html(html, &caps, &mut || true);
    assert!(p.tree.len() <= caps.max_nodes);
    let w = walk_tree(&p.tree);
    let d = dump_blocks(&w.blocks);
    assert!(d.contains("One"), "{d}");
    assert!(!d.contains("Three"), "{d}");
    assert!(!d.contains("<p>"), "{d}");
    assert!(p.facts.cut.iter().any(|h| h.cap == "nodes"));
}

#[test]
fn a_stop_before_noframes_shows_no_markup() {
    let html = "<html><frameset><frame src=\"a.html\"></frameset><noframes><p>One</p>\
                </noframes></html>";
    // The page fits one piece, so the main parse asks no tick; the noframes read asks first.
    let p = parse_html(html, &Caps::default(), &mut || false);
    assert!(p.stopped);
    let w = walk_tree(&p.tree);
    let d = dump_blocks(&w.blocks);
    assert!(!d.contains("<p>"), "{d}");
    assert!(!d.contains("One"), "{d}");
}

#[test]
fn template_is_counted_not_read() {
    let w = walked(
        "<p>Shown</p><template><p>TEMPLATETEXT</p><script>TPLSCRIPT</script></template>\
         <div><template id=\"row\"><tr><td>x</td></tr></template></div>\
         <section><template shadowrootmode=\"open\"><p>Shadow</p></template></section>\
         <section><template shadowrootmode=\"open\"></template><template shadowrootmode=\"open\">\
         <p>Second root</p></template></section>",
    );
    let d = dump(&w);
    assert!(!d.contains("TEMPLATETEXT"), "{d}");
    assert!(!d.contains("TPLSCRIPT"), "{d}");
    // Three inert templates: a declarative shadow root that attached is not a template, the
    // second one on a host does not attach and is an inert template (carry 5 of B8b).
    assert_eq!(w.facts.templates, 3);
    assert!(!d.contains("Second root"), "{d}");
    assert!(w.listed.is_empty(), "{:?}", w.listed);
}

#[test]
fn empty_custom_elements_are_counted_by_name_sorted() {
    let w = walked(
        "<zz-top></zz-top><app-root></app-root><app-root>\n </app-root>\
         <my-card>Has text</my-card><my-card><span></span></my-card>\
         <cookie-consent hidden></cookie-consent>\
         <font-face></font-face><x1-a></x1-a>",
    );
    assert_eq!(
        w.facts.custom_empty,
        vec![
            ("app-root".to_string(), 2),
            ("cookie-consent".to_string(), 1),
            ("x1-a".to_string(), 1),
            ("zz-top".to_string(), 1),
        ]
    );
    assert_eq!(w.facts.custom_names_over, 0);
    assert!(dump_blocks(&w.blocks).contains("Has text"));
}

#[test]
fn custom_element_names_are_kept_up_to_their_caps_both_ways() {
    let at = format!("a-{}", "b".repeat(MAX_CUSTOM_NAME_BYTES - 2));
    let over = format!("a-{}", "b".repeat(MAX_CUSTOM_NAME_BYTES - 1));
    let w = walked(&format!("<{at}></{at}><{over}></{over}>"));
    assert_eq!(w.facts.custom_empty, vec![(at.clone(), 1)]);
    assert_eq!(w.facts.custom_names_over, 1);

    let names: Vec<String> = (0..=MAX_CUSTOM_NAMES)
        .map(|i| format!("c-{i:04}"))
        .collect();
    let page: String = names.iter().map(|n| format!("<{n}></{n}>")).collect();
    // Again one that is kept: its count grows past the name cap.
    let page = format!("{page}<c-0000></c-0000>");
    let w = walked(&page);
    assert_eq!(w.facts.custom_empty.len(), MAX_CUSTOM_NAMES);
    assert_eq!(w.facts.custom_empty[0], ("c-0000".to_string(), 2));
    assert_eq!(w.facts.custom_names_over, 1);
    let page: String = names[..MAX_CUSTOM_NAMES]
        .iter()
        .map(|n| format!("<{n}></{n}>"))
        .collect();
    let w = walked(&page);
    assert_eq!(w.facts.custom_empty.len(), MAX_CUSTOM_NAMES);
    assert_eq!(w.facts.custom_names_over, 0);
}

#[test]
fn handlers_are_counted_on_every_element() {
    let w = walked(
        "<body onload=\"a()\"><p onclick=\"b()\" onmouseover=\"c()\">x</p>\
         <div hidden onfocus=\"d()\"></div><select onchange=\"e()\"><option onclick=\"f()\">o\
         </option></select><p on=\"no\">y</p></body>",
    );
    assert_eq!(w.facts.handlers, 6);
}

#[test]
fn listing_work_is_linear() {
    let page = |n: usize| {
        let mut s = String::from("<html><head>");
        for i in 0..n {
            s.push_str(&format!(
                "<script>var a{i} = 1;</script><p onclick=\"x()\" onblur=\"y()\">t</p>\
                 <iframe src=\"f{i}.html\" title=\"t\"></iframe><x-a></x-a><template>t</template>"
            ));
        }
        s.push_str("</head></html>");
        s
    };
    let steps = |n: usize| {
        let t = tree(&page(n));
        let h = hidden(&t, &[], &|_| false);
        let before = work_steps();
        let w = walk(
            &t,
            &h,
            &ControlMap::default(),
            &WalkOptions::default(),
            &Caps::default(),
            &mut || true,
        );
        assert_eq!(w.facts.handlers as usize, 2 * n);
        work_steps().zip(before).map(|(a, b)| a - b)
    };
    // Release builds count no steps.
    if let (Some(a), Some(b)) = (steps(500), steps(1000)) {
        assert!(b <= 2 * a + 2 * a / 10, "{a} {b}");
    }
}

fn walk_capped(html: &str, max_depth: u32) -> Walked {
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
}

#[test]
fn below_the_depth_cap_scripts_and_frames_keep_their_facts() {
    // `html` 1, `body` 2, the divs 3 to 5: the script and the iframe stand below the cap of
    // 4, so their text is lifted out of them and stands after them.
    let page = "<div><div><div><script>var below = 1;</script><iframe src=\"f.html\">RAWBELOW\
                </iframe><p>Shown</p><x-empty></x-empty></div></div></div>";
    let w = walk_capped(page, 4);
    let d = dump_blocks(&w.blocks);
    assert!(!d.contains("var below"), "{d}");
    assert!(!d.contains("RAWBELOW"), "{d}");
    assert!(d.contains("Shown"), "{d}");
    assert_eq!(
        w.listed,
        vec![
            Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(14),
                cut_by: None,
            },
            frame("iframe", Some("f.html")),
        ]
    );
    assert_eq!(w.facts.custom_empty, vec![("x-empty".to_string(), 1)]);
    // Above the cap the same facts.
    let w = walk_capped(page, 256);
    assert_eq!(
        w.listed[0],
        Listed::Script {
            media_type: None,
            src: None,
            inline_bytes: Some(14),
            cut_by: None,
        }
    );
}

#[test]
fn reading_noframes_is_linear() {
    let page = |n: usize| {
        let body = "<p>Some <b>words</b> &amp; more.</p>".repeat(n);
        format!(
            "<html><frameset><frame src=\"a.html\"></frameset><noframes>{body}</noframes></html>"
        )
    };
    let steps = |n: usize| {
        let before = work_steps();
        let p = parse_html(&page(n), &Caps::default(), &mut || true);
        let w = walk_tree(&p.tree);
        assert_eq!(
            w.blocks.len(),
            n,
            "every paragraph of the noframes content is read"
        );
        work_steps().zip(before).map(|(a, b)| a - b)
    };
    if let (Some(a), Some(b)) = (steps(500), steps(1000)) {
        assert!(b <= 2 * a + 2 * a / 10, "{a} {b}");
    }
}

#[test]
fn a_script_whose_text_a_cap_cut_has_no_size() {
    let page = "<p>a</p><script>var abcdef = 1;</script><p>z</p>";
    let listed = |caps: &Caps, tick: &mut dyn FnMut() -> bool| {
        let t = parse_html(page, caps, tick).tree;
        walk_tree(&t).listed
    };
    let script = |n: Option<u64>, cut: Option<&'static str>| Listed::Script {
        media_type: None,
        src: None,
        inline_bytes: n,
        cut_by: cut,
    };
    // The document, `html`, `head`, `body`, `p`, its text and the script: 7 nodes. With room
    // for 7 the script's text is cut: its size is not known, never 0.
    let caps = |max_nodes: usize| Caps {
        max_nodes,
        ..Caps::default()
    };
    assert_eq!(
        listed(&caps(7), &mut || true),
        vec![script(None, Some("nodes"))]
    );
    assert_eq!(listed(&caps(8), &mut || true), vec![script(Some(15), None)]);
    // A stop inside a long script: the text read so far is no size either.
    let long = format!("<script>{}</script><p>z</p>", "x".repeat(400));
    let caps = Caps {
        chunk_bytes: 64,
        ..Caps::default()
    };
    let p = parse_html(&long, &caps, &mut || false);
    assert!(p.stopped);
    assert_eq!(
        walk_tree(&p.tree).listed,
        vec![script(None, Some("stopped"))]
    );
    let p = parse_html(&long, &caps, &mut || true);
    assert_eq!(walk_tree(&p.tree).listed, vec![script(Some(400), None)]);
    // A data block the same way.
    let data = "<p>a</p><script type=\"application/json\">{\"k\":1}</script>";
    let t = parse_html(
        data,
        &Caps {
            max_nodes: 7,
            ..Caps::default()
        },
        &mut || true,
    )
    .tree;
    assert_eq!(
        walk_tree(&t).listed,
        vec![Listed::DataBlock {
            media_type: "application/json".into(),
            id: None,
            bytes: None,
            cut_by: Some("nodes"),
        }]
    );
}

#[test]
fn custom_element_names_follow_the_html_standard() {
    // PCENChar: no C0 controls, no direction overrides (U+202A to U+202E); letters beyond
    // ASCII and the zero width joiner are allowed.
    let w = walked(
        "<x-a\u{202E}b></x-a\u{202E}b><x-\u{1}q></x-\u{1}q><x-\u{e4}></x-\u{e4}>\
         <math-\u{3b1}></math-\u{3b1}><x-a\u{200D}b></x-a\u{200D}b><x-a\u{2028}></x-a\u{2028}>",
    );
    assert_eq!(
        w.facts.custom_empty,
        vec![
            ("math-\u{3b1}".to_string(), 1),
            ("x-a\u{200d}b".to_string(), 1),
            ("x-\u{e4}".to_string(), 1),
        ]
    );
    assert_eq!(w.facts.custom_names_invalid, 3);
    let d = dump(&w);
    for c in ['\u{202E}', '\u{1}', '\u{2028}'] {
        assert!(!d.contains(c), "{c:?} in {d}");
    }
}

#[test]
fn noframes_cap_hits_say_where_and_share_the_page_allowance() {
    // One allowance for the whole page (no per-byte part), so the parse of the frameset page
    // and the read of its `noframes` content share it.
    let caps = Caps {
        max_work_per_byte: 0,
        ..Caps::default()
    };
    let content = |k: usize| "<p>a <b>b</b></p>".repeat(k);
    let page = |k: usize| {
        format!(
            "<html><frameset><frame src=\"a.html\"></frameset><noframes>{}</noframes></html>",
            content(k)
        )
    };
    let work = |html: &str| {
        parse_html(html, &caps, &mut || true)
            .facts
            .cut
            .into_iter()
            .find(|h| h.cap == "work")
    };
    let mut k = 64;
    let (html, hit) = loop {
        assert!(k < 1 << 14, "no work cap reached");
        let html = page(k);
        if let Some(hit) = work(&html) {
            break (html, hit);
        }
        k += 64;
    };
    // The content alone, read as a page of its own, stays within one allowance: the cap was
    // reached because both reads spent the page's one allowance.
    assert!(work(&content(k)).is_none(), "k {k}");
    // The hit says where: inside the `noframes` text. The page itself was read to its end.
    let start = (html.find("<noframes>").unwrap() + "<noframes>".len()) as u64;
    let end = html.rfind("</noframes>").unwrap() as u64;
    let at = hit.at.expect("a place");
    assert!(at >= start && at < end, "{at} not in {start}..{end}");
    assert_eq!(hit.unread, 0, "{hit:?}");
    assert!(hit.value > hit.max, "{hit:?}");
}

#[test]
fn a_script_in_a_formula_is_listed_never_read() {
    for depth in [3, 4, 5, 6, 8, 256] {
        let w = walk_capped(
            "<p>A <math><mtext><script>TOKS</script><style>p{}STYLETOK</style>\
             <textarea>AREATOK</textarea><template>TPLTOK</template>x</mtext></math></p>",
            depth,
        );
        let d = dump(&w);
        for token in ["TOKS", "STYLETOK", "AREATOK", "TPLTOK"] {
            assert!(!d.contains(token), "{token} at depth {depth} in {d}");
        }
        assert_eq!(
            w.listed,
            vec![Listed::Script {
                media_type: None,
                src: None,
                inline_bytes: Some(4),
                cut_by: None,
            }],
            "depth {depth}"
        );
        assert_eq!(w.facts.templates, 1, "depth {depth}");
    }
}

#[test]
fn title_outside_the_head_is_not_shown() {
    let w = walked("<p>A</p><title>BODYTITLE</title><p>B</p>");
    assert!(!dump_blocks(&w.blocks).contains("BODYTITLE"));
    let w = walked(
        "<html><frameset><frame src=\"a.html\"></frameset><noframes><html><head>\
         <title>NFT</title></head><body><p>Body text</p></body></html></noframes></html>",
    );
    let d = dump_blocks(&w.blocks);
    assert!(!d.contains("NFT"), "{d}");
    assert!(d.contains("Body text"), "{d}");
}

#[test]
fn textarea_text_below_the_depth_cap_is_not_shown() {
    let page = format!(
        "{}<textarea>AREATEXT</textarea>{}",
        "<div>".repeat(6),
        "</div>".repeat(6)
    );
    for depth in [1, 2, 3, 4, 5, 6, 7, 8, 9, 256] {
        let w = walk_capped(&page, depth);
        assert!(
            !dump_blocks(&w.blocks).contains("AREATEXT"),
            "depth {depth}: {:?}",
            w.blocks
        );
    }
}
