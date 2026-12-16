// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Formulas, inline SVG and media in the model (spec 12.3 to 12.5): a formula keeps its TeX
//! (else its characters as code, with a loss) and drops its fallback picture; an inline SVG
//! is an SVG asset with its drawn text after it, never holding a script; audio and video
//! are listed, their poster a picture, media the page carries an asset.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Block, Inline, LossReason, Severity, plain_text};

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

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    v
}

fn png_url(w: u32, h: u32) -> String {
    format!("data:image/png;base64,{}", b64(&png(w, h)))
}

/// A small MP4 file: an `ftyp` box with the `isom` brand.
fn mp4() -> Vec<u8> {
    let mut v = 24u32.to_be_bytes().to_vec();
    v.extend(b"ftypisom");
    v.extend(0u32.to_be_bytes());
    v.extend(b"isommp41");
    v
}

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

fn read_with(html: &str, caps: &Caps) -> Body {
    read_body(
        &input(html.as_bytes(), caps),
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_with(html, &Caps::default())
}

/// Everything the body gives an agent, as JSON.
fn json(b: &Body) -> String {
    [
        serde_json::to_string(&b.blocks).unwrap(),
        serde_json::to_string(&b.assets).unwrap(),
        serde_json::to_string(&b.page).unwrap(),
        serde_json::to_string(&b.embedded).unwrap(),
        serde_json::to_string(&b.losses).unwrap(),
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

fn blob_text(b: &Body, asset: &str) -> String {
    let blob = b.blobs.iter().find(|x| x.asset == asset).expect("blob");
    String::from_utf8(blob.bytes.clone()).unwrap()
}

/// The inlines of every paragraph, in order.
fn paragraph_inlines(b: &Body) -> Vec<Inline> {
    b.blocks
        .iter()
        .filter_map(|x| match x {
            Block::Paragraph { inlines, .. } => Some(inlines.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

const WIKI: &str = "<p>So <span class=\"mwe-math-element\"><span \
    class=\"mwe-math-mathml-inline mwe-math-mathml-a11y\" style=\"display: none;\"><math \
    alttext=\"{\\displaystyle a^{2}+b^{2}=c^{2}.}\"><semantics><mrow><msup><mi>a</mi><mn>2</mn>\
    </msup><mo>+</mo><msup><mi>b</mi><mn>2</mn></msup><mo>=</mo><msup><mi>c</mi><mn>2</mn>\
    </msup></mrow><annotation encoding=\"application/x-tex\">{\\displaystyle a^{2}+b^{2}=c^{2}.}\
    </annotation></semantics></math></span><img \
    src=\"https://wikimedia.org/api/rest_v1/media/math/render/svg/abc\" \
    class=\"mwe-math-fallback-image-inline\" aria-hidden=\"true\" \
    alt=\"{\\displaystyle a^{2}+b^{2}=c^{2}.}\"></span> holds.</p>";

#[test]
fn mediawiki_formula_keeps_latex_and_drops_the_fallback_picture() {
    let b = read(WIKI);
    let inl = paragraph_inlines(&b);
    assert!(
        inl.contains(&Inline::Math {
            latex: "a^{2}+b^{2}=c^{2}.".into()
        }),
        "{inl:?}"
    );
    assert_eq!(plain_text(&inl), "So a^{2}+b^{2}=c^{2}. holds.");
    assert!(b.page.pictures.is_empty(), "{:?}", b.page.pictures);
    assert!(b.embedded.is_empty(), "{:?}", b.embedded);
    assert!(b.assets.is_empty());
    assert!(losses_with(&b, "remote").is_empty(), "{:?}", b.losses);
    // The fallback picture is left out and counted (ruling of fix round 1); the formula itself
    // gives its TeX, so no other formula loss.
    let formula: Vec<_> = losses_with(&b, "formula");
    assert_eq!(formula.len(), 1, "{:?}", b.losses);
    assert!(
        formula[0].what.contains("fallback picture"),
        "{:?}",
        formula[0]
    );
}

#[test]
fn display_formula_is_a_math_block() {
    let b = read("<p>A</p><math display=\"block\" alttext=\"x^2\"><mi>x</mi></math><p>B</p>");
    assert!(
        b.blocks
            .iter()
            .any(|x| matches!(x, Block::Math { latex, source_kind, .. }
            if latex == "x^2" && source_kind == "mathml")),
        "{:?}",
        b.blocks
    );
}

#[test]
fn mathml_without_tex_is_a_code_span_with_a_loss() {
    let b = read(
        "<p>Sum <math><mi>x</mi><mo>+</mo><mi>y</mi></math></p>\
         <math display=\"block\"><mi>z</mi></math>",
    );
    let inl = paragraph_inlines(&b);
    assert!(
        inl.contains(&Inline::Code { text: "x+y".into() }),
        "{inl:?}"
    );
    assert!(inl.contains(&Inline::Code { text: "z".into() }), "{inl:?}");
    let l = one_loss(&b, "formulas", LossReason::NotImplemented);
    assert!(l.what.starts_with("2 formulas"), "{}", l.what);
}

#[test]
fn inline_svg_is_an_asset_with_its_text() {
    let b = read(
        "<p>Chart:</p><svg width=\"200\" height=\"100\"><title>Sales</title><desc>By year</desc>\
         <rect width=\"10\" height=\"20\"/><text x=\"1\">2023</text><text x=\"2\">2024</text>\
         </svg>",
    );
    assert_eq!(b.assets.len(), 1, "{:?}", b.assets);
    let a = &b.assets[0];
    assert_eq!(a.mime, "image/svg+xml");
    assert!(a.needs_vision);
    assert_eq!(a.alt.as_deref(), Some("Sales"));
    assert_eq!(a.caption.as_deref(), Some("By year"));
    let svg = blob_text(&b, &a.id);
    assert!(
        svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
        "{svg}"
    );
    assert!(
        svg.contains("<rect width=\"10\" height=\"20\"></rect>"),
        "{svg}"
    );
    assert_eq!(b.page.pictures.len(), 1);
    let note = &b.page.pictures[0];
    assert_eq!(note.kind, "svg");
    assert_eq!(note.width.as_deref(), Some("200"));
    // The media block, then the drawn text.
    let at = b
        .blocks
        .iter()
        .position(|x| matches!(x, Block::Media { asset, .. } if *asset == a.id))
        .expect("media block");
    match &b.blocks[at + 1] {
        Block::Paragraph { inlines, .. } => {
            assert_eq!(plain_text(inlines), "Text in the picture: 2023 2024");
        }
        x => panic!("{x:?}"),
    }
}

#[test]
fn svg_script_is_absent_from_the_asset() {
    let b = read(
        "<p><svg onload=\"TOKONLOAD()\"><script>TOKSCRIPT()</script><rect width=\"1\"/>\
         </svg></p>",
    );
    assert_eq!(b.assets.len(), 1);
    let svg = blob_text(&b, &b.assets[0].id);
    let all = json(&b);
    for t in ["TOKONLOAD", "TOKSCRIPT"] {
        assert!(!svg.contains(t), "{t} in {svg}");
        assert!(!all.contains(t), "{t} in {all}");
    }
    let l = one_loss(&b, "event handler", LossReason::NotImplemented);
    assert!(l.what.starts_with("2 "), "{}", l.what);
}

#[test]
fn svg_serializer_leaves_out_every_kind_of_script_and_outside_reference() {
    let b = read(
        "<p><svg id=\"pic\"><rect id=\"r\" width=\"1\"/>\
         <use href=\"#r\"/>\
         <use href=\"#elsewhere\"/>\
         <use xlink:href=\" JaVa&#9;script:TOKUSE()\"/>\
         <use href=\"https://evil.example/TOKEXT.svg#i\"/>\
         <a xlink:href=\"javascript:TOKAHREF()\"><text>go</text></a>\
         <animate attributeName=\"href\" to=\"javascript:TOKANIM()\"/>\
         <set attributeName=\"onclick\" to=\"TOKSET()\"/>\
         <style>rect { fill: url(javascript:TOKSTYLE) }</style>\
         <rect style=\"background: u\\72l(TOKESCAPE)\" width=\"2\"/>\
         <rect style=\"fill: url('vbscript:TOKSATTR')\" width=\"3\"/>\
         <rect id='x\" onclick=\"TOKQUOTE' width=\"4\"/>\
         <text>&lt;script&gt;TOKTEXT</text></svg></p>",
    );
    assert_eq!(b.assets.len(), 1, "{:?}", b.assets);
    let svg = blob_text(&b, &b.assets[0].id);
    for t in [
        "TOKUSE",
        "TOKEXT",
        "TOKAHREF",
        "TOKANIM",
        "TOKSET",
        "TOKSTYLE",
        "TOKESCAPE",
        "TOKSATTR",
    ] {
        assert!(!svg.contains(t), "{t} in {svg}");
    }
    // In-page references inside the picture stay; others are left out.
    assert!(svg.contains("<use href=\"#r\"></use>"), "{svg}");
    assert!(!svg.contains("#elsewhere"), "{svg}");
    // Values and text are escaped: no attribute or element comes from them.
    assert!(!svg.contains("\" onclick=\""), "{svg}");
    // A value with a quote is not written at all (fix round 2: no quoted string survives).
    assert!(!svg.contains("TOKQUOTE"), "{svg}");
    assert!(!svg.contains("<script>"), "{svg}");
    assert!(svg.contains("&lt;script&gt;TOKTEXT"), "{svg}");
    // The script link is dropped (its text stays) and nowhere in the output.
    let all = json(&b);
    for t in [
        "TOKUSE", "TOKAHREF", "TOKANIM", "TOKSET", "TOKSTYLE", "TOKSATTR",
    ] {
        assert!(!all.contains(t), "{t} in {all}");
    }
    // The external reference is listed as a remote address.
    assert!(
        b.embedded.iter().any(|e| e.kind == "remote-resource"
            && e.target.as_deref() == Some("https://evil.example/TOKEXT.svg#i")),
        "{:?}",
        b.embedded
    );
    // use, a, animate, set, style element, two style attributes.
    let l = one_loss(&b, "event handler", LossReason::NotImplemented);
    assert!(l.what.starts_with("7 "), "{}", l.what);
    let l = one_loss(&b, "outside the picture", LossReason::NotImplemented);
    assert!(l.what.starts_with("1 "), "{}", l.what);
}

#[test]
fn inline_svg_and_poster_get_the_facts_of_a_picture() {
    // Decorative by aria-hidden: an asset that needs no vision, its reason noted.
    let b = read("<p>A <svg aria-hidden=\"true\"><rect width=\"1\"/></svg> b</p>");
    assert!(!b.assets[0].needs_vision);
    assert_eq!(b.page.pictures[0].decorative, ["aria-hidden"]);
    let b = read("<p>A <svg role=\"presentation\"><rect width=\"1\"/></svg> b</p>");
    assert_eq!(b.page.pictures[0].decorative, ["role"]);
    // In a figure: the figure's caption.
    let b = read(
        "<figure><svg><title>T</title><rect width=\"1\"/></svg>\
         <figcaption>Figure one</figcaption></figure>",
    );
    assert_eq!(b.assets[0].caption.as_deref(), Some("Figure one"));
    assert_eq!(b.assets[0].alt.as_deref(), Some("T"));
    // A poster stored in the page: an asset with the video's title as its alt text.
    let b = read(&format!(
        "<video src=\"https://v.example/a.mp4\" poster=\"{}\" title=\"Clip\" width=\"640\" \
         height=\"360\"></video>",
        png_url(16, 16)
    ));
    let pic = b
        .assets
        .iter()
        .find(|a| a.mime == "image/png")
        .expect("poster");
    assert_eq!(pic.alt.as_deref(), Some("Clip"));
    assert!(pic.needs_vision);
    assert_eq!(b.page.pictures[0].width.as_deref(), Some("640"));
}

#[test]
fn svg_image_and_object_data_are_pictures() {
    // An svg that draws only one raster image is that picture.
    let b = read(&format!(
        "<p><svg aria-label=\"Logo\"><image href=\"{}\"/></svg></p>",
        png_url(16, 16)
    ));
    assert_eq!(b.assets.len(), 1, "{:?}", b.assets);
    assert_eq!(b.assets[0].mime, "image/png");
    assert_eq!(b.assets[0].alt.as_deref(), Some("Logo"));
    // A drawing with a remote image: the drawing an asset, the image listed as remote.
    let b =
        read("<p><svg><rect width=\"1\"/><image href=\"https://img.example/p.png\"/></svg></p>");
    assert_eq!(b.assets.len(), 1);
    assert!(
        b.embedded
            .iter()
            .any(|e| e.target.as_deref() == Some("https://img.example/p.png"))
    );
    // An object of an image type is a picture; one of a script address keeps its text.
    let b = read(&format!(
        "<p><object type=\"image/png\" data=\"{}\">A chart</object></p>",
        png_url(16, 16)
    ));
    assert_eq!(b.assets.len(), 1);
    assert_eq!(b.assets[0].alt.as_deref(), Some("A chart"));
    let b =
        read("<p><object type=\"image/png\" data=\"javascript:TOKOBJ()\">The chart</object></p>");
    assert!(b.assets.is_empty());
    assert!(plain_text(&paragraph_inlines(&b)).contains("The chart"));
    assert!(!json(&b).contains("TOKOBJ"));
    // An object of another type: its fallback content is read.
    let b = read("<p><object type=\"application/pdf\" data=\"a.pdf\">See the report</object></p>");
    assert!(plain_text(&paragraph_inlines(&b)).contains("See the report"));
}

#[test]
fn links_into_svg_and_math_land() {
    let b = read(
        "<h1>T</h1><p><svg><g id=\"s\"><rect width=\"1\"/></g></svg> and \
         <math id=\"m\" alttext=\"x^2\"><mi>x</mi></math></p>\
         <p><a href=\"#s\">to svg</a> <a href=\"#m\">to math</a></p>",
    );
    assert!(
        losses_with(&b, "in-page links point at").is_empty(),
        "{:?}",
        b.losses
    );
    let anchors = serde_json::to_string(&b.blocks).unwrap();
    assert!(
        anchors.contains("id:s") && anchors.contains("id:m"),
        "{anchors}"
    );
}

#[test]
fn svg_link_lands_as_a_link_and_a_script_link_is_dropped() {
    let b = read(
        "<p><svg><a href=\"https://example.com/x\"><text>More</text></a>\
         <a href=\"javascript:TOKLINK()\"><text>Run</text></a></svg></p>",
    );
    let all = json(&b);
    assert!(!all.contains("TOKLINK"), "{all}");
    assert!(
        b.page
            .link_list
            .iter()
            .any(|l| l.target == "https://example.com/x"),
        "{:?}",
        b.page.link_list
    );
    let text = b
        .blocks
        .iter()
        .find_map(|x| match x {
            Block::Paragraph { inlines, .. } if plain_text(inlines).starts_with("Text in") => {
                Some(inlines.clone())
            }
            _ => None,
        })
        .expect("drawn text");
    assert_eq!(plain_text(&text), "Text in the picture: More Run");
    assert!(text.iter().any(|i| matches!(i, Inline::Link { .. })));
    one_loss(&b, "event handler", LossReason::NotImplemented);
}

#[test]
fn svg_over_the_page_total_keeps_its_text_with_a_loss_both_ways() {
    let page = "<p><svg><title>Pic</title><rect width=\"1\"/><text>Word</text></svg></p>";
    let size = {
        let b = read(page);
        b.blobs[0].bytes.len()
    };
    let at = |max: usize| {
        read_with(
            page,
            &Caps {
                max_svg_bytes: max,
                ..Caps::default()
            },
        )
    };
    let fits = at(size);
    assert_eq!(fits.assets.len(), 1);
    assert!(losses_with(&fits, "SVG bytes").is_empty());
    let over = at(size - 1);
    assert!(over.assets.is_empty());
    let all = plain_text(&paragraph_inlines(&over));
    assert!(
        all.contains("Pic") && all.contains("Text in the picture: Word"),
        "{all}"
    );
    let l = one_loss(&over, "SVG bytes", LossReason::Limit);
    assert!(l.what.starts_with("1 "), "{}", l.what);
}

#[test]
fn video_is_listed_and_its_poster_is_a_picture() {
    let b = read(&format!(
        "<p>Watch:</p><video src=\"https://v.example/clip.mp4\" \
         poster=\"https://v.example/still.jpg\"><source src=\"data:video/mp4;base64,{}\">\
         <track src=\"subs.vtt\">Your browser cannot play this.</video>\
         <audio src=\"blob:https://a.example/1\"></audio>",
        b64(&mp4())
    ));
    // The media file the page carries is an asset that needs vision.
    let media: Vec<_> = b.assets.iter().filter(|a| a.mime == "video/mp4").collect();
    assert_eq!(media.len(), 1, "{:?}", b.assets);
    assert!(media[0].needs_vision);
    // Each address listed under its element.
    let listed: Vec<_> = b.embedded.iter().filter(|e| e.name == "video 1").collect();
    assert_eq!(listed.len(), 3, "{:?}", b.embedded);
    assert!(listed.iter().all(|e| e.kind == "video"));
    assert_eq!(
        listed[0].target.as_deref(),
        Some("https://v.example/clip.mp4")
    );
    assert_eq!(listed[0].detail.as_deref(), Some("src, remote"));
    assert_eq!(
        listed[1].detail.as_deref(),
        Some(format!("source, asset {}", media[0].id).as_str())
    );
    assert_eq!(listed[2].target.as_deref(), Some("subs.vtt"));
    assert_eq!(listed[2].detail.as_deref(), Some("track, local"));
    // The poster is a remote picture.
    assert_eq!(b.page.pictures.len(), 1);
    assert_eq!(b.page.pictures[0].target, "https://v.example/still.jpg");
    // The fallback is not read; one loss for the media.
    assert!(!plain_text(&paragraph_inlines(&b)).contains("cannot play"));
    let l = one_loss(&b, "video and", LossReason::NotImplemented);
    assert_eq!(
        l.what,
        "the page has 1 video and 1 audio elements; they are listed, not played; 1 media \
         address cannot be used (blob:, script and other schemes) and is not listed; \
         their fallback content, which a browser shows only when it cannot play them, is not \
         read"
    );
}

#[test]
fn the_media_loss_names_only_the_kinds_the_page_has() {
    let what = |html: &str| -> String {
        let b = read(html);
        one_loss(&b, "the page has", LossReason::NotImplemented)
            .what
            .clone()
    };
    assert!(
        what("<video src=\"https://v.example/a.mp4\"></video>")
            .starts_with("the page has 1 video element; it is listed, not played"),
    );
    assert!(
        what("<audio src=\"https://v.example/a.mp3\"></audio><audio src=\"https://v.example/b.mp3\"></audio>")
            .starts_with("the page has 2 audio elements; they are listed, not played"),
    );
}

#[test]
fn svg_that_draws_nothing_the_page_holds_is_no_asset() {
    // An icon of a sprite sheet: its only shape is elsewhere in the page.
    let b = read(
        "<svg style=\"display:none\"><symbol id=\"icon-search\"><path d=\"M0 0\"/></symbol>\
         </svg><p>Find <svg aria-label=\"Search\"><use href=\"#icon-search\"/></svg> here</p>",
    );
    assert!(b.assets.is_empty(), "{:?}", b.assets);
    assert!(b.page.pictures.is_empty());
    assert_eq!(plain_text(&paragraph_inlines(&b)), "Find Search here");
    let l = one_loss(&b, "nothing the page holds", LossReason::NotImplemented);
    assert!(l.what.starts_with("1 "), "{}", l.what);
    one_loss(&b, "outside the picture", LossReason::NotImplemented);
    // An empty svg (a chart a script fills) too; a use of a shape inside it draws.
    let b = read("<p><svg width=\"100\"></svg></p>");
    assert!(b.assets.is_empty());
    one_loss(&b, "nothing the page holds", LossReason::NotImplemented);
    let b = read("<p><svg><defs><circle id=\"c\" r=\"1\"/></defs><use href=\"#c\"/></svg></p>");
    assert_eq!(b.assets.len(), 1);
    assert!(losses_with(&b, "nothing the page holds").is_empty());
}

#[test]
fn media_names_count_on_across_bodies() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let page = b"<video src=\"https://v.example/a.mp4\"></video>";
    let first = read_body(&input(page, &caps), &mut state, &budget);
    let second = read_body(&input(page, &caps), &mut state, &budget);
    assert_eq!(first.embedded[0].name, "video 1");
    assert_eq!(second.embedded[0].name, "video 2");
}

#[test]
fn a_script_address_is_found_behind_controls_and_case_only() {
    // Tab and newline inside the scheme and spaces before it do not hide a script address;
    // a character no scheme holds ends the look (no scheme, so the address is kept).
    let b = read(
        "<p><svg><rect width=\"1\"/><a href=\" &#10;jav&#9;aScript:TOKA()\"><text>u</text></a>\
         <a href=\"java script:x\"><text>t</text></a></svg></p>",
    );
    let svg = blob_text(&b, &b.assets[0].id);
    assert!(!svg.contains("TOKA"), "{svg}");
    assert!(!json(&b).contains("TOKA"));
    // The address with a space is no script address: a link in the drawn text.
    assert!(
        paragraph_inlines(&b)
            .iter()
            .any(|i| matches!(i, Inline::Link { inlines, .. } if plain_text(inlines) == "t")),
        "{:?}",
        b.blocks
    );
}

#[test]
fn a_picture_after_the_paragraph_of_a_formula_is_no_fallback() {
    // The formula's parent is a paragraph, not a wrapper: the picture after it is a picture.
    let b = read(
        "<p>We use <math alttext=\"x^2\"><msup><mi>x</mi><mn>2</mn></msup></math> here.</p>\
         <img src=\"https://p.example/plot.png\" alt=\"x^2\"><p>end</p>",
    );
    assert_eq!(b.page.pictures.len(), 1, "{:?}", b.page.pictures);
    assert_eq!(b.page.pictures[0].target, "https://p.example/plot.png");
    // A wrapper that holds only the formula: the picture after it is the fallback.
    let b = read(
        "<p>We use <span><math alttext=\"x^2\"><mi>x</mi></math></span>\
         <img src=\"https://p.example/f.png\" alt=\"x^2\"> here.</p>",
    );
    assert!(b.page.pictures.is_empty(), "{:?}", b.page.pictures);
    // A wrapper with other text is no wrapper.
    let b = read(
        "<p><span>We use <math alttext=\"x^2\"><mi>x</mi></math></span>\
         <img src=\"https://p.example/f.png\" alt=\"x^2\"> here.</p>",
    );
    assert_eq!(b.page.pictures.len(), 1, "{:?}", b.page.pictures);
}

#[test]
fn a_fallback_picture_right_after_the_formula_is_dropped_and_counted() {
    let b = read(
        "<p>So <math alttext=\"y^2\"><mi>y</mi></math><img src=\"https://p.example/y.png\" \
         alt=\"y^2\"> holds.</p>",
    );
    assert!(b.page.pictures.is_empty(), "{:?}", b.page.pictures);
    assert_eq!(plain_text(&paragraph_inlines(&b)), "So y^2 holds.");
    counted_loss(&b, "fallback picture", 1);
}

fn counted_loss(b: &Body, word: &str, n: u32) {
    let l = one_loss(b, word, LossReason::NotImplemented);
    assert!(l.what.starts_with(&format!("{n} ")), "{}", l.what);
}

#[test]
fn altimg_is_the_fallback_with_tex_and_a_picture_without() {
    let b = read(
        "<p>A <math altimg=\"https://p.example/q.png\"><mi>q</mi></math> and \
         <math altimg=\"https://p.example/y.png\" alttext=\"y^2\"><mi>y</mi></math></p>",
    );
    // Without TeX: the code span, then the picture.
    let inl = paragraph_inlines(&b);
    let code = inl
        .iter()
        .position(|i| *i == Inline::Code { text: "q".into() })
        .expect("code span");
    assert!(
        matches!(&inl[code + 1], Inline::Image { target, .. } if target == "https://p.example/q.png"),
        "{inl:?}"
    );
    assert_eq!(b.page.pictures.len(), 1, "{:?}", b.page.pictures);
    // With TeX: dropped and counted.
    assert!(inl.contains(&Inline::Math {
        latex: "y^2".into()
    }));
    counted_loss(&b, "fallback picture", 1);
}

#[test]
fn links_inside_a_formula_are_counted() {
    let b = read(
        "<p>A <math><mtext><a href=\"https://l.example/\">linked</a></mtext></math> B \
         <math href=\"https://l2.example/\"><mi>z</mi></math></p>",
    );
    counted_loss(&b, "links inside formulas", 2);
}

/// The drawn text of the only svg, after its prefix.
fn drawn_text(b: &Body) -> String {
    b.blocks
        .iter()
        .find_map(|x| match x {
            Block::Paragraph { inlines, .. } => plain_text(inlines)
                .strip_prefix("Text in the picture: ")
                .map(str::to_owned),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn text_that_is_not_drawn_is_not_text_in_the_picture() {
    let b = read(
        "<p><svg><defs><text>HIDDENDEFS</text></defs><clipPath id=\"c\"><text>CLIPTEXT</text>\
         </clipPath><rect width=\"1\"/><text display=\"none\">DISPNONE</text>\
         <g visibility=\"hidden\"><text>VISHIDDEN</text></g><text>VISIBLE</text></svg></p>",
    );
    assert_eq!(drawn_text(&b), "VISIBLE");
    // The other way: shown text in a group and with display inline is drawn text.
    let b = read(
        "<p><svg><g><text display=\"inline\">ONE</text></g><text visibility=\"visible\">TWO</text>\
         </svg></p>",
    );
    assert_eq!(drawn_text(&b), "ONE TWO");
}

#[test]
fn an_svg_of_only_raster_images_is_no_asset_and_a_cut_image_is_a_picture() {
    let b = read(
        "<p><svg><image href=\"https://img.example/a.png\"/><image href=\"https://img.example/b.png\"/>\
         </svg></p>",
    );
    assert!(b.assets.is_empty(), "{:?}", b.assets);
    assert_eq!(b.page.pictures.len(), 2, "{:?}", b.page.pictures);
    counted_loss(&b, "nothing the page holds", 1);
    // A data image over the cap: a picture with its cut, beside the drawing.
    let caps = Caps {
        max_data_url_bytes: 1000,
        ..Caps::default()
    };
    let b = read_with(
        &format!(
            "<p><svg><rect width=\"1\"/><image href=\"data:image/png;base64,{}\"/></svg></p>",
            "A".repeat(5000)
        ),
        &caps,
    );
    assert_eq!(b.assets.len(), 1);
    assert!(!blob_text(&b, &b.assets[0].id).contains("<image"));
    assert!(
        b.page
            .pictures
            .iter()
            .any(|p| p.target.starts_with("data:image/png")),
        "{:?}",
        b.page.pictures
    );
}

#[test]
fn an_image_in_a_pattern_is_a_picture_of_its_own() {
    let b = read(
        "<p><svg><defs><pattern id=\"p\"><image href=\"https://img.example/tile.png\"/></pattern>\
         </defs><rect fill=\"url(#p)\" width=\"1\"/></svg></p>",
    );
    assert!(
        b.page
            .pictures
            .iter()
            .any(|p| p.target == "https://img.example/tile.png"),
        "{:?}",
        b.page.pictures
    );
}

#[test]
fn a_link_to_an_id_in_the_same_svg_lands() {
    let b = read(
        "<h1>T</h1><p><svg><a href=\"#r\"><rect id=\"r\" width=\"1\"/><text>go</text></a></svg></p>",
    );
    assert!(losses_with(&b, "do not exist").is_empty(), "{:?}", b.losses);
    let blocks = serde_json::to_string(&b.blocks).unwrap();
    assert!(blocks.contains("id:r"), "{blocks}");
    assert!(
        paragraph_inlines(&b)
            .iter()
            .any(|i| matches!(i, Inline::Link { inlines, .. } if plain_text(inlines) == "go")),
        "{:?}",
        b.blocks
    );
}

#[test]
fn a_drawing_of_only_defs_is_empty_and_source_namespaces_are_not_written() {
    let b = read("<p><svg><defs><circle id=\"c\" r=\"1\"/></defs></svg></p>");
    assert!(b.assets.is_empty(), "{:?}", b.assets);
    counted_loss(&b, "nothing the page holds", 1);
    let b = read("<p><svg xmlns=\"evil\"><rect width=\"1\" xmlns:x=\"evil2\"/></svg></p>");
    let svg = blob_text(&b, &b.assets[0].id);
    assert!(!svg.contains("evil"), "{svg}");
    // The file writes its own namespaces: the page's are no loss.
    assert!(
        losses_with(&b, "may look different").is_empty(),
        "{:?}",
        b.losses
    );
}

#[test]
fn a_caption_track_the_page_carries_needs_no_vision() {
    let vtt = b"WEBVTT\n\n00:00.000 --> 00:01.000\nHi\n";
    let b = read(&format!(
        "<video src=\"a.mp4\"><track src=\"data:text/vtt;base64,{}\"></video>",
        b64(vtt)
    ));
    let a = b
        .assets
        .iter()
        .find(|a| a.mime == "text/vtt")
        .expect("track");
    assert!(!a.needs_vision);
}

#[test]
fn an_object_that_gives_no_picture_reads_its_fallback_in_place() {
    let b = read(
        "<p><object type=\"image/png\" data=\"javascript:TOKOBJ()\">The <a \
         href=\"https://l.example/chart\">chart</a></object></p>",
    );
    assert!(b.assets.is_empty());
    assert!(
        paragraph_inlines(&b)
            .iter()
            .any(|i| matches!(i, Inline::Link { .. })),
        "{:?}",
        b.blocks
    );
    assert!(!json(&b).contains("TOKOBJ"));
    // An object that is a picture: links and pictures in its fallback are counted.
    let b = read(&format!(
        "<p><object type=\"image/png\" data=\"{}\">The <a href=\"https://l.example/c\">chart</a>\
         <img src=\"https://l.example/c.png\"></object></p>",
        png_url(4, 4)
    ));
    assert_eq!(b.assets.len(), 1);
    counted_loss(&b, "fallback of object", 2);
}
