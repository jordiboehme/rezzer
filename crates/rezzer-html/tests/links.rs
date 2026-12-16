// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Anchors of element ids and in-page links (spec 11, plan Q4).

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Completeness, Confidence, Detection, Document, FormatId, Inline, LossReason, Severity,
    SourceInfo, plain_text,
};
use rezzer_render::{RenderOptions, render, split};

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

fn read(html: &str) -> Body {
    read_with(html, |_| {})
}

fn read_with(html: &str, set: impl FnOnce(&mut BodyInput<'_>)) -> Body {
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    set(&mut i);
    read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

/// A link as (its text, its target, internal).
type L = (String, String, bool);

fn links_in(list: &[Inline], out: &mut Vec<L>) {
    for i in list {
        if let Inline::Link {
            target,
            internal,
            inlines,
            ..
        } = i
        {
            out.push((plain_text(inlines), target.clone(), *internal));
            links_in(inlines, out);
        }
    }
}

fn walk<'a>(blocks: &'a [Block], f: &mut dyn FnMut(&'a Block)) {
    for b in blocks {
        f(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => walk(blocks, f),
            Block::List { items, .. } => items.iter().for_each(|i| walk(i, f)),
            _ => {}
        }
    }
}

fn links(blocks: &[Block]) -> Vec<L> {
    let mut out = Vec::new();
    walk(blocks, &mut |b| match b {
        Block::Paragraph { inlines, .. }
        | Block::Heading { inlines, .. }
        | Block::Task { inlines, .. } => links_in(inlines, &mut out),
        Block::Table { rows, .. } => rows
            .iter()
            .flatten()
            .for_each(|c| links_in(&c.inlines, &mut out)),
        _ => {}
    });
    out
}

fn link(text: &str, target: &str, internal: bool) -> L {
    (text.into(), target.into(), internal)
}

fn marks_in(list: &[Inline], out: &mut Vec<String>) {
    for i in list {
        match i {
            Inline::AnchorMark { anchor } => out.push(anchor.0.clone()),
            Inline::Link { inlines, .. } => marks_in(inlines, out),
            _ => {}
        }
    }
}

/// Every anchor in output order: block anchors, then the marks inside the block.
fn anchors(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    walk(blocks, &mut |b| {
        let anchor = match b {
            Block::Section { anchor, .. }
            | Block::Heading { anchor, .. }
            | Block::Paragraph { anchor, .. }
            | Block::List { anchor, .. }
            | Block::Table { anchor, .. }
            | Block::Code { anchor, .. }
            | Block::Spatial { anchor, .. }
            | Block::Quote { anchor, .. }
            | Block::Math { anchor, .. }
            | Block::Media { anchor, .. }
            | Block::Callout { anchor, .. }
            | Block::Rule { anchor, .. }
            | Block::ModelRead { anchor, .. }
            | Block::Task { anchor, .. } => anchor,
        };
        if let Some(a) = anchor {
            out.push(a.0.clone());
        }
        match b {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::Task { inlines, .. } => marks_in(inlines, &mut out),
            Block::Table { rows, .. } => rows
                .iter()
                .flatten()
                .for_each(|c| marks_in(&c.inlines, &mut out)),
            _ => {}
        }
    });
    out
}

fn doc(blocks: Vec<Block>) -> Document {
    let mut d = Document::new(SourceInfo {
        path: None,
        name: "page.html".into(),
        sha256: "00".into(),
        size: 1,
        format: FormatId::Html,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "test".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: None,
    });
    d.body = blocks;
    d
}

fn opts() -> RenderOptions {
    RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    }
}

fn markdown(blocks: Vec<Block>) -> String {
    render(&doc(blocks), Completeness::Complete, &opts())
}

#[test]
fn anchor_prefix_applies_to_ids_not_to_headings() {
    let page = "<h2>Intro</h2><p id=\"x\">Text</p><p id=\"y\">Not linked</p>\
                <p><a href=\"#x\">go</a></p>";
    let body = read_with(page, |i| i.anchor_prefix = "m2/");
    assert_eq!(anchors(&body.blocks), ["h:intro", "id:m2/x"]);
    assert_eq!(links(&body.blocks), [link("go", "#intro", true)]);
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn reserved_looking_ids_stay_apart() {
    let long = "L".repeat(300);
    let page = format!(
        "<h1>Top</h1><p id=\"fn:1\">a</p><p id=\"chrome:1\">b</p><p id=\"field:x\">c</p>\
         <p id=\"p3\">d</p><p>e <a name=\"old\"></a>f</p><p id=\"c&#1;d\">g</p>\
         <p id=\"{long}\">h</p><p id=\"fn:1\">a second element with the same id</p>\
         <p><a href=\"#fn:1\">1</a> <a href=\"#chrome:1\">2</a> <a href=\"#field:x\">3</a> \
         <a href=\"#p3\">4</a> <a href=\"#old\">5</a> <a href=\"#c&#1;d\">6</a> \
         <a href=\"#{long}\">7</a></p>"
    );
    let body = read(&page);
    let cut = format!("id:{}~1", "L".repeat(200));
    assert_eq!(
        anchors(&body.blocks),
        [
            "h:top",
            "id:fn:1",
            "id:chrome:1",
            "id:field:x",
            "id:p3",
            "id:old",
            "id:c_d",
            cut.as_str(),
        ]
    );
    // Every link lands on the one heading.
    let all = links(&body.blocks);
    assert_eq!(all.len(), 7);
    assert!(all.iter().all(|(_, t, i)| t == "#top" && *i), "{all:?}");
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn an_id_that_spells_a_heading_slug_lands_on_its_own_element() {
    // The heading "A" has the anchor `h:a`; the author id `a` stands under the heading "B".
    let page = "<h2>A</h2><p>first</p><h2>B</h2><p id=\"a\">target</p>\
                <h2>Summary</h2><p>one</p><h2>Summary</h2><p id=\"s\">two</p>\
                <p><a href=\"#a\">to a</a> <a href=\"#s\">to s</a></p>";
    let body = read(page);
    assert_eq!(
        anchors(&body.blocks),
        ["h:a", "h:b", "id:a", "h:summary", "h:summary-1", "id:s"]
    );
    assert_eq!(
        links(&body.blocks),
        [link("to a", "#b", true), link("to s", "#summary-1", true)]
    );
    let md = markdown(body.blocks);
    assert!(md.contains("[to a](#b)"), "{md}");
    assert!(md.contains("[to s](#summary-1)"), "{md}");
    // The Markdown gives the second "Summary" the fragment `summary-1`.
    assert_eq!(md.matches("## Summary\n").count(), 2, "{md}");
}

#[test]
fn link_to_an_id_inside_a_section_points_at_the_heading_before_it() {
    let page = "<h2>One</h2><p>x</p>\
                <h2>Two</h2><p>y <span id=\"in-text\">t</span></p>\
                <table><tr><th>K</th></tr><tr><td><span id=\"cell\">v</span></td></tr></table>\
                <ul><li><p id=\"item\">i</p></li></ul>\
                <h2 id=\"own\">Three <span id=\"inner\">x</span></h2>\
                <a name=\"four\"></a><h2>Four</h2><p>z</p>\
                <section id=\"five\"><h2>Five</h2><p>w</p></section>\
                <p><a href=\"#in-text\">1</a> <a href=\"#cell\">2</a> <a href=\"#item\">3</a> \
                <a href=\"#own\">4</a> <a href=\"#inner\">5</a> <a href=\"#four\">6</a> \
                <a href=\"#five\">7</a></p>";
    let body = read(page);
    let targets: Vec<String> = links(&body.blocks).into_iter().map(|l| l.1).collect();
    assert_eq!(
        targets,
        [
            "#two", "#two", "#two", "#three-x", "#three-x", "#four", "#five"
        ]
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn link_before_the_first_heading_and_hash_top_point_at_the_first_heading() {
    let page = "<p id=\"pre\">Before</p>\
                <p><a href=\"#pre\">a</a> <a href=\"#\">b</a> <a href=\"#top\">c</a> \
                <a href=\"#TOP\">d</a> <a href=\"\">e</a> <a href=\"#:~:text=First\">f</a></p>\
                <h1>First</h1><h2>Second</h2><p id=\"x\">x</p>\
                <p><a href=\"#x:~:text=x\">g</a></p>";
    let body = read(page);
    let targets: Vec<String> = links(&body.blocks).into_iter().map(|l| l.1).collect();
    assert_eq!(
        targets,
        [
            "#first", "#first", "#first", "#first", "#first", "#first", "#second"
        ]
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    // An element with the id `top` wins over the top of the page.
    let body =
        read("<h1>First</h1><h2>Second</h2><p id=\"top\">t</p><p><a href=\"#top\">c</a></p>");
    assert_eq!(links(&body.blocks), [link("c", "#second", true)]);
    // With no heading at all, the link text stays as text, with no loss.
    let body = read("<p id=\"x\">x</p><p><a href=\"#x\">a</a> and <a href=\"#top\">b</a></p>");
    assert!(links(&body.blocks).is_empty());
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    match &body.blocks[1] {
        Block::Paragraph { inlines, .. } => assert_eq!(plain_text(inlines), "a and b"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn broken_fragments_are_text_with_one_loss_naming_five() {
    let mut page = String::from("<h1>T</h1><p>");
    for n in 1..=7 {
        page.push_str(&format!("<a href=\"#missing-{n}\">m{n}</a> "));
    }
    // A text fragment on the missing id is not an anchor and gives no loss.
    page.push_str("<a href=\"#:~:text=T\">t</a></p>");
    let body = read(&page);
    assert_eq!(links(&body.blocks), [link("t", "#t", true)]);
    match &body.blocks[1] {
        Block::Paragraph { inlines, .. } => {
            assert_eq!(plain_text(inlines), "m1 m2 m3 m4 m5 m6 m7 t");
        }
        other => panic!("{other:?}"),
    }
    let broken: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("in-page links"))
        .collect();
    assert_eq!(broken.len(), 1, "{:?}", body.losses);
    assert_eq!(broken[0].why, LossReason::Damaged);
    assert_eq!(broken[0].severity, Severity::Info);
    assert_eq!(
        broken[0].what,
        "7 in-page links point at anchors that do not exist, first: #missing-1, #missing-2, \
         #missing-3, #missing-4, #missing-5"
    );
    assert!(!body.cut);
    // A long missing fragment is named cut, its control characters replaced.
    let long = format!("a&#1;{}", "z".repeat(1000));
    let body = read(&format!("<h1>T</h1><p><a href=\"#{long}\">x</a></p>"));
    let l = &body.losses[0];
    assert!(l.what.contains("first: #a_zzz"), "{}", l.what);
    assert!(l.what.len() < 400, "{}", l.what.len());
}

#[test]
fn javascript_and_data_hrefs_are_stored_short() {
    let page = "<h1>T</h1><p>\
                <a href=\"javascript:steal('TOKEN1')\">js</a> \
                <a href=\"vbscript:steal('TOKEN7')\">vb</a> \
                <a href=\" java&#9;script:steal('TOKEN2')\">tabbed</a> \
                <a href=\"data:text/html,&lt;b&gt;TOKEN3&lt;/b&gt;\">data</a> \
                <a href=\"https://user:TOKEN4@example.org/x\">userinfo</a> \
                <a href=\"mailto:a@example.org\">mail</a> <a href=\"tel:+491\">tel</a> \
                <a href=\"sms:+491\">sms</a> <a href=\"geo:1,2\">geo</a></p>\
                <blockquote cite=\"data:text/html,TOKEN5\"><p>q</p></blockquote>\
                <blockquote cite=\"https://u:TOKEN6@example.org/c\"><p>r</p></blockquote>";
    let body = read(page);
    assert_eq!(
        links(&body.blocks),
        [
            link("userinfo", "https://example.org/x", false),
            link("mail", "mailto:a@example.org", false),
            link("tel", "tel:+491", false),
            link("sms", "sms:+491", false),
            link("geo", "geo:1,2", false),
        ]
    );
    match &body.blocks[1] {
        Block::Paragraph { inlines, .. } => assert_eq!(
            plain_text(inlines),
            "js vb tabbed data userinfo mail tel sms geo"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(body.embedded.len(), 1, "{:?}", body.embedded);
    let e = &body.embedded[0];
    assert_eq!(e.kind, "data-link");
    assert_eq!(e.name, "data link 1");
    assert_eq!(e.target.as_deref(), Some("data:text/html;13 bytes"));
    let script = body
        .losses
        .iter()
        .find(|l| l.what.contains("script addresses"))
        .expect("the script links are counted");
    assert!(script.what.starts_with("3 links"), "{}", script.what);
    assert!(script.what.contains("livescript:"), "{}", script.what);
    assert_eq!(script.why, LossReason::NotImplemented);
    assert_eq!(script.severity, Severity::Info);
    let debug = format!("{body:?}");
    let mut d = doc(body.blocks.clone());
    d.losses = body.losses.clone();
    let json = serde_json::to_string(&d).unwrap();
    let md = markdown(body.blocks.clone());
    for token in [
        "TOKEN1", "TOKEN2", "TOKEN3", "TOKEN4", "TOKEN5", "TOKEN6", "TOKEN7",
    ] {
        assert!(!debug.contains(token), "{token} in {debug}");
        assert!(!json.contains(token), "{token} in {json}");
        assert!(!md.contains(token), "{token} in {md}");
    }
}

#[test]
fn same_document_links_follow_the_page_base() {
    let page = "<h1>T</h1><p id=\"x\">x</p><p>\
                <a href=\"#x\">1</a> <a href=\"page.html#x\">2</a> \
                <a href=\"https://example.org/a/page.html#x\">3</a> \
                <a href=\"other.html#x\">4</a></p>";
    let body = read_with(page, |i| {
        i.base = Some("https://u:pw@example.org/a/page.html")
    });
    assert_eq!(
        links(&body.blocks),
        [
            link("1", "#t", true),
            link("2", "#t", true),
            link("3", "#t", true),
            link("4", "https://example.org/a/other.html#x", false),
        ]
    );
    // Without a base, only a bare fragment is in the page; relative addresses stay as written.
    let body = read(page);
    assert_eq!(
        links(&body.blocks),
        [
            link("1", "#t", true),
            link("2", "page.html#x", false),
            link("3", "https://example.org/a/page.html#x", false),
            link("4", "other.html#x", false),
        ]
    );
}

#[test]
fn a_link_target_over_the_text_limit_is_dropped_without_a_cut() {
    let page = format!(
        "<p><a href=\"https://example.org/{}\">kept text</a></p>",
        "q".repeat(200)
    );
    let caps = Caps::default();
    let budget = Budget::new(Limits {
        max_text_bytes: 100,
        ..Limits::default()
    });
    let body = read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    assert!(!body.cut, "{:?}", body.losses);
    assert!(links(&body.blocks).is_empty());
    match &body.blocks[0] {
        Block::Paragraph { inlines, .. } => assert_eq!(plain_text(inlines), "kept text"),
        other => panic!("{other:?}"),
    }
    assert_eq!(body.losses.len(), 1, "{:?}", body.losses);
    let l = &body.losses[0];
    assert_eq!((l.why, l.severity), (LossReason::Limit, Severity::Info));
    assert!(l.what.contains("link target"), "{}", l.what);
}

/// `n` characters of plain words.
fn words(n: usize) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while out.len() < n {
        out.push_str(["lorem ", "ipsum ", "dolor ", "sit ", "amet "][i % 5]);
        i += 1;
    }
    out.trim_end().to_string()
}

#[test]
fn a_split_document_resolves_links_into_two_bodies() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let first = format!(
        "<h1>Summary</h1><p><a href=\"#later\">see later</a> {}</p>\
         <h1>Notes</h1><p id=\"later\">{}</p>",
        words(6_000),
        words(6_000)
    );
    let second = format!(
        "<h1>Summary</h1><p><a href=\"#n2\">see notes</a> {}</p>\
         <h1>Notes</h1><p id=\"n2\">{}</p>",
        words(6_000),
        words(6_000)
    );
    let mut i = input(first.as_bytes(), &caps);
    let a = read_body(&i, &mut state, &budget);
    i = input(second.as_bytes(), &caps);
    i.anchor_prefix = "m2/";
    let b = read_body(&i, &mut state, &budget);
    assert_eq!(links(&a.blocks), [link("see later", "#notes", true)]);
    assert_eq!(links(&b.blocks), [link("see notes", "#notes-1", true)]);
    let mut blocks = a.blocks;
    blocks.extend(b.blocks);
    let d = doc(blocks);
    let units = split(&d, &opts(), 2_500, "page").expect("the document is over the part size");
    let names: Vec<&str> = units.iter().map(|u| u.file.as_str()).collect();
    assert_eq!(names.len(), 4, "{names:?}");
    // Each link points at the part of its own body's "Notes", by the fragment the heading
    // has in that part.
    assert!(
        units[0]
            .markdown
            .contains(&format!("[see later]({}.md#notes)", units[1].file)),
        "{}",
        units[0].markdown
    );
    assert!(
        units[2]
            .markdown
            .contains(&format!("[see notes]({}.md#notes)", units[3].file)),
        "{}",
        units[2].markdown
    );
}

/// The reviewer's probe: the element limit stops the read before the target `z`.
fn limited(max_elements: u64) -> Body {
    let mut page = String::from("<h1>A</h1><p><a href=\"#z\">l</a> <a href=\"#nope\">m</a></p>");
    for _ in 0..20 {
        page.push_str("<p>filler</p>");
    }
    page.push_str("<h2>Z</h2><p id=\"z\">z</p>");
    let caps = Caps::default();
    let budget = Budget::new(Limits {
        max_elements,
        ..Limits::default()
    });
    read_body(
        &input(page.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    )
}

#[test]
fn a_target_a_limit_left_out_is_not_a_broken_anchor() {
    let body = limited(12);
    assert!(body.cut);
    assert!(links(&body.blocks).is_empty(), "{:?}", body.blocks);
    let left: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("a limit left out"))
        .collect();
    assert_eq!(left.len(), 1, "{:?}", body.losses);
    assert_eq!(
        (left[0].why, left[0].severity),
        (LossReason::Limit, Severity::Info)
    );
    assert!(
        left[0].what.starts_with("1 in-page link "),
        "{}",
        left[0].what
    );
    // The id that is nowhere in the page is still broken, under the same limit.
    let broken: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.why == LossReason::Damaged)
        .collect();
    assert_eq!(broken.len(), 1, "{:?}", body.losses);
    assert!(
        broken[0].what.ends_with("first: #nope"),
        "{}",
        broken[0].what
    );
    // Whole, the link lands on its heading and nothing is lost.
    let body = limited(u64::MAX);
    assert_eq!(links(&body.blocks)[0], link("l", "#z", true));
}

#[test]
fn a_present_target_is_never_broken_at_any_limit() {
    for max in 1..60 {
        let body = limited(max);
        for l in &body.losses {
            assert!(
                !(l.why == LossReason::Damaged && l.what.contains("#z")),
                "{max}: {l:?}"
            );
        }
        let landed = links(&body.blocks).iter().any(|x| x.0 == "l");
        let left = body
            .losses
            .iter()
            .any(|l| l.what.contains("a limit left out"));
        let text = body.blocks.iter().any(|b| match b {
            Block::Paragraph { inlines, .. } => plain_text(inlines).starts_with('l'),
            _ => false,
        });
        // The link is kept, or its text is kept and counted, or the read stopped before it.
        assert!(landed || left || !text, "{max}: {:?}", body.losses);
    }
}

#[test]
fn a_heading_that_holds_only_marks_is_not_built() {
    let page = "<h1>T</h1><h2><a name=\"x\"></a></h2><p>t</p><p><a href=\"#x\">l</a></p>\
                <h2>Section</h2><p>s</p>";
    let body = read(page);
    let headings: Vec<String> = anchors(&body.blocks)
        .into_iter()
        .filter(|a| a.starts_with("h:"))
        .collect();
    assert_eq!(headings, ["h:t", "h:section"]);
    assert_eq!(links(&body.blocks), [link("l", "#t", true)]);
    let md = markdown(body.blocks);
    // No heading line without text.
    assert!(
        md.lines()
            .all(|l| !l.starts_with('#') || !l.trim_start_matches('#').trim().is_empty()),
        "{md}"
    );
    assert!(md.contains("\n### Section\n"), "{md}");
}

#[test]
fn an_id_wins_over_an_a_name_with_the_same_value() {
    let page = "<a name=\"x\"></a><h1>A</h1><h2>B</h2><p id=\"x\">b</p>\
                <p><a href=\"#x\">l</a></p>";
    let body = read(page);
    assert_eq!(links(&body.blocks), [link("l", "#b", true)]);
    assert_eq!(
        anchors(&body.blocks)
            .iter()
            .filter(|a| a.starts_with("id:"))
            .count(),
        1
    );
}

#[test]
fn data_links_are_numbered_across_bodies() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let page = b"<p><a href=\"data:text/plain,a\">d</a></p>";
    let first = read_body(&input(page, &caps), &mut state, &budget);
    let second = read_body(&input(page, &caps), &mut state, &budget);
    assert_eq!(first.embedded[0].name, "data link 1");
    assert_eq!(second.embedded[0].name, "data link 2");
}

fn left_out_losses(body: &Body) -> Vec<&rezzer_model::Loss> {
    body.losses
        .iter()
        .filter(|l| {
            l.what.contains("in-page links point at") || l.what.contains("in-page link points at")
        })
        .collect()
}

#[test]
fn a_target_not_read_yet_says_so() {
    // A target inside an svg lands since svg is read (B7c); one in a select is not read yet.
    let page = "<h1>T</h1><svg><g id=\"s\"></g></svg>\
                <select><option id=\"o\">o</option></select>\
                <p><a href=\"#s\">l</a> <a href=\"#o\">m</a></p>";
    let body = read(page);
    let left = left_out_losses(&body);
    assert_eq!(left.len(), 1, "{:?}", body.losses);
    assert_eq!(
        left[0].what,
        "1 in-page link points at content not read yet (select, textarea); its text is kept"
    );
    assert_eq!(
        (left[0].why, left[0].severity),
        (LossReason::NotImplemented, Severity::Info)
    );
    assert!(!body.losses.iter().any(|l| l.what.contains("a limit")));
}

#[test]
fn a_hidden_target_says_hidden() {
    let page = "<h1>T</h1><div hidden><p id=\"x\">x</p></div><p><a href=\"#x\">l</a></p>";
    let body = read(page);
    let left = left_out_losses(&body);
    assert_eq!(left.len(), 1, "{:?}", body.losses);
    assert_eq!(
        left[0].what,
        "1 in-page link points at hidden content, which is left out; its text is kept"
    );
    assert_eq!(
        (left[0].why, left[0].severity),
        (LossReason::Unsupported, Severity::Info)
    );
    assert!(!body.losses.iter().any(|l| l.what.contains("a limit")));
    assert!(links(&body.blocks).is_empty());
}

#[test]
fn a_link_without_content_shows_its_accessible_name() {
    // An icon link: no content, so it shows its `aria-label`, else its `title`; the label
    // wins over the title, and content wins over both. No loss: nothing is missing.
    let body = read(
        "<ul><li><a href=\"https://x.example/a\" aria-label=\"On A\"></a></li>\
         <li><a href=\"https://x.example/b\" title=\"Feed B\"> </a></li>\
         <li><a href=\"https://x.example/c\" aria-label=\"Label C\" title=\"Title C\"></a></li>\
         <li><a href=\"https://x.example/d\" aria-label=\"Label D\">Text D</a></li></ul>",
    );
    assert_eq!(
        links(&body.blocks),
        [
            link("On A", "https://x.example/a", false),
            link("Feed B", "https://x.example/b", false),
            link("Label C", "https://x.example/c", false),
            link("Text D", "https://x.example/d", false),
        ]
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    let targets: Vec<&str> = body
        .page
        .link_list
        .iter()
        .map(|l| l.href.as_str())
        .collect();
    assert_eq!(targets.len(), 4, "{targets:?}");
}

#[test]
fn a_link_without_content_or_name_shows_its_address_and_names_the_loss() {
    // An empty `aria-label` is no name. The link is never an empty item: its address is its
    // text, and one loss counts such links. An empty address gives no text to show.
    let body = read(
        "<ul><li><a href=\"https://x.example/a\"></a></li>\
         <li><a href=\"https://x.example/b\" aria-label=\" \"></a></li>\
         <li><a href=\"\"></a>T</li></ul>",
    );
    assert_eq!(
        links(&body.blocks),
        [
            link("https://x.example/a", "https://x.example/a", false),
            link("https://x.example/b", "https://x.example/b", false),
        ]
    );
    let losses: Vec<String> = body.losses.iter().map(|l| l.what.clone()).collect();
    assert_eq!(
        losses,
        [
            "2 links have no text and no name (no aria-labelledby, aria-label or title); their \
             address is shown as their text"
        ]
    );
}

#[test]
fn a_picture_link_without_alt_text_is_said_as_such() {
    let losses = |html: &str| -> Vec<String> {
        read(html)
            .losses
            .iter()
            .filter(|l| l.what.contains("no name"))
            .map(|l| l.what.clone())
            .collect()
    };
    // Only picture links: the loss says that they hold a picture with no alt text.
    assert_eq!(
        losses("<p><a href=\"https://x.example/a\"><img src=\"https://x.example/a.png\"></a></p>"),
        [
            "1 link holds only a picture with no alt text and has no name (no aria-labelledby, \
             aria-label or title); its address is shown as its text"
        ]
    );
    // Picture links and empty links: both counts.
    assert_eq!(
        losses(
            "<p><a href=\"https://x.example/a\"><img src=\"https://x.example/a.png\"></a>\
             <a href=\"https://x.example/b\"></a><a href=\"https://x.example/c\"></a></p>"
        ),
        [
            "3 links have no text and no name (no aria-labelledby, aria-label or title), 1 of \
             them only a picture with no alt text; their address is shown as their text"
        ]
    );
    // A picture with alt text names the link: no loss.
    assert!(
        losses("<p><a href=\"https://x.example/a\"><img src=\"a.png\" alt=\"A\"></a></p>")
            .is_empty()
    );
}

#[test]
fn a_named_link_inside_text_keeps_the_spaces_around_it() {
    // The name takes the place of the link's content: the white space before the link is
    // written before it, as for a link with text (an aria-label name, a title name, an in-page
    // link, and a link with text for comparison).
    for (page, want) in [
        (
            "<p>Follow us on <a href=\"https://g.example/\" aria-label=\"GitHub\"></a> and more</p>",
            "Follow us on [GitHub](https://g.example/) and more",
        ),
        (
            "<p>Follow us on <a href=\"https://g.example/\" title=\"GitHub\"> </a> and more</p>",
            "Follow us on [GitHub](https://g.example/ \"GitHub\") and more",
        ),
        (
            "<p>x <a href=\"#t\" aria-label=\"To T\"></a> y</p><h2 id=\"t\">T</h2><p>z</p>",
            "x [To T](#t) y",
        ),
        (
            "<p>x <a href=\"#t\">go</a> y</p><h2 id=\"t\">T</h2><p>z</p>",
            "x [go](#t) y",
        ),
        // White space inside the link after an icon goes after the link, once.
        (
            "<p>x <a href=\"https://g.example/\" aria-label=\"G\"> <img src=\"i.png\"> </a> y</p>",
            "x [![](i.png)G](https://g.example/) y",
        ),
    ] {
        let md = markdown(read(page).blocks);
        assert!(md.contains(want), "{page}\n{md}");
    }
}

#[test]
fn a_link_that_shows_only_a_picture_without_text_takes_its_name() {
    // A link whose content shows no text (only an SVG, or an image with no alt or an empty
    // alt) is named like an empty link: aria-label, else title, else its address with the
    // loss. A picture with alt text is text: the link keeps it.
    let svg = "<svg viewBox=\"0 0 1 1\"><path d=\"M0 0L1 1\"/></svg>";
    let body = read(&format!(
        "<p><a href=\"https://g.example/a\" aria-label=\"GitHub\">{svg}</a></p>\
         <p><a href=\"https://g.example/b\" title=\"Feed\"><img src=\"i.png\"></a></p>\
         <p><a href=\"https://g.example/c\" aria-label=\"Home\"><img src=\"i.png\" alt=\"\"></a></p>\
         <p><a href=\"https://g.example/d\" aria-label=\"Home\"><img src=\"i.png\" alt=\"Logo\"></a></p>"
    ));
    let got = links(&body.blocks);
    assert_eq!(
        got,
        [
            link("GitHub", "https://g.example/a", false),
            link("Feed", "https://g.example/b", false),
            link("Home", "https://g.example/c", false),
            link("Logo", "https://g.example/d", false),
        ],
        "{:#?}",
        body.blocks
    );
    let named: Vec<String> = body
        .losses
        .iter()
        .map(|l| l.what.clone())
        .filter(|w| w.contains("no text and no name"))
        .collect();
    assert!(named.is_empty(), "{named:?}");

    let body = read(&format!(
        "<p><a href=\"https://g.example/a\">{svg}</a></p>\
         <p><a href=\"https://g.example/b\"><img src=\"i.png\"></a></p>"
    ));
    assert_eq!(
        links(&body.blocks),
        [
            link("https://g.example/a", "https://g.example/a", false),
            link("https://g.example/b", "https://g.example/b", false),
        ],
        "{:#?}",
        body.blocks
    );
    let losses: Vec<String> = body.losses.iter().map(|l| l.what.clone()).collect();
    assert!(
        losses.contains(
            &"2 links hold only a picture with no alt text and have no name (no \
              aria-labelledby, aria-label or title); their address is shown as their text"
                .to_owned()
        ),
        "{losses:?}"
    );
}

#[test]
fn an_svg_link_is_named_by_its_alt_text_not_by_its_drawn_text() {
    // An SVG with a title or an aria-label has alt text: the link shows it. Text drawn in the
    // SVG is written with the picture, outside the line, so a link holding only such an SVG
    // shows nothing and is named: aria-label, else its address with the loss.
    let drawn = "<svg viewBox=\"0 0 9 9\"><text x=\"1\" y=\"5\">Hi</text></svg>";
    let body = read(&format!(
        "<p>Follow <a href=\"https://g.example/a\"><svg viewBox=\"0 0 1 1\"><title>Octocat\
         </title><path d=\"M0 0L1 1\"/></svg></a> now</p>\
         <p>Follow <a href=\"https://g.example/b\"><svg role=\"img\" aria-label=\"GitHub\" \
         viewBox=\"0 0 1 1\"><path d=\"M0 0L1 1\"/></svg></a> now</p>\
         <p>Follow <a href=\"https://g.example/c\" aria-label=\"Hello\">{drawn}</a> now</p>\
         <p>Follow <a href=\"https://g.example/d\">{drawn}</a> now</p>"
    ));
    assert_eq!(
        links(&body.blocks),
        [
            link("Octocat", "https://g.example/a", false),
            link("GitHub", "https://g.example/b", false),
            link("Hello", "https://g.example/c", false),
            link("https://g.example/d", "https://g.example/d", false),
        ]
    );
    let losses: Vec<String> = body.losses.iter().map(|l| l.what.clone()).collect();
    assert!(
        losses.contains(
            &"1 link holds only a picture with no alt text and has no name (no \
              aria-labelledby, aria-label or title); its address is shown as its text"
                .to_owned()
        ),
        "{losses:?}"
    );
}

#[test]
fn a_link_without_text_is_named_by_its_labelledby_targets() {
    // `aria-labelledby` names the link by the text of its targets (read once each, hidden
    // ones too), before its `aria-label`. The real case: MDN's "Learn more" help link, whose
    // target is a hidden span in its shadow tree holding a slot.
    let svg = "<svg viewBox=\"0 0 1 1\"><path d=\"M0 0L1 1\"/></svg>";
    let body = read(&format!(
        "<p><a href=\"https://g.example/a\" aria-labelledby=\"n m\" aria-label=\"L\">{svg}</a>\
         <span id=n>Learn</span> <span id=m>more</span></p>\
         <p><a href=\"https://g.example/b\" aria-labelledby=\"zz\" aria-label=\"Label\">{svg}</a></p>\
         <p><a href=\"https://g.example/c\" aria-labelledby=\"self\" id=self>{svg}</a></p>\
         <div><mdn-button><template shadowrootmode=open><a href=\"https://g.example/d\" \
         aria-labelledby=label>{svg}<span id=label hidden><slot></slot></span></a></template>\
         Help</mdn-button></div>"
    ));
    let got = links(&body.blocks);
    assert_eq!(
        got,
        [
            link("Learn more", "https://g.example/a", false),
            link("Label", "https://g.example/b", false),
            link("https://g.example/c", "https://g.example/c", false),
            link("Help", "https://g.example/d", false),
        ],
        "{:#?}",
        body.blocks
    );
    let losses: Vec<String> = body.losses.iter().map(|l| l.what.clone()).collect();
    assert!(
        losses.contains(
            &"1 link holds only a picture with no alt text and has no name (no \
              aria-labelledby, aria-label or title); its address is shown as its text"
                .to_owned()
        ),
        "{losses:?}"
    );
}

#[test]
fn a_links_own_aria_label_wins_over_a_title_inside_its_svg() {
    let body = read(
        "<p>Follow <a href=\"https://g.example/a\" aria-label=\"Hello\"><svg viewBox=\"0 0 1 1\">\
         <title>Octocat</title><path d=\"M0 0L1 1\"/></svg></a> now</p>",
    );
    assert_eq!(
        links(&body.blocks),
        [link("Hello", "https://g.example/a", false)],
        "{:#?}",
        body.blocks
    );
}

#[test]
fn a_link_holding_only_a_line_break_is_named_like_an_empty_link() {
    let body = read(
        "<p>x <a href=\"https://g.example/a\" aria-label=\"G\"><br></a> y</p>\
         <p>x <a href=\"https://g.example/b\" title=\"T\"><br></a> y</p>\
         <p>x <a href=\"https://g.example/c\"><br></a> y</p>",
    );
    let got = links(&body.blocks);
    assert_eq!(got.len(), 3, "{:#?}", body.blocks);
    assert_eq!(got[0], link("G", "https://g.example/a", false));
    assert_eq!(got[1], link("T", "https://g.example/b", false));
    assert!(got[2].0.contains("https://g.example/c"), "{got:?}");
    let losses: Vec<String> = body.losses.iter().map(|l| l.what.clone()).collect();
    assert!(
        losses
            .iter()
            .any(|l| l.starts_with("1 link has no text and no name")),
        "{losses:?}"
    );
}

#[test]
fn a_link_holding_only_a_space_keeps_the_space_outside() {
    // The link's only content is white space between two words: the name takes its place,
    // and the words on both sides stay apart from it.
    let md =
        markdown(read("<p>x<a href=\"https://g.example/\" aria-label=\"G\"> </a>y</p>").blocks);
    assert!(md.contains("x [G](https://g.example/) y"), "{md}");
}

#[test]
fn a_block_holding_only_a_form_control_gives_no_empty_block() {
    // A control's place is the mark of its form field, which shows nothing: a paragraph or a
    // cell holding only a control holds only that mark (as a paragraph holding only an id
    // does) and writes no empty block, and a table with a column of checkboxes reads as
    // without them.
    let body = read(
        "<p>Before</p><p><input name=q></p><p><textarea name=t>x</textarea></p>\
         <table><tr><th></th><th>Name</th></tr><tr><td><input type=checkbox name=a></td>\
         <td>Ann</td></tr><tr><td><input type=checkbox name=b></td><td>Bob</td></tr></table>\
         <p>After</p>",
    );
    let md = markdown(body.blocks.clone());
    assert!(!md.contains("\n\n\n"), "{md}");
    for b in &body.blocks {
        if let Block::Paragraph { inlines, .. } = b {
            assert!(
                !plain_text(inlines).trim().is_empty()
                    || inlines.iter().all(|i| matches!(
                        i,
                        Inline::AnchorMark { anchor } if anchor.0.starts_with("field:")
                    )),
                "{b:?}"
            );
        }
    }
    assert!(md.contains("Before\n\n"), "{md}");
    assert!(md.contains("| Ann |"), "{md}");
}

fn astray_losses(body: &Body) -> Vec<String> {
    body.losses
        .iter()
        .filter(|l| l.what.contains("section has no heading of its own"))
        .inspect(|l| assert_eq!((l.severity, l.why), (Severity::Info, LossReason::Uncertain)))
        .map(|l| l.what.clone())
        .collect()
}

#[test]
fn a_target_in_a_section_without_a_heading_does_not_take_the_heading_of_another_section() {
    // The Standard Ebooks shape: the heading before `#dedication` and `#epigraph` belongs to
    // the introduction's last part, a section that does not hold them.
    let page = "<section id=\"introduction\"><h2>Introduction</h2>\
                <section id=\"intro-3\"><h3>III</h3><p>c</p></section></section>\
                <section id=\"dedication\"><p>To the memory of</p></section>\
                <section id=\"epigraph\"><blockquote><p>The grand principle</p></blockquote>\
                </section>\
                <section id=\"chapter-1\"><h2>Chapter I</h2><p>d</p></section>\
                <nav><p><a href=\"#dedication\">Dedication</a> <a href=\"#epigraph\">Epigraph</a> \
                <a href=\"#intro-3\">3</a> <a href=\"#chapter-1\">One</a></p></nav>";
    let body = read(page);
    assert_eq!(
        links(&body.blocks),
        [link("3", "#iii", true), link("One", "#chapter-i", true)]
    );
    assert_eq!(
        astray_losses(&body),
        [
            "2 in-page links point at places whose section has no heading of its own; their \
          text is kept"
        ]
    );
    // The link text stays.
    let text = format!("{:?}", body.blocks);
    assert!(
        text.contains("Dedication") && text.contains("Epigraph"),
        "{text}"
    );
    // One such link is said in the singular.
    let one = read(
        "<section id=\"introduction\"><h2>Introduction</h2><p>c</p></section>\
         <section id=\"dedication\"><p>To the memory of</p></section>\
         <nav><p><a href=\"#dedication\">Dedication</a></p></nav>",
    );
    assert_eq!(
        astray_losses(&one),
        [
            "1 in-page link points at a place whose section has no heading of its own; its \
             text is kept"
        ]
    );
}

#[test]
fn a_target_in_the_section_of_the_heading_before_still_lands_on_it() {
    // The heading's section is the body (main is not a sectioning element): it holds the
    // target.
    let body = read(
        "<main><h1>T</h1><section id=\"intro\"><p>i</p></section></main><p><a href=\"#intro\">a</a></p>",
    );
    assert_eq!(links(&body.blocks), [link("a", "#t", true)]);
    assert!(astray_losses(&body).is_empty(), "{:?}", body.losses);
    // A target inside the heading's own section.
    let body = read(
        "<section><h2>A</h2><div><p id=\"in\">x</p></div></section><p><a href=\"#in\">a</a></p>",
    );
    assert_eq!(links(&body.blocks), [link("a", "#a", true)]);
    // A section that opens with its own heading lands on it, whatever stands before.
    let body = read(
        "<section><h2>A</h2></section><section id=\"x\"><h2>B</h2><p>b</p></section>\
         <p><a href=\"#x\">a</a></p>",
    );
    assert_eq!(links(&body.blocks), [link("a", "#b", true)]);
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}
