// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `read_body`: run order, mapping, losses and the final pass.

use std::time::Duration;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{
    Anchor, Block, CalloutKind, Cell, Inline, Loss, LossReason, Severity, plain_text,
};

fn input<'a>(bytes: &'a [u8], caps: &'a Caps) -> BodyInput<'a> {
    BodyInput {
        bytes,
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
    }
}

fn run(i: &BodyInput<'_>) -> Body {
    read_body(
        i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    let caps = Caps::default();
    run(&input(html.as_bytes(), &caps))
}

/// The text of a paragraph or heading, else "".
fn text(b: &Block) -> String {
    match b {
        Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => plain_text(inlines),
        _ => String::new(),
    }
}

fn texts(blocks: &[Block]) -> Vec<String> {
    blocks.iter().map(text).collect()
}

fn find<'a>(body: &'a Body, why: LossReason, needle: &str) -> Option<&'a Loss> {
    body.losses
        .iter()
        .find(|l| l.why == why && l.what.contains(needle))
}

fn para(t: &str) -> Block {
    Block::paragraph(vec![Inline::plain(t)])
}

/// A page that gives many kinds of loss at once.
const LOSSY: &str = "<!DOCTYPE html [<!ENTITY a \"b\">]><html><head>\
     <meta charset=\"x-no-such-label\">\
     <style>.pos{position:absolute} div > .later{display:none}</style></head><body>\
     <p hidden>Secret passage</p>\
     <table><tr><td><h2>Head</h2><p>left</p></td><td><p>right</p></td></tr>\
     <tr><td><p>a</p></td><td><p>b</p></td></tr></table>\
     <table><tr><th>A</th><th>B</th></tr><tr><td><table><tr><th>x</th></tr><tr><td>1</td></tr></table></td><td>2</td></tr></table>\
     <svg><text>pic</text></svg>\
     <p>Shown</p></body></html>";

#[test]
fn losses_carry_the_location_prefix() {
    let caps = Caps::default();
    let mut i = input(LOSSY.as_bytes(), &caps);
    i.loss_prefix = "body/html";
    let body = run(&i);
    assert!(body.losses.len() >= 6, "{:#?}", body.losses);
    for l in &body.losses {
        assert!(l.location.starts_with("body/html: "), "{l:?}");
    }
    let body = run(&input(LOSSY.as_bytes(), &caps));
    assert!(body.losses.len() >= 6, "{:#?}", body.losses);
    for l in &body.losses {
        assert!(!l.location.starts_with(": "), "{l:?}");
        assert!(!l.location.starts_with("body/html"), "{l:?}");
        assert!(!l.location.is_empty(), "{l:?}");
    }
}

#[test]
fn markup_over_the_limit_is_not_parsed() {
    let caps = Caps::default();
    let limits = Limits {
        max_markup_bytes: 100,
        ..Limits::default()
    };
    let mut page = String::from("<p>Hello</p>");
    while page.len() < 100 {
        page.push(' ');
    }
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &Budget::new(limits.clone()),
    );
    assert_eq!(texts(&body.blocks), ["Hello"]);
    assert!(!body.cut);
    assert!(
        find(&body, LossReason::Limit, "").is_none(),
        "{:?}",
        body.losses
    );

    page.push(' ');
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &Budget::new(limits),
    );
    assert!(body.blocks.is_empty());
    assert!(body.cut);
    let l = find(&body, LossReason::Limit, "101").expect("a limit loss");
    assert_eq!(l.severity, Severity::Warning);
    assert!(l.what.contains("100"), "{l:?}");
}

#[test]
fn legacy_label_on_utf8_gives_an_uncertain_loss() {
    let body = read("<meta charset=\"iso-8859-1\"><p>Caf\u{e9} cr\u{e8}me</p>");
    assert_eq!(texts(&body.blocks), ["Caf\u{e9} cr\u{e8}me"]);
    assert_eq!(body.encoding, "UTF-8");
    assert_eq!(body.page.encoding_from, "utf-8");
    assert_eq!(body.page.declared_encoding.as_deref(), Some("iso-8859-1"));
    let l = find(&body, LossReason::Uncertain, "iso-8859-1").expect("an uncertain loss");
    assert_eq!(l.severity, Severity::Info);
    assert!(!body.cut);

    // The same from the transport label (a MIME charset).
    let caps = Caps::default();
    let html = "<p>Caf\u{e9}</p>";
    let mut i = input(html.as_bytes(), &caps);
    i.transport_charset = Some("windows-1252");
    let body = run(&i);
    assert_eq!(texts(&body.blocks), ["Caf\u{e9}"]);
    let l = find(&body, LossReason::Uncertain, "windows-1252").expect("an uncertain loss");
    assert_eq!(l.severity, Severity::Info);
}

/// `<p>` + one byte that is no UTF-8 + `n` letters + `</p>`: `n + 8` characters.
fn one_bad_byte(n: usize) -> Vec<u8> {
    let mut b = b"<p>\xFF".to_vec();
    b.extend(std::iter::repeat_n(b'a', n));
    b.extend_from_slice(b"</p>");
    b
}

#[test]
fn encoding_and_parser_losses() {
    let caps = Caps::default();

    // An unknown label.
    let body = read("<meta charset=\"x-no-such-label\"><p>a</p>");
    let l = find(&body, LossReason::Damaged, "x-no-such-label").expect("a damaged loss");
    assert_eq!(l.severity, Severity::Info);

    // Undecodable bytes: one in 100 characters is Info, one in 99 a Warning and a cut.
    let bytes = one_bad_byte(92);
    let mut i = input(&bytes, &caps);
    i.transport_charset = Some("utf-8");
    let body = run(&i);
    let l = find(&body, LossReason::Damaged, "could not be decoded").expect("a damaged loss");
    assert_eq!(l.severity, Severity::Info);
    assert!(!body.cut);
    let bytes = one_bad_byte(91);
    let mut i = input(&bytes, &caps);
    i.transport_charset = Some("utf-8");
    let body = run(&i);
    let l = find(&body, LossReason::Damaged, "could not be decoded").expect("a damaged loss");
    assert_eq!(l.severity, Severity::Warning);
    assert!(body.cut);

    // The internal subset is dropped.
    let body = read("<!DOCTYPE html [<!ENTITY a \"b\">]><p>x</p>");
    let l = find(&body, LossReason::Damaged, "internal subset").expect("a damaged loss");
    assert_eq!(l.severity, Severity::Info);
    assert_eq!(texts(&body.blocks), ["x"]);

    // XHTML that is not well-formed is read as HTML.
    let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>x</p><br></body></html>";
    let mut i = input(page.as_bytes(), &caps);
    i.declared_mime = Some("application/xhtml+xml");
    let body = run(&i);
    assert_eq!(body.page.parser, "xml-then-html");
    let l = find(&body, LossReason::Uncertain, "read as HTML").expect("an uncertain loss");
    assert_eq!(l.severity, Severity::Info);
    assert!(!body.cut);

    // Well-formed XHTML: no such loss.
    let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>x</p><br/></body></html>";
    let mut i = input(page.as_bytes(), &caps);
    i.declared_mime = Some("application/xhtml+xml");
    let body = run(&i);
    assert_eq!(body.page.parser, "xml");
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn xml_in_utf16_without_a_mark_is_found_by_its_pattern() {
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Hi</p></body></html>";
    let bytes: Vec<u8> = page.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let caps = Caps::default();
    let body = run(&input(&bytes, &caps));
    assert_eq!(body.page.encoding_from, "xml-utf-16");
    assert_eq!(body.page.parser, "xml");
    assert_eq!(body.encoding, "UTF-16LE");
    assert_eq!(texts(&body.blocks), ["Hi"]);
    // With a mark the page is XHTML too.
    let mut marked = vec![0xFF, 0xFE];
    marked.extend_from_slice(&bytes);
    let body = run(&input(&marked, &caps));
    assert_eq!(body.page.encoding_from, "bom");
    assert_eq!(body.page.parser, "xml");
    assert_eq!(texts(&body.blocks), ["Hi"]);
}

#[test]
fn skip_link_target_is_kept() {
    let page = "<style>.sr{display:none}</style><a href=\"#main\">Skip</a>\
                <div id=\"main\" class=\"sr\"><p>Main text</p></div>";
    let body = read(page);
    assert!(
        texts(&body.blocks).contains(&"Main text".to_string()),
        "{:?}",
        body.blocks
    );
    // Without the link the target stays hidden, with a loss naming it.
    let body = read(
        "<style>.sr{display:none}</style><div id=\"main\" class=\"sr\"><p>Main text</p></div><p>x</p>",
    );
    assert_eq!(texts(&body.blocks), ["x"]);
    let l = find(&body, LossReason::Unsupported, "Main text").expect("a hidden loss");
    assert_eq!(l.severity, Severity::Info);
    // A link to another page keeps nothing.
    let body = read(
        "<style>.sr{display:none}</style><a href=\"https://other.example/#main\">x</a>\
                     <div id=\"main\" class=\"sr\"><p>Main text</p></div>",
    );
    assert!(!texts(&body.blocks).contains(&"Main text".to_string()));
}

#[test]
fn base_href_resolves_against_the_input_base() {
    let caps = Caps::default();
    let page = "<head><base href=\"../docs/\"><base href=\"/other/\"></head><p>x</p>";
    let mut i = input(page.as_bytes(), &caps);
    i.base = Some("https://example.org/a/b.html");
    assert_eq!(
        run(&i).page.base.as_deref(),
        Some("https://example.org/docs/")
    );
    // No base element: the input's address.
    let mut i = input(b"<p>x</p>", &caps);
    i.base = Some("https://u:pw@example.org/a/b.html");
    assert_eq!(
        run(&i).page.base.as_deref(),
        Some("https://example.org/a/b.html")
    );
    // A `javascript:` or `data:` base is ignored, as browsers do.
    let page = "<base href=\"javascript:alert(1)\"><p>x</p>";
    let mut i = input(page.as_bytes(), &caps);
    i.base = Some("https://example.org/");
    assert_eq!(run(&i).page.base.as_deref(), Some("https://example.org/"));
    // No base at all.
    assert_eq!(read("<p>x</p>").page.base, None);
}

#[test]
fn outlook_reply_header_stays_a_paragraph_before_the_quote() {
    let page = "<table><tr><td><p>Thanks, see below.</p>\
                <div>On Mon, 3 Nov 2026 at 10:00, Anna &lt;anna@example.org&gt; wrote:</div>\
                <blockquote type=\"cite\"><p>Original text</p></blockquote></td></tr></table>";
    let body = read(page);
    assert_eq!(
        body.blocks,
        vec![
            para("Thanks, see below."),
            para("On Mon, 3 Nov 2026 at 10:00, Anna <anna@example.org> wrote:"),
            Block::Quote {
                blocks: vec![para("Original text")],
                cite: None,
                kind: Some(rezzer_model::QuoteKind::Cite),
                anchor: None,
            },
        ]
    );
}

#[test]
fn blockquote_cite_reaches_the_model() {
    let caps = Caps::default();
    let page = "<blockquote cite=\"https://user:pw@example.org/src\"><p>A</p></blockquote>\
                <blockquote cite=\"notes.html\"><p>B</p></blockquote>\
                <blockquote cite=\"javascript:steal(document.cookie)\"><p>C</p></blockquote>";
    let mut i = input(page.as_bytes(), &caps);
    i.base = Some("https://example.org/a/");
    let cites: Vec<Option<String>> = run(&i)
        .blocks
        .iter()
        .map(|b| match b {
            Block::Quote { cite, .. } => cite.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        cites,
        [
            Some("https://example.org/src".to_string()),
            Some("https://example.org/a/notes.html".to_string()),
            Some("javascript:".to_string()),
        ]
    );
}

#[test]
fn details_maps_to_a_folded_callout() {
    let body = read(
        "<details><summary>More <b>info</b></summary><p>Body</p></details>\
         <details open><summary>Open</summary><p>Shown</p></details>",
    );
    assert_eq!(
        body.blocks,
        vec![
            Block::Callout {
                kind: CalloutKind::Details,
                title: Some("More info".into()),
                folded: Some(true),
                blocks: vec![para("Body")],
                anchor: None,
            },
            Block::Callout {
                kind: CalloutKind::Details,
                title: Some("Open".into()),
                folded: Some(false),
                blocks: vec![para("Shown")],
                anchor: None,
            },
        ]
    );
}

fn heading_anchors(blocks: &[Block]) -> Vec<Option<Anchor>> {
    blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading { anchor, .. } => Some(anchor.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn two_bodies_share_one_body_state() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let page = b"<h2>Summary</h2><p>x</p>";
    let first = read_body(&input(page, &caps), &mut state, &budget);
    let second = read_body(&input(page, &caps), &mut state, &budget);
    assert_eq!(
        heading_anchors(&first.blocks),
        [Some(Anchor("h:summary".into()))]
    );
    assert_eq!(
        heading_anchors(&second.blocks),
        [Some(Anchor("h:summary-1".into()))]
    );
}

#[test]
fn headings_inside_containers_get_slugs_in_output_order() {
    let body =
        read("<h1>A</h1><blockquote><h2>A</h2></blockquote><ul><li><h3>B</h3></li></ul><h2>A</h2>");
    let mut anchors = Vec::new();
    fn collect(blocks: &[Block], out: &mut Vec<String>) {
        for b in blocks {
            match b {
                Block::Heading { anchor, .. } => out.push(anchor.clone().unwrap().0),
                Block::Quote { blocks, .. } | Block::Callout { blocks, .. } => collect(blocks, out),
                Block::List { items, .. } => items.iter().for_each(|i| collect(i, out)),
                _ => {}
            }
        }
    }
    collect(&body.blocks, &mut anchors);
    assert_eq!(anchors, ["h:a", "h:a-1", "h:b", "h:a-2"]);
}

/// Pages with 2,000 paragraphs, read with a counted clock.
fn timed(max_steps: u32) -> (Body, u64) {
    let mut page = String::new();
    for n in 0..2000 {
        page.push_str(&format!("<p>Paragraph {n}</p>"));
    }
    let caps = Caps::default();
    let clock = Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::from_millis(u64::from(max_steps)),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, CancelToken::default(), clock.clone());
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, clock.reads())
}

#[test]
fn time_stop_returns_what_was_built() {
    let (whole, reads) = timed(u32::MAX);
    assert_eq!(whole.blocks.len(), 2000);
    assert!(!whole.cut);
    // Half the readings stop inside the walk.
    let (body, _) = timed(u32::try_from(reads / 2).unwrap());
    assert!(body.cut);
    assert!(!body.blocks.is_empty());
    assert!(body.blocks.len() < 2000, "{}", body.blocks.len());
    assert_eq!(texts(&body.blocks[..2]), ["Paragraph 0", "Paragraph 1"]);
    let l = find(&body, LossReason::Limit, "time").expect("a limit loss");
    assert_eq!(l.severity, Severity::Warning);
}

#[test]
fn mapping_table_covers_each_block_kind() {
    let body = read(
        "<h3>Title</h3>\
         <address><p>1 Main St</p></address>\
         <ul><li>one</li><li>two</li></ul>\
         <ol start=\"3\"><li>three</li><li>four</li></ol>\
         <pre><code class=\"language-rust\">fn main() {}</code></pre>\
         <hr>\
         <figure><p>Inside</p><figcaption>The caption</figcaption></figure>\
         <main><aside><p>Aside text</p></aside></main>\
         <table><caption>Cap <i>x</i></caption><tr><th>H</th><th>I</th></tr>\
         <tr><td rowspan=\"2\">a</td><td>b</td></tr><tr><td colspan=\"1\">c</td></tr></table>\
         <p>A <em>b</em> <strong>c</strong> <s>d</s> <code>e</code><br>f <a href=\"https://x.example/p\" title=\"T\">link</a></p>",
    );
    let b = &body.blocks;
    assert!(
        matches!(&b[0], Block::Heading { level: 3, .. }),
        "{:?}",
        b[0]
    );
    assert_eq!(
        b[1],
        Block::Paragraph {
            inlines: vec![Inline::plain("1 Main St")],
            role: Some("address".into()),
            anchor: None
        }
    );
    assert_eq!(
        b[2],
        Block::List {
            ordered: false,
            start: None,
            items: vec![vec![para("one")], vec![para("two")]],
            anchor: None
        }
    );
    assert_eq!(
        b[3],
        Block::List {
            ordered: true,
            start: Some(3),
            items: vec![vec![para("three")], vec![para("four")]],
            anchor: None
        }
    );
    assert_eq!(
        b[4],
        Block::Code {
            lang: Some("rust".into()),
            text: "fn main() {}".into(),
            anchor: None
        }
    );
    assert_eq!(b[5], Block::Rule { anchor: None });
    assert_eq!(b[6], para("Inside"));
    assert_eq!(
        b[7],
        Block::Paragraph {
            inlines: vec![Inline::plain("The caption")],
            role: Some("caption".into()),
            anchor: None
        }
    );
    assert_eq!(
        b[8],
        Block::Callout {
            kind: CalloutKind::Note,
            title: Some("Sidebar".into()),
            folded: None,
            blocks: vec![para("Aside text")],
            anchor: None
        }
    );
    let cell = |t: &str| Cell::new(vec![Inline::plain(t)]);
    let mut a = cell("a");
    a.row_span = 2;
    assert_eq!(
        b[9],
        Block::Table {
            caption: Some("Cap x".into()),
            header_rows: 1,
            role: None,
            rows: vec![
                vec![cell("H"), cell("I")],
                vec![a, cell("b")],
                vec![cell("c")],
            ],
            alignments: vec![],
            anchor: None,
            layout: None,
        }
    );
    let Block::Paragraph { inlines, .. } = &b[10] else {
        panic!("{:?}", b[10]);
    };
    let em = Inline::Text {
        text: "b".into(),
        emphasis: true,
        strong: false,
        strike: false,
        mark: None,
        no_label: false,
    };
    let strong = Inline::Text {
        text: "c".into(),
        emphasis: false,
        strong: true,
        strike: false,
        mark: None,
        no_label: false,
    };
    let strike = Inline::Text {
        text: "d".into(),
        emphasis: false,
        strong: false,
        strike: true,
        mark: None,
        no_label: false,
    };
    assert_eq!(
        inlines,
        &vec![
            Inline::plain("A "),
            em,
            Inline::plain(" "),
            strong,
            Inline::plain(" "),
            strike,
            Inline::plain(" "),
            Inline::Code { text: "e".into() },
            Inline::LineBreak,
            Inline::plain("f "),
            Inline::Link {
                target: "https://x.example/p".into(),
                title: Some("T".into()),
                internal: false,
                wiki: false,
                inlines: vec![Inline::plain("link")],
            },
        ]
    );
    assert_eq!(b.len(), 11, "{b:#?}");
}

#[test]
fn list_numbers_that_do_not_count_up_stay_as_text() {
    let body = read(
        "<ol reversed><li>c</li><li>b</li><li>a</li></ol>\
         <ol><li value=\"10\">ten</li><li>eleven</li></ol>\
         <ol><li>x</li><li value=\"7\"><ul><li>in</li></ul></li><li></li></ol>",
    );
    let item = |n: &str, t: &str| vec![para(&format!("{n}. {t}"))];
    assert_eq!(
        body.blocks[0],
        Block::List {
            ordered: false,
            start: None,
            items: vec![item("3", "c"), item("2", "b"), item("1", "a")],
            anchor: None
        }
    );
    // Numbers that count up are a start.
    assert_eq!(
        body.blocks[1],
        Block::List {
            ordered: true,
            start: Some(10),
            items: vec![vec![para("ten")], vec![para("eleven")]],
            anchor: None
        }
    );
    let Block::List {
        ordered: false,
        items,
        ..
    } = &body.blocks[2]
    else {
        panic!("{:?}", body.blocks[2]);
    };
    assert_eq!(items[0], item("1", "x"));
    assert_eq!(items[1][0], para("7."));
    assert!(matches!(items[1][1], Block::List { .. }), "{:?}", items[1]);
    assert_eq!(items[2], vec![para("8.")]);
}

#[test]
fn invisible_characters_that_split_words_are_dropped() {
    let body = read("<p>co&shy;op&#x200b;x</p><pre>a&shy;b&#x200b;c</pre>");
    assert_eq!(texts(&body.blocks[..1]), ["coopx"]);
    assert_eq!(
        body.blocks[1],
        Block::Code {
            lang: None,
            text: "abc".into(),
            anchor: None
        }
    );
}

#[test]
fn a_value_split_by_a_list_has_no_leading_space() {
    let body = read("<div><time datetime=\"2026-10-20\">a<ul><li>b</li></ul></time></div>");
    let all: Vec<String> = body
        .blocks
        .iter()
        .filter(|b| matches!(b, Block::Paragraph { .. }))
        .map(text)
        .collect();
    assert_eq!(
        all.last().map(String::as_str),
        Some("(2026-10-20)"),
        "{:?}",
        body.blocks
    );
}

#[test]
fn walk_counts_become_named_losses() {
    let body = read(LOSSY);
    for (why, needle) in [
        (LossReason::Unsupported, "Secret passage"),
        (LossReason::Uncertain, "page layout"),
        (LossReason::NotImplemented, "inside table cells"),
        (LossReason::Uncertain, "elements (absolute or fixed)"),
        (LossReason::Uncertain, "hiding rule"),
        (LossReason::Damaged, "internal subset"),
        (LossReason::Damaged, "x-no-such-label"),
    ] {
        let l = find(&body, why, needle).unwrap_or_else(|| panic!("{needle}: {:#?}", body.losses));
        assert_eq!(l.severity, Severity::Info, "{l:?}");
    }
    assert!(!body.cut, "{:#?}", body.losses);
    assert!(texts(&body.blocks).contains(&"Shown".to_string()));
    // The svg is read as a picture (B7c), no longer counted as not read.
    assert!(body.assets.iter().any(|a| a.mime == "image/svg+xml"));
}

#[test]
fn parse_caps_cut_shown_content_and_attribute_caps_do_not() {
    // A node cap cuts what the page shows.
    let caps = Caps {
        max_nodes: 20,
        ..Caps::default()
    };
    let page = "<p>a</p>".repeat(40);
    let body = run(&input(page.as_bytes(), &caps));
    assert!(body.cut);
    let l = find(&body, LossReason::Limit, "nodes").expect("a node loss");
    assert_eq!(l.severity, Severity::Warning);
    // An attribute cap drops attributes, not text.
    let caps = Caps {
        max_attrs: 1,
        ..Caps::default()
    };
    let body = run(&input(b"<p class=a id=b title=c>text</p>", &caps));
    assert!(!body.cut, "{:?}", body.losses);
    assert_eq!(texts(&body.blocks), ["text"]);
    let l = find(&body, LossReason::Limit, "attributes").expect("an attribute loss");
    assert_eq!(l.severity, Severity::Info);
}

#[test]
fn element_limit_cuts_with_a_loss() {
    let caps = Caps::default();
    let page = "<p>a</p>".repeat(50);
    let limits = Limits {
        max_elements: 20,
        ..Limits::default()
    };
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &Budget::new(limits),
    );
    assert!(body.cut);
    assert!(!body.blocks.is_empty());
    assert!(body.blocks.len() <= 20);
    let l = find(&body, LossReason::Limit, "element").expect("a limit loss");
    assert_eq!(l.severity, Severity::Warning);
}

#[test]
fn a_style_element_for_print_hides_nothing_on_screen() {
    let body = read(
        "<style media=\"print\">.screen{display:none}</style>\
         <style media=\"screen\">.print{display:none}</style>\
         <p class=\"screen\">On screen</p><p class=\"print\">On paper</p>",
    );
    assert_eq!(texts(&body.blocks), ["On screen"]);
}

#[test]
fn page_facts_are_filled() {
    let body = read("<!DOCTYPE html><!-- c --><meta charset=\"utf-8\"><p>x</p>");
    assert_eq!(body.page.parser, "html");
    assert_eq!(body.page.doctype.as_deref(), Some("html"));
    assert_eq!(body.page.encoding_from, "meta");
    assert_eq!(body.page.declared_encoding.as_deref(), Some("utf-8"));
    assert_eq!(body.page.counts.comments, 1);
    assert_eq!(body.encoding, "UTF-8");
    let body = read("<p>x</p>");
    assert_eq!(body.page.doctype, None);
    let body = read("<!-- saved from url=(0024)https://u:p@example.org/ --><p>x</p>");
    let src = body.page.source_url.expect("a source address");
    assert_eq!(src.url, "https://example.org/");
    assert_eq!(src.from, "saved-from comment");
}

#[test]
fn deep_nesting_maps_without_overflow() {
    // Deep enough for the tree's depth cap and the model's nesting cap, within the parser's
    // work cap (deeper lists cost the parser more than it allows per byte, which stops it
    // with its own loss).
    let n = 80;
    let page = format!(
        "{}{}<p>deep</p>{}",
        "<div>".repeat(100),
        "<blockquote><ul><li>".repeat(n),
        "</li></ul></blockquote>".repeat(n)
    );
    let body = read(&page);
    // The text is there, however deep.
    let json = format!("{:?}", body.blocks);
    assert!(json.contains("deep"));
    assert!(
        find(&body, LossReason::Limit, "deeper than the cap of 256").is_some(),
        "{:?}",
        body.losses
    );
    assert!(
        find(&body, LossReason::Limit, "written in place").is_some(),
        "{:?}",
        body.losses
    );
}

/// 20,000 paragraphs read with a counted clock that stops after `max_steps` readings, with
/// pieces of 1 KiB for the parser, and a style sheet so the hidden check probes each `p`.
fn timed_long(max_steps: u64) -> Body {
    let mut page = String::from("<style>.x{display:none}</style>");
    for n in 0..20_000 {
        page.push_str(&format!("<p>Paragraph {n}</p>"));
    }
    let caps = Caps {
        chunk_bytes: 1024,
        ..Caps::default()
    };
    let limits = Limits {
        max_time: Duration::from_millis(max_steps),
        ..Limits::default()
    };
    let clock = Clock::steps(Duration::from_millis(1));
    let budget = Budget::with_clock(limits, CancelToken::default(), clock);
    read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    )
}

#[test]
fn a_stop_while_parsing_maps_what_was_parsed() {
    let body = timed_long(10);
    assert!(body.cut);
    assert!(!body.blocks.is_empty());
    assert!(body.blocks.len() < 20_000, "{}", body.blocks.len());
    let t = texts(&body.blocks);
    for (k, s) in t.iter().enumerate() {
        assert_eq!(s, &format!("Paragraph {k}"), "an in-order prefix");
    }
    let l = find(&body, LossReason::Limit, "parsing").expect("a limit loss");
    assert_eq!(l.severity, Severity::Warning);
}

#[test]
fn a_stop_in_the_hidden_check_keeps_the_rest_unchecked() {
    // 1 KiB pieces: the 400 KiB page takes about 400 readings to parse; the stop comes in the
    // hidden check, which keeps what it did not check, and the walk reads the whole tree.
    let body = timed_long(1000);
    assert_eq!(body.blocks.len(), 20_000);
    assert!(!body.cut, "{:#?}", body.losses);
    let l = find(&body, LossReason::Limit, "hiding check").expect("a stop loss");
    assert_eq!(l.severity, Severity::Info);
}

#[test]
fn one_style_element_does_not_change_another() {
    // An open block ends with its element, as in a browser.
    let body = read(
        "<style>.a{color:red</style><style>.b{display:none}</style><p class=b>B text</p><p>x</p>",
    );
    assert_eq!(texts(&body.blocks), ["x"]);
    let body = read(
        "<style>@media print { .z{color:red}</style><style>.c{display:none}</style>\
         <p class=c>C text</p><p>x</p>",
    );
    assert_eq!(texts(&body.blocks), ["x"]);
    // A stray `}` in a print sheet does not let its rules hide on screen; the element is not
    // applied and said so.
    let body = read("<style media=print>} .s{display:none}</style><p class=s>S text</p>");
    assert_eq!(texts(&body.blocks), ["S text"]);
    assert!(
        find(&body, LossReason::Uncertain, "not applied").is_some(),
        "{:?}",
        body.losses
    );
    assert!(
        find(&body, LossReason::Unsupported, "hidden").is_none(),
        "{:?}",
        body.losses
    );
    // An open comment or string ends with its element too.
    let body =
        read("<style>/* note</style><style>.d{display:none}</style><p class=d>D</p><p>x</p>");
    assert_eq!(texts(&body.blocks), ["x"]);
    let body = read(
        "<style>.e{content:\"open</style><style>.f{display:none}</style><p class=f>F</p><p>x</p>",
    );
    assert_eq!(texts(&body.blocks), ["x"]);
}

/// Carry 2: a shadow tree flattened by the depth cap must not lend its `style` to the
/// document: the lifted `style` keeps its shadow root as its scope (B8b).
#[test]
fn a_style_lifted_out_of_a_shadow_tree_is_not_applied() {
    let page = format!(
        "<body>{}<my-el><template shadowrootmode=open>\
         <style>.x{{display:none}}</style><p>SHADOW</p></template></my-el>\
         <p class=x>LIGHTX</p>",
        "<div>".repeat(300)
    );
    let body = read(&page);
    assert!(
        format!("{:?}", body.blocks).contains("LIGHTX"),
        "{:?}",
        body.losses
    );
}

#[test]
fn hostile_attribute_tests_cost_their_bytes() {
    let css: String = (0..256)
        .map(|k| format!("[align*=\"q{k}\"]{{display:none}}"))
        .collect();
    let value = "a".repeat(256 << 10);
    let page = format!("<style>{css}</style><p align=\"{value}\">kept</p>");
    let before = htmlparts::work_steps().unwrap_or(0);
    let body = read(&page);
    let steps = htmlparts::work_steps().unwrap_or(0) - before;
    assert_eq!(texts(&body.blocks), ["kept"]);
    assert!(steps < 40 * page.len() as u64, "{steps}");
}

#[test]
fn a_singlefile_save_date_is_read_as_rfc3339() {
    let body = read(
        "<!DOCTYPE html><html><!--\n Page saved with SingleFile \n url: https://example.org/a \n \
         saved date: Mon Nov 03 2026 10:00:00 GMT+0100 (Central European Standard Time)\n-->\
         <p>x</p></html>",
    );
    let saved = body.page.saved.expect("a save record");
    assert_eq!(saved.tool.as_deref(), Some("SingleFile"));
    assert_eq!(saved.date.as_deref(), Some("2026-11-03T10:00:00+01:00"));
    assert!(
        saved
            .date_written
            .as_deref()
            .unwrap()
            .starts_with("Mon Nov 03 2026")
    );
}

#[test]
fn items_flattened_past_the_nesting_cap_keep_their_numbers() {
    let page = format!(
        "{}<ol reversed><li>two</li><li>one</li></ol><details><summary>Sum</summary><p>in</p></details>{}",
        "<blockquote>".repeat(70),
        "</blockquote>".repeat(70)
    );
    let json = format!("{:?}", read(&page).blocks);
    assert!(json.contains("2. two") && json.contains("1. one"), "{json}");
    assert!(json.contains("Sum"), "{json}");
}

#[test]
fn a_print_sheet_never_hides_on_screen() {
    // Each shape has a `}` that the sheet scanner reads at the top, after a bare `url(` with a
    // quote or `/*` in it, or after a string a form feed ended: it would close the `@media`
    // wrapper and put `.s` on screen. Such a sheet is left out and named.
    for css in [
        ".q{x:url(a\")}} .s{display:none}",
        ".q{x:url(a/*)}} .s{display:none}",
        ".q{x:\"a\u{c}}} .s{display:none}\"}",
    ] {
        let body = read(&format!("<style media=print>{css}</style><p class=s>S</p>"));
        assert_eq!(texts(&body.blocks), ["S"], "{css}");
        assert!(
            find(&body, LossReason::Uncertain, "not applied").is_some(),
            "{css}: {:?}",
            body.losses
        );
    }
}

/// A read of 20,000 paragraphs, each with an attribute that every rule of `css` tests,
/// stopped by the time limit while parsing. Gives the body and the work it took.
fn parse_stopped(css: &str) -> (Body, u64) {
    let mut page = format!("<style>{css}</style>");
    for n in 0..20_000 {
        page.push_str(&format!("<p data-a=\"abcdefgh\">Paragraph {n}</p>"));
    }
    let caps = Caps {
        chunk_bytes: 1024,
        ..Caps::default()
    };
    let limits = Limits {
        max_time: Duration::from_millis(40),
        ..Limits::default()
    };
    let budget = Budget::with_clock(
        limits,
        CancelToken::default(),
        Clock::steps(Duration::from_millis(1)),
    );
    let before = htmlparts::work_steps().unwrap_or(0);
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, htmlparts::work_steps().unwrap_or(0) - before)
}

#[test]
fn after_a_stop_while_parsing_no_sheet_check_runs() {
    let rules: String = (0..256)
        .map(|k| format!("[data-a*=\"q{k:03}\"]{{display:none}}"))
        .collect();
    // A comment of the same length: the parse reads the same pieces and stops at the same
    // point, so the two reads differ only in the work spent on the sheet.
    let comment = format!("/*{}*/", "c".repeat(rules.len() - 4));
    assert_eq!(rules.len(), comment.len());
    let (body, with_rules) = parse_stopped(&rules);
    let (plain, without) = parse_stopped(&comment);
    assert_eq!(body.blocks.len(), plain.blocks.len());
    assert!(body.blocks.len() > 100, "{}", body.blocks.len());
    assert!(find(&body, LossReason::Limit, "while parsing").is_some());
    // Reading the sheet is linear in its bytes; one check of each built element against the
    // rules would cost more than 100 steps an element.
    let extra = with_rules.saturating_sub(without);
    assert!(extra < 8 * rules.len() as u64, "{extra}");
    assert!(
        find(&body, LossReason::Limit, "hiding check").is_some(),
        "{:?}",
        body.losses
    );
}

/// B8b carry 3 supersedes the B5b loss: style text the depth cap lifted out is read.
#[test]
fn a_style_below_the_depth_cap_is_applied() {
    let page = format!(
        "{}<style>.x{{display:none}}</style><p class=x>XHIDE</p><p>y</p>",
        "<div>".repeat(300)
    );
    let body = read(&page);
    assert_eq!(texts(&body.blocks), ["y"]);
    assert!(
        find(&body, LossReason::Uncertain, "not applied").is_none(),
        "{:?}",
        body.losses
    );
}

#[test]
fn a_cancelled_read_says_cancelled() {
    let token = CancelToken::default();
    token.cancel();
    let budget = Budget::with_cancel(Limits::default(), token);
    let caps = Caps::default();
    let page = "<style>.x{display:none}</style><p>a</p><p class=x>b</p>";
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    assert!(
        body.losses.iter().any(|l| l.what.contains("cancelled")),
        "{:?}",
        body.losses
    );
    for l in &body.losses {
        assert!(!l.what.contains("time limit"), "{l:?}");
    }
}

#[test]
fn a_rule_left_open_at_a_style_end_does_not_reach_the_next() {
    for (styles, shown) in [
        (
            "<style>.s,</style><style>.t{display:none}</style>",
            vec!["S"],
        ),
        (
            "<style>@media screen,</style><style media=print>.s{display:none}</style>",
            vec!["S", "T"],
        ),
        (
            "<style>.s /* the list */</style><style>.t{display:none}</style>",
            vec!["S"],
        ),
    ] {
        let body = read(&format!("{styles}<p class=s>S</p><p class=t>T</p>"));
        assert_eq!(texts(&body.blocks), shown, "{styles}");
    }
}

#[test]
fn a_label_cut_by_the_depth_cap_is_a_named_loss() {
    let caps = Caps {
        max_depth: 6,
        ..Caps::default()
    };
    let page = "<form><div><div><fieldset><legend>Group</legend><div><label>Name \
                <input name=a></label></div></fieldset></div></div></form>";
    let body = run(&input(page.as_bytes(), &caps));
    let l = find(
        &body,
        LossReason::Limit,
        "1 form control sits below the depth cap of 6",
    )
    .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(l.what.contains("its label or fieldset legend"), "{l:?}");
    // The default cap reads the label: no such loss.
    assert!(find(&read(page), LossReason::Limit, "depth cap").is_none());
}

/// A page of `k` selects with `n` options each, read with a counted clock.
fn timed_forms(k: usize, max_steps: u64) -> (Body, u64) {
    let options = "<option>o</option>".repeat(200);
    let page = format!(
        "<form>{}</form><p>after</p>",
        format!("<select name=s>{options}</select>").repeat(k)
    );
    let caps = Caps::default();
    let clock = Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::from_millis(max_steps),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, CancelToken::default(), clock.clone());
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, clock.reads())
}

#[test]
fn the_form_reader_reads_the_clock_per_option() {
    // Each select of 200 options adds its 200 options and its control (found, built) to the
    // readings of its nodes in the parse, the hidden check and the walk.
    let (_, one) = timed_forms(1, u64::MAX);
    let (_, two) = timed_forms(2, u64::MAX);
    let (_, three) = timed_forms(3, u64::MAX);
    assert_eq!(three - two, two - one);
    // A budget that ends inside the form work stops it with the time loss.
    let (whole, reads) = timed_forms(20, u64::MAX);
    assert!(!whole.cut);
    let (body, _) = timed_forms(20, reads - 1000);
    assert!(body.cut);
    let l = find(&body, LossReason::Limit, "while reading the form controls")
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert_eq!(l.severity, Severity::Warning);
    // Only the form controls after that point are lost: the page's text is still read.
    assert!(
        l.what
            .contains("the form controls after that point were not read as form controls"),
        "{l:?}"
    );
    assert!(!l.what.contains("the content after that point"), "{l:?}");
    assert!(
        body.blocks.iter().any(|b| text(b) == "after"),
        "{:?}",
        body.blocks
    );
}

/// The page of [`timed_forms`] read with a token that cancels after `questions`.
fn cancelled_forms(k: usize, questions: u64) -> (Body, CancelToken) {
    let options = "<option>o</option>".repeat(200);
    let page = format!(
        "<form>{}</form><p>after</p>",
        format!("<select name=s>{options}</select>").repeat(k)
    );
    let caps = Caps::default();
    let token = CancelToken::after(questions);
    let budget = Budget::with_cancel(Limits::default(), token.clone());
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    (body, token)
}

#[test]
fn a_cancel_while_reading_forms_says_the_content_is_lost() {
    // The questions a whole read asks: what is left of a large count after it.
    let big = 10_000_000u64;
    let (whole, token) = cancelled_forms(20, big);
    assert!(!whole.cut);
    let mut left = 0u64;
    while !token.is_cancelled() {
        left += 1;
    }
    let asked = big - left;
    // A cancel inside the form work (most of the questions of this page) also stops the walk:
    // the old wording, never "the page's text is still read".
    let (body, _) = cancelled_forms(20, asked - 1000);
    assert!(body.cut);
    let l = find(&body, LossReason::Limit, "while reading the form controls")
        .unwrap_or_else(|| panic!("{:?}", body.losses));
    assert!(l.what.starts_with("the read was cancelled"), "{l:?}");
    assert!(
        l.what.contains("the content after that point was not read"),
        "{l:?}"
    );
    assert!(!l.what.contains("still read"), "{l:?}");
}

#[test]
fn a_mail_quote_keeps_its_kind_in_the_model() {
    let body = read(
        "<p>Thanks!</p><blockquote type=\"cite\"><p>Earlier</p>\
         <blockquote><p>Quoted line</p></blockquote></blockquote>",
    );
    let quote = body
        .blocks
        .iter()
        .find(|b| matches!(b, Block::Quote { .. }))
        .expect("a quote");
    let Block::Quote { kind, blocks, .. } = quote else {
        unreachable!()
    };
    assert_eq!(*kind, Some(rezzer_model::QuoteKind::Cite));
    // A plain quote inside it is no mail quote of its own.
    let inner = blocks
        .iter()
        .find_map(|b| match b {
            Block::Quote { kind, .. } => Some(*kind),
            _ => None,
        })
        .expect("the inner quote");
    assert_eq!(inner, None);
}

/// The plural words after a count of one in `text`: `1 frames`, `1 hidden parts`. A word
/// that ends in `ss` (`address`, `class`) is singular.
fn plural_after_one(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .windows(2)
        .filter(|w| w[0] == "1" || w[0].ends_with("(1"))
        .filter(|w| {
            let next = w[1].trim_end_matches([',', ';', ':', ')', '.']);
            next.ends_with('s') && !next.ends_with("ss") && next != "canvas"
        })
        .map(|w| format!("{} {}", w[0], w[1]))
        .collect()
}

/// One of each thing that gives a counted loss.
const ONE_OF_EACH: &str = "<html><head><style>.pos{position:absolute}</style></head><body>\
     <p hidden>Secret passage</p>\
     <p onclick=\"x()\">Click</p>\
     <p><a href=\"javascript:x()\">run</a></p>\
     <script>var a = 1;</script>\
     <iframe src=\"https://example.com/f\"></iframe>\
     <iframe srcdoc=\"<p>in</p>\"></iframe>\
     <object data=\"https://example.com/o\">fallback</object>\
     <embed src=\"https://example.com/e\">\
     <canvas>drawn</canvas>\
     <x-empty></x-empty>\
     <p><img alt=\"none\"></p>\
     <p><img src=\"https://example.com/r.png\" alt=\"remote\"></p>\
     <p><img src=\"file:///c/l.png\" alt=\"local\"></p>\
     <p><img src=\"data:image/png;base64,!!!!\" alt=\"bad\"></p>\
     <p><img src=\"about:blank\" alt=\"unusable\"></p>\
     <p>Shown</p></body></html>";

#[test]
fn a_count_of_one_is_said_in_the_singular() {
    let body = read(ONE_OF_EACH);
    assert!(body.losses.len() >= 8, "{:#?}", body.losses);
    let wrong: Vec<String> = body
        .losses
        .iter()
        .flat_map(|l| plural_after_one(&l.what))
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}\n{:#?}", body.losses);
    for said in [
        "1 hidden part of the page was left out",
        "1 iframe srcdoc document is not read; its length is listed",
        "1 canvas element is drawn by scripts",
        "2 frames are not loaded; their addresses are listed",
        "1 picture has no address",
        "1 picture at a remote address was not fetched; 1 address is listed",
    ] {
        assert!(
            body.losses.iter().any(|l| l.what.contains(said)),
            "{said}\n{:#?}",
            body.losses
        );
    }
}

#[test]
fn the_plural_check_finds_a_plural_after_one() {
    assert_eq!(plural_after_one("1 frames are not loaded"), ["1 frames"]);
    assert!(plural_after_one("1 frame is not loaded; 2 frames").is_empty());
    assert!(plural_after_one("1 address is listed").is_empty());
    assert!(plural_after_one("1 canvas element").is_empty());
    assert_eq!(plural_after_one("pictures (1 parts)"), ["(1 parts)"]);
}
