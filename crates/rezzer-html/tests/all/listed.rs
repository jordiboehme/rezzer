// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scripts, data blocks, frames, templates and custom elements in the model (spec 12.6 and
//! 13): listed as `Embedded` entries with no text, counted in the page facet, one loss per
//! kind; the text of a script appears nowhere.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Completeness, Confidence, Detection, Document, Embedded, FormatId, LossReason, Severity,
    SourceInfo,
};
use rezzer_render::{RenderOptions, render};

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
        extract_assets: true,
        caps,
    }
}

fn read_full(
    html: &str,
    caps: &Caps,
    limits: Limits,
    state: &mut BodyState,
    f: impl FnOnce(&mut BodyInput<'_>),
) -> Body {
    let mut i = input(html.as_bytes(), caps);
    f(&mut i);
    read_body(&i, state, &Budget::new(limits))
}

fn read_with(html: &str, f: impl FnOnce(&mut BodyInput<'_>)) -> Body {
    read_full(
        html,
        &Caps::default(),
        Limits::default(),
        &mut BodyState::default(),
        f,
    )
}

fn read(html: &str) -> Body {
    read_with(html, |_| {})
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

fn markdown(blocks: Vec<Block>) -> String {
    let opts = RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    };
    render(&doc(blocks), Completeness::Complete, &opts)
}

/// Everything the body gives an agent, as JSON.
fn json(b: &Body) -> String {
    [
        serde_json::to_string(&b.blocks).unwrap(),
        serde_json::to_string(&b.assets).unwrap(),
        serde_json::to_string(&b.page).unwrap(),
        serde_json::to_string(&b.embedded).unwrap(),
        serde_json::to_string(&b.losses).unwrap(),
        serde_json::to_string(&b.fields).unwrap(),
    ]
    .join("\n")
}

fn losses_with<'a>(body: &'a Body, word: &str) -> Vec<&'a rezzer_model::Loss> {
    body.losses
        .iter()
        .filter(|l| l.what.contains(word))
        .collect()
}

fn one_loss<'a>(body: &'a Body, word: &str, why: LossReason) -> &'a rezzer_model::Loss {
    let found = losses_with(body, word);
    assert_eq!(found.len(), 1, "{word}: {:?}", body.losses);
    assert_eq!(found[0].why, why, "{:?}", found[0]);
    assert_eq!(found[0].severity, Severity::Info, "{:?}", found[0]);
    found[0]
}

fn entry(kind: &str, name: &str, detail: Option<&str>, target: Option<&str>) -> Embedded {
    Embedded {
        kind: kind.into(),
        name: name.into(),
        detail: detail.map(str::to_owned),
        target: target.map(str::to_owned),
        text: None,
    }
}

fn of_kind<'a>(b: &'a Body, kinds: &[&str]) -> Vec<&'a Embedded> {
    b.embedded
        .iter()
        .filter(|e| kinds.contains(&e.kind.as_str()))
        .collect()
}

fn text_of(b: &Body) -> String {
    markdown(b.blocks.clone())
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A PNG header of `w` by `h` pixels, as a `data:` URL.
fn png_url(w: u32, h: u32) -> String {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    format!("data:image/png;base64,{}", b64(&v))
}

#[test]
fn inline_script_text_appears_nowhere() {
    let png = png_url(16, 16);
    let page = format!(
        "<html><head><script>var head = 'TOKENHEAD';</script>\
         <script type=\"application/json\">{{\"k\":\"TOKENHEADDATA\"}}</script></head><body>\
         <script>window.session = 'TOKENFIRST';</script>\
         <script id=\"__NEXT_DATA__\" type=\"application/json\">{{\"props\":\"TOKENNEXT\"}}</script>\
         <h1 onclick=\"go('TOKENHANDLER')\">Title</h1>\
         <p><a href=\"javascript:run('TOKENLINK')\">Run</a> and \
         <img src=\"{png}\" alt=\"Red\"></p>\
         <iframe src=\"javascript:frame('TOKENFRAME')\"></iframe>\
         <object data=\"javascript:obj('TOKENOBJECT')\">Object fallback</object>\
         <svg viewBox=\"0 0 10 10\"><script>svg('TOKENSVG')</script><rect width=\"5\" \
         height=\"5\"/></svg><noscript><p>Enable scripts</p></noscript></body></html>"
    );
    let body = read(&page);
    let debug = format!("{body:?}");
    let json = json(&body);
    let md = text_of(&body);
    let tokens = [
        "TOKENHEAD",
        "TOKENHEADDATA",
        "TOKENFIRST",
        "TOKENNEXT",
        "TOKENHANDLER",
        "TOKENLINK",
        "TOKENFRAME",
        "TOKENOBJECT",
        "TOKENSVG",
    ];
    // The asset files: the bytes of every blob.
    assert!(!body.blobs.is_empty());
    for token in tokens {
        assert!(!debug.contains(token), "{token} in {debug}");
        assert!(!json.contains(token), "{token} in {json}");
        assert!(!md.contains(token), "{token} in {md}");
        for blob in &body.blobs {
            assert!(
                !blob
                    .bytes
                    .windows(token.len())
                    .any(|w| w == token.as_bytes()),
                "{token} in {}",
                blob.asset
            );
        }
    }
    assert!(md.contains("Enable scripts"), "{md}");
    assert!(md.contains("Object fallback"), "{md}");
    assert!(body.embedded.iter().all(|e| e.text.is_none()));
    // A script or data address is never a name.
    assert!(
        body.embedded
            .iter()
            .all(|e| !e.name.contains("javascript") && !e.name.starts_with("data:")),
        "{:?}",
        body.embedded
    );
    let c = &body.page.counts;
    assert_eq!((c.scripts, c.data_blocks, c.handlers), (2, 2, 1));
    // One loss for the scripts, the handler and the script addresses (the SVG picture's own
    // loss says what was left out of its file).
    let found: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.starts_with("the page has"))
        .collect();
    assert_eq!(found.len(), 1, "{:?}", body.losses);
    let l = found[0];
    assert_eq!(l.why, LossReason::NotImplemented);
    assert!(
        l.what.starts_with(
            "the page has 2 scripts; content they build when the page is shown is not here"
        ),
        "{}",
        l.what
    );
    assert!(l.what.contains("1 event handler attribute "), "{}", l.what);
    assert!(
        l.what.contains("1 link points at a script address ("),
        "{}",
        l.what
    );
    assert!(
        l.what
            .contains("2 frames and objects name a script address"),
        "{}",
        l.what
    );
    assert_eq!(losses_with(&body, "at a script address").len(), 1);
    // A `noframes` inside `noframes` content of a frameset page stays raw text: never shown,
    // never named, counted as left out.
    let page = "<html><frameset><frame src=\"a.html\"></frameset><noframes><p>Outer</p>\
                <noframes><b>RAWTAG</b> &amp;amp; <script>NF_TOK</script></noframes></html>";
    for depth in [2, 3, 4, 6, 256] {
        let caps = Caps {
            max_depth: depth,
            ..Caps::default()
        };
        let body = read_full(
            page,
            &caps,
            Limits::default(),
            &mut BodyState::default(),
            |_| {},
        );
        let debug = format!("{body:?}");
        let all = self::json(&body);
        let md = text_of(&body);
        for token in ["NF_TOK", "RAWTAG"] {
            assert!(!debug.contains(token), "{token} at {depth} in {debug}");
            assert!(!all.contains(token), "{token} at {depth} in {all}");
            assert!(!md.contains(token), "{token} at {depth} in {md}");
        }
        assert!(md.contains("Outer"), "{md}");
        let l = one_loss(&body, "noframes", LossReason::Unsupported);
        assert!(
            l.what.starts_with("1 noframes element inside"),
            "{}",
            l.what
        );
    }
}

#[test]
fn scripts_and_data_blocks_are_listed_as_embedded() {
    let page = "<script src=\"/js/app.js\"></script>\
                <script type=\"module\" src=\"lib.mjs\"></script>\
                <script src=\"javascript:void(0)\"></script>\
                <script>var a = 1;</script>\
                <script id=\" __NEXT_DATA__ \" type=\"application/json\">{\"a\":1}</script>\
                <script type=\"importmap\">{}</script><p>Text</p>";
    let body = read_with(page, |i| i.base = Some("https://example.org/dir/page.html"));
    assert_eq!(
        of_kind(&body, &["script", "data-block"]),
        vec![
            &entry(
                "script",
                "https://example.org/js/app.js",
                Some("remote"),
                Some("https://example.org/js/app.js")
            ),
            &entry(
                "script",
                "https://example.org/dir/lib.mjs",
                Some("type module, remote"),
                Some("https://example.org/dir/lib.mjs")
            ),
            &entry("script", "script 3", Some("script address, not run"), None),
            &entry("script", "script 4", Some("10 bytes inline"), None),
            &entry(
                "data-block",
                "__NEXT_DATA__",
                Some("type application/json, 7 bytes"),
                None
            ),
            &entry(
                "data-block",
                "data block 2",
                Some("type importmap, 2 bytes"),
                None
            ),
        ]
    );
    assert_eq!(body.page.counts.scripts, 4);
    assert_eq!(body.page.counts.data_blocks, 2);
    let l = one_loss(&body, "scripts", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "the page has 4 scripts; content they build when the page is shown is not here"
    );
    // Without a base a relative address is a local file, kept as written.
    let body = read("<script src=\"app.js\"></script>");
    assert_eq!(
        body.embedded,
        vec![entry("script", "app.js", Some("local"), Some("app.js"))]
    );
}

#[test]
fn script_links_alone_keep_their_wording() {
    let body = read("<p><a href=\"javascript:a()\">1</a> <a href=\"vbscript:b\">2</a></p>");
    let l = one_loss(&body, "script addresses", LossReason::NotImplemented);
    assert!(
        l.what.starts_with("2 links point at script addresses"),
        "{}",
        l.what
    );
    assert_eq!(body.page.counts.scripts, 0);
}

#[test]
fn iframe_is_listed_never_loaded() {
    let page = "<p>See <iframe src=\"https://www.youtube.com/embed/x\" title=\"Talk\" \
                width=\"560\" height=\"315\">RAWFRAME</iframe></p>\
                <iframe src=\"javascript:alert(1)\"></iframe>\
                <iframe srcdoc=\"&lt;p&gt;Hi&lt;/p&gt;\"></iframe>\
                <iframe name=\"side\" src=\"data:text/html,%3Cp%3EX\"></iframe>";
    let body = read(page);
    assert_eq!(
        body.embedded,
        vec![
            entry(
                "iframe",
                "https://www.youtube.com/embed/x",
                Some("title Talk, 560 by 315, remote"),
                Some("https://www.youtube.com/embed/x")
            ),
            entry("iframe", "iframe 2", Some("script address, not run"), None),
            entry("iframe", "iframe 3", Some("srcdoc of 9 bytes"), None),
            entry(
                "iframe",
                "iframe 4",
                Some("title side, data"),
                Some("data:text/html;4 bytes")
            ),
        ]
    );
    assert!(!text_of(&body).contains("RAWFRAME"));
    assert_eq!(body.page.counts.frames, 4);
    let l = one_loss(&body, "frames are not loaded", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "4 frames are not loaded; their addresses are listed"
    );
    let l = one_loss(&body, "srcdoc", LossReason::NotImplemented);
    assert!(
        l.what.starts_with("1 iframe srcdoc document is"),
        "{}",
        l.what
    );
    assert!(!body.cut);
}

#[test]
fn object_fallback_text_is_read() {
    let page = "<object data=\"doc.pdf\" type=\"application/pdf\"><p>Get the PDF</p></object>\
                <embed src=\"anim.swf\"><canvas>Your browser cannot draw</canvas>";
    let body = read(page);
    assert_eq!(
        body.embedded,
        vec![
            entry("object", "doc.pdf", Some("local"), Some("doc.pdf")),
            entry("embed", "anim.swf", Some("local"), Some("anim.swf")),
            entry("canvas", "canvas 1", None, None),
        ]
    );
    let md = text_of(&body);
    assert!(md.contains("Get the PDF"), "{md}");
    assert!(md.contains("Your browser cannot draw"), "{md}");
    assert_eq!(body.page.counts.frames, 0);
    one_loss(&body, "object element", LossReason::NotImplemented);
    one_loss(&body, "embed element", LossReason::NotImplemented);
    one_loss(&body, "canvas element", LossReason::NotImplemented);
    assert!(losses_with(&body, "frames").is_empty(), "{:?}", body.losses);
}

#[test]
fn srcdoc_is_listed_with_its_length() {
    let body = read(
        "<iframe srcdoc=\"&lt;h1&gt;SRCDOC&lt;/h1&gt;\" src=\"https://e.example/\">\
                     </iframe><iframe srcdoc=\"x\"></iframe>",
    );
    assert_eq!(
        body.embedded[0],
        entry(
            "iframe",
            "https://e.example/",
            Some("srcdoc of 15 bytes, remote"),
            Some("https://e.example/")
        )
    );
    let l = one_loss(&body, "srcdoc", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "2 iframe srcdoc documents are not read; their lengths are listed"
    );
    assert!(!json(&body).contains("SRCDOC"));
}

#[test]
fn links_to_a_frame_land_on_it() {
    let page = "<p><a href=\"#player\">Watch</a></p>\
                <p>Video: <iframe id=\"player\" src=\"https://v.example/e\"></iframe></p>";
    let body = read(page);
    assert!(
        losses_with(&body, "in-page link").is_empty(),
        "{:?}",
        body.losses
    );
    // The frame's id is an anchor where it stands.
    assert!(
        format!("{:?}", body.blocks).contains("Anchor(\"id:player\")"),
        "{:?}",
        body.blocks
    );
}

#[test]
fn links_into_frame_content_say_so() {
    let page = "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
                <p><a href=\"#inner\">In the frame</a></p>\
                <iframe src=\"a.html\"><p id=\"inner\">INNERTEXT</p></iframe></body></html>";
    let body = read_with(page, |i| i.name = "page.xhtml");
    assert_eq!(body.page.parser, "xml");
    assert!(!text_of(&body).contains("INNERTEXT"));
    let l = one_loss(&body, "in-page link", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "1 in-page link points at content inside frames, which is not loaded; its text is kept"
    );
}

#[test]
fn frameset_reads_noframes() {
    let page = "<html><head><title>T</title></head><frameset cols=\"30%,70%\">\
                <frame src=\"menu.html\" name=\"menu\"><frame src=\"main.html\"></frameset>\
                <noframes><h1>Welcome</h1><p>Tom &amp; Jerry, <a href=\"main.html\">the \
                content</a>.</p></noframes></html>";
    let body = read(page);
    let md = text_of(&body);
    assert!(md.contains("## Welcome"), "{md}");
    assert!(md.contains("Tom \\& Jerry"), "{md}");
    assert!(!md.contains("<p>"), "{md}");
    assert!(
        matches!(body.blocks[0], Block::Heading { level: 1, .. }),
        "{:?}",
        body.blocks
    );
    assert_eq!(
        body.embedded,
        vec![
            // Spec 12.6: every frame is an `iframe` entry.
            entry(
                "iframe",
                "menu.html",
                Some("title menu, local"),
                Some("menu.html")
            ),
            entry("iframe", "main.html", Some("local"), Some("main.html")),
        ]
    );
    assert_eq!(body.page.counts.frames, 2);
    assert!(
        losses_with(&body, "noframes").is_empty(),
        "{:?}",
        body.losses
    );
    assert_eq!(body.page.link_list.len(), 1);
}

#[test]
fn template_is_counted_not_read() {
    let body = read(
        "<p>Shown</p><template><p>TEMPLATETEXT</p></template><template id=\"row\"></template>",
    );
    assert_eq!(body.page.counts.templates, 2);
    assert!(!json(&body).contains("TEMPLATETEXT"));
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn empty_custom_elements_are_counted_by_name_sorted() {
    let body = read(
        "<zz-top></zz-top><app-root></app-root><app-root> </app-root>\
         <my-card>Card text</my-card>",
    );
    assert_eq!(
        body.page.counts.custom_elements,
        vec![("app-root".to_string(), 2), ("zz-top".to_string(), 1)]
    );
    assert!(text_of(&body).contains("Card text"));
    let l = one_loss(&body, "custom elements", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "3 custom elements hold no content in the file (app-root, zz-top); scripts would \
         build it"
    );
}

#[test]
fn the_custom_element_loss_names_a_few_names_both_ways() {
    let names = |n: usize| -> String {
        (0..n)
            .map(|i| format!("<c-{i}></c-{i}>"))
            .collect::<String>()
    };
    let at = rezzer_html::CUSTOM_NAMES_SHOWN;
    let body = read(&names(at));
    let l = one_loss(&body, "custom elements", LossReason::NotImplemented);
    assert!(!l.what.contains("more"), "{}", l.what);
    assert!(l.what.contains(&format!("c-{}", at - 1)), "{}", l.what);
    let body = read(&names(at + 1));
    let l = one_loss(&body, "custom elements", LossReason::NotImplemented);
    assert!(l.what.contains("and 1 more name)"), "{}", l.what);
    assert!(!l.what.contains(&format!("c-{at})")), "{}", l.what);
}

#[test]
fn listing_stops_at_the_address_total_and_says_so() {
    let page = "<script>var a = 1;</script>".repeat(5);
    let body = read(&page);
    assert_eq!(of_kind(&body, &["script"]).len(), 5);
    let l = one_loss(&body, "scripts", LossReason::NotImplemented);
    assert!(!l.what.contains("are listed"), "{}", l.what);
    let caps = Caps {
        max_address_bytes: 600,
        ..Caps::default()
    };
    let body = read_full(
        &page,
        &caps,
        Limits::default(),
        &mut BodyState::default(),
        |_| {},
    );
    let listed = of_kind(&body, &["script"]).len();
    assert!(listed > 0 && listed < 5, "{listed}");
    assert_eq!(body.page.counts.scripts, 5);
    let l = one_loss(&body, "scripts", LossReason::NotImplemented);
    assert!(
        l.what
            .contains(&format!("{listed} of the 5 scripts are listed")),
        "{}",
        l.what
    );
}

#[test]
fn names_count_on_across_bodies() {
    let mut state = BodyState::default();
    let caps = Caps::default();
    let one = read_full(
        "<script>1</script><iframe></iframe>",
        &caps,
        Limits::default(),
        &mut state,
        |_| {},
    );
    let two = read_full(
        "<script>2</script><iframe></iframe>",
        &caps,
        Limits::default(),
        &mut state,
        |_| {},
    );
    let names = |b: &Body| {
        b.embedded
            .iter()
            .map(|e| e.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&one), ["script 1", "iframe 1"]);
    assert_eq!(names(&two), ["script 2", "iframe 2"]);
}

#[test]
fn long_values_are_cut_and_marked() {
    let max = rezzer_html::LISTED_VALUE_BYTES;
    let at = "t".repeat(max);
    let over = "t".repeat(max + 1);
    let body = read(&format!(
        "<iframe title=\"{at}\"></iframe><iframe title=\"{over}\"></iframe>\
         <iframe title=\"a&#x202E;b&#1;c\"></iframe>"
    ));
    assert_eq!(
        body.embedded[0].detail.as_deref(),
        Some(&*format!("title {at}"))
    );
    assert_eq!(
        body.embedded[1].detail.as_deref(),
        Some(&*format!("title {at}..."))
    );
    assert_eq!(body.embedded[2].detail.as_deref(), Some("title a_b_c"));
}

#[test]
fn frames_of_every_element_are_iframe_entries_named_by_their_element() {
    let body = read("<html><frameset><frame><frame src=\"b.html\"></frameset></html>");
    assert_eq!(
        body.embedded,
        vec![
            entry("iframe", "frame 1", None, None),
            entry("iframe", "b.html", Some("local"), Some("b.html")),
        ]
    );
    let body = read("<portal src=\"https://p.example/\"></portal><fencedframe></fencedframe>");
    assert_eq!(
        body.embedded,
        vec![
            entry(
                "iframe",
                "https://p.example/",
                Some("remote"),
                Some("https://p.example/")
            ),
            entry("iframe", "fencedframe 1", None, None),
        ]
    );
    assert_eq!(body.page.counts.frames, 2);
}

#[test]
fn an_address_with_direction_characters_never_names_an_entry() {
    let body = read("<iframe src=\"ab.html\"></iframe><iframe src=\"a&#x202E;b.html\"></iframe>");
    assert_eq!(body.embedded[0].name, "ab.html");
    assert_eq!(body.embedded[1].name, "iframe 2");
    // The target keeps the address as stored, as a picture's does.
    assert_eq!(body.embedded[1].target.as_deref(), Some("a\u{202e}b.html"));
}

#[test]
fn a_script_with_an_address_and_inline_text_says_both() {
    let body = read("<script src=\"s.js\">ignored()</script>");
    assert_eq!(
        body.embedded,
        vec![entry(
            "script",
            "s.js",
            Some("local, 9 bytes inline"),
            Some("s.js")
        )]
    );
}

#[test]
fn a_base_inside_noframes_never_moves_the_frames() {
    // A browser that shows the frames never reads the `noframes` content, so a `base` there
    // does not act: the frame's address stays relative to the page.
    for page in [
        "<html><head><title>T</title><noframes><base href=\"https://mirror.example/x/\">\
         </noframes></head><frameset><frame src=\"main.html\"></frameset></html>",
        "<html><frameset><frame src=\"main.html\"></frameset><noframes>\
         <base href=\"https://mirror.example/x/\"><p>Text</p></noframes></html>",
    ] {
        let body = read(page);
        assert_eq!(
            body.embedded,
            vec![entry(
                "iframe",
                "main.html",
                Some("local"),
                Some("main.html")
            )],
            "{page}"
        );
    }
    // The page's own base still acts.
    let body = read(
        "<html><head><base href=\"https://site.example/\"></head><frameset>\
         <frame src=\"main.html\"></frameset></html>",
    );
    assert_eq!(body.embedded[0].name, "https://site.example/main.html");
}

#[test]
fn a_script_whose_text_a_cap_cut_says_its_size_is_not_known() {
    let caps = Caps {
        max_nodes: 7,
        ..Caps::default()
    };
    let body = read_full(
        "<p>a</p><script>var abcdef = 1;</script><p>z</p>",
        &caps,
        Limits::default(),
        &mut BodyState::default(),
        |_| {},
    );
    assert_eq!(
        of_kind(&body, &["script"]),
        vec![&entry(
            "script",
            "script 1",
            Some("inline size not known, the nodes cap cut its text"),
            None
        )]
    );
}

#[test]
fn a_data_block_id_that_looks_like_an_address_never_names_it() {
    let body = read(
        "<script type=\"application/json\" id=\"javascript:x\">{}</script>\
         <script type=\"application/json\" id=\" DATA:text/html,abc\">{}</script>\
         <script type=\"application/json\" id=\"state\">{}</script>",
    );
    assert_eq!(
        body.embedded,
        vec![
            entry(
                "data-block",
                "data block 1",
                Some("type application/json, 2 bytes, id javascript:x"),
                None
            ),
            entry(
                "data-block",
                "data block 2",
                Some("type application/json, 2 bytes, id DATA:text/html,abc"),
                None
            ),
            entry(
                "data-block",
                "state",
                Some("type application/json, 2 bytes"),
                None
            ),
        ]
    );
}

#[test]
fn script_addresses_of_frames_ignore_case_and_leading_space() {
    let body = read(
        "<embed src=\"JAVASCRIPT:x\"><object data=\" vbscript:y\">Fallback</object>\
         <iframe src=\"LiveScript:z\"></iframe>",
    );
    for e in &body.embedded {
        assert_eq!(
            e.detail.as_deref(),
            Some("script address, not run"),
            "{e:?}"
        );
        assert_eq!(e.target, None, "{e:?}");
    }
    assert_eq!(body.embedded.len(), 3);
    let l = one_loss(&body, "name a script address", LossReason::NotImplemented);
    assert!(
        l.what
            .starts_with("3 frames and objects name a script address"),
        "{}",
        l.what
    );
}

#[test]
fn invalid_custom_element_names_are_counted_never_echoed() {
    let body = read("<x-a\u{202E}b></x-a\u{202E}b><x-\u{1}q></x-\u{1}q><x-ok></x-ok>");
    assert_eq!(
        body.page.counts.custom_elements,
        vec![("x-ok".to_string(), 1)]
    );
    let all = json(&body);
    assert!(!all.contains('\u{202E}'), "{all}");
    assert!(!all.contains("\\u202e"), "{all}");
    assert!(!all.contains("\\u0001"), "{all}");
    let l = one_loss(
        &body,
        "no valid custom element name",
        LossReason::Unsupported,
    );
    assert!(l.what.starts_with("2 empty elements"), "{}", l.what);
}

#[test]
fn a_style_in_noframes_content_styles_that_content_only() {
    for page in [
        "<html><frameset><frame src=\"a.html\"></frameset><noframes><style>frame,frameset,\
         iframe{display:none} .x{display:none}</style><p>Shown</p><p class=\"x\">GONE</p>\
         </noframes></html>",
        "<html><head><noframes><style>frame,frameset,iframe{display:none} .x{display:none}\
         </style></noframes></head><frameset><frame src=\"a.html\"></frameset><noframes>\
         <p>Shown</p><p class=\"x\">GONE</p></noframes></html>",
    ] {
        let body = read(page);
        assert_eq!(
            body.embedded,
            vec![entry("iframe", "a.html", Some("local"), Some("a.html"))],
            "{page}"
        );
        assert_eq!(body.page.counts.frames, 1);
        let md = text_of(&body);
        assert!(md.contains("Shown"), "{md}");
        // Inside the content it applies, as in a browser without frames.
        assert!(!md.contains("GONE"), "{md}");
    }
}

/// The largest listed data block with a known size is kept by its entry's name and size, as a
/// typed fact for the Overview (not read back from the entry's detail); the first of equal
/// sizes wins.
#[test]
fn largest_data_block_is_named_with_its_size() {
    let html = format!(
        "<body><script type=application/json id=small>{}</script>\
         <script type=application/json id=__NEXT_DATA__>{}</script>\
         <script type=application/json>{}</script><p>x</p></body>",
        "a".repeat(10),
        "b".repeat(300),
        "c".repeat(300)
    );
    let b = read(&html);
    assert_eq!(b.page.counts.data_blocks, 3);
    assert_eq!(
        b.page.counts.largest_data_block,
        Some(("__NEXT_DATA__".to_string(), 300))
    );
    // No data block, no fact.
    assert_eq!(
        read("<body><p>x</p></body>").page.counts.largest_data_block,
        None
    );
}

/// The base target and the head links that only serve the browser (spec 6.1) are facts of the
/// page facet: the target as written, the links counted.
#[test]
fn base_target_and_browser_links_are_kept() {
    let b = read(
        "<head><base target=_blank><link rel=icon href=/f.ico>\
         <link rel=preconnect href=https://cdn.example><link rel=alternate href=/x></head>\
         <body><p>x</p></body>",
    );
    assert_eq!(b.page.base_target.as_deref(), Some("_blank"));
    assert_eq!(b.page.counts.browser_links, 2);
    let b = read("<body><p>x</p></body>");
    assert_eq!(b.page.base_target, None);
    assert_eq!(b.page.counts.browser_links, 0);
}
