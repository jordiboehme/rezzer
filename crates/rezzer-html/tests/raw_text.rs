// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A script's text and raw text (markup a browser never shows) reach no output on any path:
//! the walk, formulas, descriptions, alt text, SVG captions and files, hidden part names and
//! losses, at default caps and under low depth, node, piece and work caps.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Completeness, Confidence, Detection, Document, FormatId, SourceInfo};
use rezzer_render::{RenderOptions, render};

fn read(html: &str, caps: &Caps, xhtml: bool, chrome: Chrome) -> Body {
    let input = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: xhtml.then_some("application/xhtml+xml"),
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome,
        extract_assets: true,
        caps,
    };
    read_body(
        &input,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn markdown(b: &Body) -> String {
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
    d.body = b.blocks.clone();
    let opts = RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    };
    render(&d, Completeness::Complete, &opts)
}

/// Everything the body gives an agent: its debug form, the JSON of each part, the Markdown
/// and the bytes of every asset. With `textarea_values` false the value of each `textarea`
/// field is left out: a textarea's own text is shown in its box and is its value (spec 10.1),
/// so in HTML its raw text is that value. The text of the elements an XHTML textarea holds is
/// never its value: XHTML pages are scanned with the values kept.
fn all_of(b: &Body, textarea_values: bool) -> String {
    let mut b = b.clone();
    if !textarea_values {
        for f in &mut b.fields {
            if f.flags.iter().any(|x| x == "multiline") {
                f.value = None;
            }
        }
    }
    let b = &b;
    let mut s = format!(
        "{b:?}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        serde_json::to_string(&b.blocks).unwrap(),
        serde_json::to_string(&b.assets).unwrap(),
        serde_json::to_string(&b.page).unwrap(),
        serde_json::to_string(&b.embedded).unwrap(),
        serde_json::to_string(&b.losses).unwrap(),
        serde_json::to_string(&b.fields).unwrap(),
        markdown(b)
    );
    for blob in &b.blobs {
        s.push_str(&String::from_utf8_lossy(&blob.bytes));
    }
    s
}

/// The cap settings each page is read under: depth caps, node caps, piece sizes and work
/// per byte.
fn settings() -> Vec<(String, Caps)> {
    let mut out = vec![("default".to_string(), Caps::default())];
    for d in [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 20, 32, 256,
    ] {
        out.push((
            format!("depth {d}"),
            Caps {
                max_depth: d,
                ..Caps::default()
            },
        ));
    }
    for n in 3..60usize {
        out.push((
            format!("nodes {n}"),
            Caps {
                max_nodes: n,
                ..Caps::default()
            },
        ));
    }
    for c in [1usize, 2, 3, 5, 7, 16] {
        out.push((
            format!("chunk {c}"),
            Caps {
                chunk_bytes: c,
                ..Caps::default()
            },
        ));
    }
    for w in [0u64, 1, 2] {
        out.push((
            format!("work {w}"),
            Caps {
                max_work_per_byte: w,
                ..Caps::default()
            },
        ));
    }
    out
}

#[test]
fn script_text_and_raw_text_reach_no_output() {
    let fs = |inner: &str| {
        format!(
            "<html><frameset><frame src=\"a.html\"></frameset><noframes><p>Outer</p>{inner}\
             </noframes></html>"
        )
    };
    let x = |body: &str| {
        format!(
            "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head>\
             <title>T</title></head><body>{body}</body></html>"
        )
    };
    let cases: Vec<(&str, String, bool)> = vec![
        ("nested2", fs("<noframes><b>RAWTAG</b> &amp;amp; <script>TOKS</script></noframes>"), false),
        ("nested3", "<html><frameset><frame src=\"a.html\"></frameset><noframes><p>Outer</p><noframes><noframes><b>RAWTAG</b><script>TOKS</script></noframes></noframes></noframes></html>".into(), false),
        ("nested-head", "<html><head><noframes><p>H</p><noframes><script>TOKS</script><b>RAWTAG</b></noframes></noframes></head><frameset><frame src=\"a.html\"></frameset></html>".into(), false),
        ("nested-deepwrap", fs(&format!("{}<noframes><script>TOKS</script><b>RAWTAG</b></noframes>{}", "<div><span>".repeat(9), "</span></div>".repeat(9))), false),
        ("normal-noframes", "<p>A</p><noframes><script>TOKS</script><b>RAWTAG</b></noframes><p>B</p>".into(), false),
        ("normal-noframes-deep", format!("{}<noframes><script>TOKS</script><b>RAWTAG</b></noframes>{}", "<div>".repeat(12), "</div>".repeat(12)), false),
        ("noembed", "<p>A</p><noembed><script>TOKS</script><b>RAWTAG</b></noembed><p>B</p>".into(), false),
        ("noembed-in-nf", fs("<noembed><script>TOKS</script><b>RAWTAG</b></noembed>"), false),
        ("noscript", "<p>A</p><noscript><script>TOKS</script><p>NS</p></noscript><head><noscript><script>TOKS2</script></noscript>".into(), false),
        ("iframe-raw", format!("<p>A</p>{}<iframe><script>TOKS</script><b>RAWTAG</b></iframe>{}", "<div>".repeat(6), "</div>".repeat(6)), false),
        ("iframe-in-nf", fs("<iframe><script>TOKS</script><b>RAWTAG</b></iframe>"), false),
        ("textarea", format!("{}<textarea><script>TOKS</script><b>RAWTAG</b></textarea>{}", "<div>".repeat(6), "</div>".repeat(6)), false),
        ("title-body", format!("{}<title><script>TOKS</script><b>RAWTAG</b></title>{}", "<div>".repeat(6), "</div>".repeat(6)), false),
        ("title-in-nf", fs("<title><script>TOKS</script><b>RAWTAG</b></title>"), false),
        ("style-string", "<p>A</p><style>p::after{content:\"</style><script>TOKS</script>\"}</style><p>B</p>".into(), false),
        ("style-string-nf", fs("<style>p::after{content:\"</style><script>TOKS</script>\"}</style>"), false),
        ("script-in-script-comment", "<script><!--<script>TOKS</script>TOKS2</script><p>B</p>".into(), false),
        ("xhtml-nf-script", "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>T</title></head><frameset><frame src=\"a.html\"/><noframes><body><p>XO</p><script>TOKS</script><noframes><script>TOKS2</script><p>XI</p></noframes></body></noframes></frameset></html>".into(), true),
        ("xhtml-normal-nf", "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>A</p><noframes><script>TOKS</script></noframes><noembed><script>TOKS2</script></noembed></body></html>".into(), true),
        ("xhtml-broken-nf", "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><frameset><frame src=\"a.html\"><noframes><p>XO</p><noframes><script>TOKS</script><b>RAWTAG</b></noframes></noframes></frameset></html>".into(), true),
        ("desc-noframes", "<table aria-describedby=\"d\"><tr><td>x</td><td>y</td></tr><tr><td>1</td><td>2</td></tr></table><noframes id=\"d\"><script>TOKS</script><b>RAWTAG</b></noframes>".into(), false),
        ("desc-noembed", "<table aria-describedby=\"d\"><tr><td>x</td><td>y</td></tr><tr><td>1</td><td>2</td></tr></table><noembed id=\"d\"><script>TOKS</script><b>RAWTAG</b></noembed>".into(), false),
        ("desc-iframe", "<table aria-describedby=\"d\"><tr><td>x</td><td>y</td></tr><tr><td>1</td><td>2</td></tr></table><iframe id=\"d\"><script>TOKS</script><b>RAWTAG</b></iframe>".into(), false),
        ("desc-nested-nf", fs("<table aria-describedby=\"d\"><tr><td>x</td><td>y</td></tr><tr><td>1</td><td>2</td></tr></table><noframes id=\"d\"><script>TOKS</script><b>RAWTAG</b></noframes>"), false),
        // The label target is shown and holds the raw text: its text goes through the guard.
        ("label-noembed", "<nav aria-labelledby=\"l\"><a href=\"/a\">A</a></nav><h2 id=\"l\">Nav <noembed><script>TOKS</script><b>RAWTAG</b></noembed><iframe><script>TOKS</script></iframe></h2><main><p>M</p></main>".into(), false),
        ("hidden-svg-script", "<p>A</p><div hidden><svg><script>TOKS</script></svg></div>".into(), false),
        ("hidden-svg-style", "<p>A</p><div hidden><svg><style>p{}TOKS</style></svg></div>".into(), false),
        ("css-hidden-svg-script", "<style>.h{display:none}</style><p>A</p><div class=\"h\">x<svg><script>var t='TOKS'</script></svg></div>".into(), false),
        ("nav-hidden-svg-script", "<nav aria-labelledby=\"l\"><a href=\"/a\">A</a></nav><span id=\"l\" hidden>Nav <svg><script>TOKS</script></svg></span><main><p>M</p></main>".into(), false),
        ("textarea-el", x("<p>A <textarea><b>TOKS</b></textarea></p>"), true),
        ("iframe-el", x("<p>A <iframe><p>TOKS</p></iframe></p>"), true),
        ("desc-el", x("<table aria-describedby=\"d\"><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table><p id=\"d\">D <textarea><i>TOKS</i></textarea></p>"), true),
        ("svg-text-iframe-el", x("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"><text>t<h:iframe xmlns:h=\"http://www.w3.org/1999/xhtml\"><h:b>TOKS</h:b></h:iframe></text><rect width=\"5\" height=\"5\"/></svg>"), true),
        ("svg-text-textarea-el", x("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"><text>t<h:textarea xmlns:h=\"http://www.w3.org/1999/xhtml\"><h:b>TOKS</h:b></h:textarea></text><rect width=\"5\" height=\"5\"/></svg>"), true),
        ("svg-title-textarea-el", x("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"><title>T <h:textarea xmlns:h=\"http://www.w3.org/1999/xhtml\"><h:b>TOKS</h:b></h:textarea></title><rect width=\"5\" height=\"5\"/></svg>"), true),
        ("svg-text-html-iframe", "<p>A</p><svg width=\"9\" height=\"9\"><text>t<iframe>TOKS</iframe></text><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("hidden-iframe-el", x("<p>A</p><div hidden=\"\"><iframe><b>TOKS</b></iframe></div>"), true),
        ("hidden-textarea-el", x("<p>A</p><div hidden=\"\"><textarea><b>TOKS</b></textarea></div>"), true),
        ("hidden-script-el", x("<p>A</p><div hidden=\"\"><script><b>TOKS</b></script></div>"), true),
        ("objalt-noembed", "<object data=\"x.png\" type=\"image/png\"><noembed><script>TOKS</script><b>RAWTAG</b></noembed></object>".into(), false),
        ("objalt-iframe", "<object data=\"x.png\" type=\"image/png\"><iframe><script>TOKS</script><b>RAWTAG</b></iframe></object>".into(), false),
        ("svgtitle-noembed", "<p>A</p><svg width=\"10\" height=\"10\"><title><noembed><script>TOKS</script><b>RAWTAG</b></noembed></title><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("hidden-iframe", "<p>A</p><div hidden><iframe><script>TOKS</script><b>RAWTAG</b></iframe></div>".into(), false),
        ("css-hidden-iframe", "<style>.h{display:none}</style><p>A</p><div class=\"h\"><iframe>&lt;script>TOKS</iframe></div>".into(), false),
        ("hidden-textarea", "<p>A</p><div hidden><textarea><script>TOKS</script></textarea></div>".into(), false),
        ("hidden-title", "<p>A</p><div hidden><title><script>TOKS</script></title></div>".into(), false),
        ("nested2-d1", fs("<noframes><script>TOKS</script></noframes>"), false),
        ("svg-fo-noembed", "<p>A</p><svg width=\"10\" height=\"10\"><foreignObject><noembed><script>TOKS</script><b>RAWTAG</b></noembed></foreignObject><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("svg-fo-iframe", "<p>A</p><svg width=\"10\" height=\"10\"><foreignObject><iframe><script>TOKS</script><b>RAWTAG</b></iframe></foreignObject><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("svg-fo-nf-frameset", fs("<svg width=\"10\" height=\"10\"><foreignObject><noframes><script>TOKS</script><b>RAWTAG</b></noframes></foreignObject><rect width=\"5\" height=\"5\"/></svg>"), false),
        ("svg-desc-noembed", "<p>A</p><svg width=\"10\" height=\"10\"><desc><noembed><script>TOKS</script><b>RAWTAG</b></noembed></desc><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("math-noembed", "<p>A <math><mtext><noembed><script>TOKS</script><b>RAWTAG</b></noembed></mtext></math></p>".into(), false),
        ("math-iframe", "<p>A <math><mtext><iframe><script>TOKS</script><b>RAWTAG</b></iframe></mtext></math></p>".into(), false),
        ("math-nf-frameset", fs("<p>A <math><mtext><noframes><script>TOKS</script><b>RAWTAG</b></noframes></mtext></math></p>"), false),
        ("math-annot-noembed", "<p>A <math><semantics><mi>x</mi><annotation-xml encoding=\"text/html\"><noembed><script>TOKS</script></noembed></annotation-xml></semantics></math></p>".into(), false),
        ("math-script", "<p>A <math><mtext><script>TOKS</script></mtext></math></p>".into(), false),
        ("math-style", "<p>A <math><mi><style>p{}TOKS</style>x</mi></math></p>".into(), false),
        ("math-template", "<p>A <math><mtext><template>TOKS</template></mtext></math></p>".into(), false),
        ("math-textarea", "<p>A <math><mtext><textarea>TOKS</textarea></mtext></math></p>".into(), false),
        ("math-handler", "<p>A <math><mtext><b onclick=\"TOKS\">x</b></mtext></math></p>".into(), false),
        ("svg-desc-script", "<p>A</p><svg width=\"10\" height=\"10\"><desc><script>TOKS</script>d</desc><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("svg-title-script", "<p>A</p><svg width=\"10\" height=\"10\"><title><script>TOKS</script>t</title><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("svg-fo-script", "<p>A</p><svg width=\"10\" height=\"10\"><foreignObject><script>TOKS</script><p>fo</p></foreignObject><rect width=\"5\" height=\"5\"/></svg>".into(), false),
        ("svg-title-iframe", "<p>A</p><svg width=\"10\" height=\"10\"><title><iframe>&lt;script>TOKS</iframe>t</title><rect width=\"5\" height=\"5\"/></svg>".into(), false),
    ];
    let settings = settings();
    let mut leaks = Vec::new();
    for (label, page, xhtml) in &cases {
        for chrome in [Chrome::Off, Chrome::Move] {
            for (name, caps) in &settings {
                let s = all_of(&read(page, caps, *xhtml, chrome), *xhtml);
                for token in ["TOKS", "RAWTAG", "&lt;b", "<b>RAW"] {
                    if s.contains(token) {
                        leaks.push(format!("{label} at {name}, {chrome:?}: {token}"));
                    }
                }
            }
        }
    }
    assert!(leaks.is_empty(), "{} leaks: {:#?}", leaks.len(), leaks);
}

/// Re-review 3 C1: the readers of content the depth cap lifts out of an element (the alt text
/// of an `object` picture, the TeX of a formula annotation) take no script, style, raw text
/// or template content, also not the element children such elements hold in XHTML or in svg.
#[test]
fn lifted_alt_and_tex_take_no_raw_text() {
    let x = |body: &str| {
        format!(
            "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" \
             xmlns:h=\"http://www.w3.org/1999/xhtml\"><head><title>T</title></head>\
             <body><p>A</p>{body}</body></html>"
        )
    };
    let wraps: [fn(&str) -> String; 5] = [
        |i| format!("<object data=\"x.png\" type=\"image/png\">OFB {i} TAIL</object>"),
        |i| {
            format!(
                "<object data=\"x.png\" type=\"image/png\"><object data=\"y.png\" \
                 type=\"image/png\">NFB {i}</object>OFB</object>"
            )
        },
        |i| {
            format!(
                "<my-el><template shadowrootmode=\"open\"><object data=\"x.png\" \
                 type=\"image/png\">OFB {i}<slot></slot></object></template><b>L</b></my-el>"
            )
        },
        |i| {
            format!(
                "<p>M <m:math xmlns:m=\"http://www.w3.org/1998/Math/MathML\"><m:semantics>\
                 <m:mi>x</m:mi><m:annotation encoding=\"application/x-tex\">TEXA{i}\
                 </m:annotation></m:semantics></m:math></p>"
            )
        },
        |i| {
            format!(
                "<p>M <m:math xmlns:m=\"http://www.w3.org/1998/Math/MathML\"><m:semantics>\
                 <m:mi>x</m:mi><m:annotation encoding=\"application/x-tex\">TEXA<h:span>{i}\
                 </h:span></m:annotation></m:semantics></m:math></p>"
            )
        },
    ];
    let mut cases: Vec<(String, bool)> = Vec::new();
    for raw in [
        "script", "style", "textarea", "template", "iframe", "noembed", "title",
    ] {
        for inner in [
            format!("<{raw}>TOKS<b>RAWTAG</b></{raw}>"),
            format!("<{raw}><p>TOKS</p><b>RAWTAG</b></{raw}>"),
        ] {
            for wrap in &wraps {
                // XHTML: the raw text elements hold elements; HTML elements in a formula are
                // written with the `h` prefix.
                let html = inner
                    .replace(&format!("<{raw}>"), &format!("<h:{raw}>"))
                    .replace(&format!("</{raw}>"), &format!("</h:{raw}>"))
                    .replace("<b>", "<h:b>")
                    .replace("</b>", "</h:b>")
                    .replace("<p>", "<h:p>")
                    .replace("</p>", "</h:p>");
                cases.push((x(&wrap(&html)), true));
            }
        }
    }
    let object =
        |i: &str| format!("<p>A</p><object data=x.png type=image/png>OFB {i} TAIL</object>");
    let shadow = |i: &str| {
        format!(
            "<p>A</p><my-el><template shadowrootmode=open><object data=x.png \
             type=image/png>OFB {i}<slot></slot></object></template><b>L</b></my-el>"
        )
    };
    let tex = |i: &str| {
        format!(
            "<p>M <math><semantics><mi>x</mi><annotation encoding=application/x-tex>\
             TEXA{i}</annotation></semantics></math></p>"
        )
    };
    let svg = [
        "<svg><script><g>TOKS</g></script></svg>",
        "<svg><style><g>RAWTAG</g></style></svg>",
        "<script>TOKS</script>",
    ];
    for inner in svg {
        cases.extend([object(inner), shadow(inner), tex(inner)].map(|p| (p, false)));
    }
    // In an object: raw text and template content.
    for inner in [
        "<noembed><script>TOKS</script><b>RAWTAG</b></noembed>",
        "<iframe><script>TOKS</script><b>RAWTAG</b></iframe>",
        "<template><p>TOKS</p></template>",
    ] {
        cases.extend([object(inner), shadow(inner)].map(|p| (p, false)));
    }
    // In an annotation the HTML parser makes MathML elements of these (an HTML `b` or `p`
    // would end the formula): their text is not the annotation's own.
    for inner in [
        "<mi>RAWTAG</mi>",
        "<noembed><script>TOKS</script></noembed>",
    ] {
        cases.push((tex(inner), false));
    }
    let settings = settings();
    let mut leaks = Vec::new();
    for (page, xhtml) in &cases {
        for chrome in [Chrome::Off, Chrome::Move] {
            for (name, caps) in &settings {
                let body = read(page, caps, *xhtml, chrome);
                // `TOKS` stands as a textarea's own text in some cases: there it is the
                // field's value, which only that token may reach.
                let all = all_of(&body, true);
                let without_values = all_of(&body, false);
                for token in ["TOKS", "RAWTAG"] {
                    let s = if token == "TOKS" {
                        &without_values
                    } else {
                        &all
                    };
                    if s.contains(token) {
                        leaks.push(format!("{page} at {name}, {chrome:?}: {token}"));
                    }
                }
            }
        }
    }
    assert!(leaks.is_empty(), "{} leaks: {:#?}", leaks.len(), leaks);
}

#[test]
fn a_hidden_part_whose_text_is_markup_says_so() {
    let hidden_loss = |html: &str| -> String {
        let body = read(html, &Caps::default(), false, Chrome::Off);
        body.losses
            .iter()
            .find(|l| l.what.contains("hidden part"))
            .map(|l| l.what.clone())
            .unwrap_or_default()
    };
    // The noembed holds text, but as markup: its text is not read, and the loss says that.
    let one = hidden_loss("<p>A</p><noembed><p>Fallback words</p></noembed>");
    assert_eq!(
        one,
        "1 hidden part of the page was left out; its text holds markup, which is not read"
    );
    assert!(!one.contains("Fallback"), "{one}");
    let two = hidden_loss(
        "<p>A</p><noembed><p>Fallback words</p></noembed><div hidden><img src=x.png></div>",
    );
    assert_eq!(
        two,
        "2 hidden parts of the page were left out; 1 holds text with markup, which is not \
         read, and none other has text"
    );
    // Both ways: an empty hidden part still says it has no text.
    assert_eq!(
        hidden_loss("<p>A</p><div hidden><img src=x.png></div>"),
        "1 hidden part of the page, with no text, was left out"
    );
}
