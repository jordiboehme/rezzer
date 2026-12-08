// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Formulas, inline SVG and media in the neutral walk (spec 12.3 to 12.5).

use htmlparts::{
    Caps, ControlMap, HBlock, HInline, HPicture, Listed, WalkOptions, Walked, hidden, parse_html,
    walk,
};

fn walk_with(html: &str, caps: &Caps) -> Walked {
    let t = parse_html(html, caps, &mut || true).tree;
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        caps,
        &mut || true,
    )
}

fn walked(html: &str) -> Walked {
    walk_with(html, &Caps::default())
}

fn inlines_of(bs: &[HBlock], out: &mut Vec<HInline>) {
    for b in bs {
        match b {
            HBlock::Paragraph { inlines, .. } | HBlock::Heading { inlines, .. } => {
                out.extend(inlines.iter().cloned());
            }
            HBlock::Figure { blocks, .. }
            | HBlock::Quote { blocks, .. }
            | HBlock::Aside { blocks, .. }
            | HBlock::Region { blocks, .. } => inlines_of(blocks, out),
            HBlock::List { items, .. } => items.iter().for_each(|i| inlines_of(i, out)),
            HBlock::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| out.extend(c.inlines.iter().cloned())),
            _ => {}
        }
    }
}

fn all_inlines(w: &Walked) -> Vec<HInline> {
    let mut out = Vec::new();
    inlines_of(&w.blocks, &mut out);
    out
}

fn pictures(w: &Walked) -> Vec<HPicture> {
    all_inlines(w)
        .into_iter()
        .filter_map(|i| match i {
            HInline::Picture(p) => Some(*p),
            _ => None,
        })
        .collect()
}

/// (latex, text, display, fallback) of each inline formula.
fn formulas(w: &Walked) -> Vec<(Option<String>, String, bool, Option<String>)> {
    all_inlines(w)
        .into_iter()
        .filter_map(|i| match i {
            HInline::Math {
                latex,
                text,
                display,
                fallback,
            } => Some((latex, text, display, fallback)),
            _ => None,
        })
        .collect()
}

const WIKI_INLINE: &str = "<p>So <span class=\"mwe-math-element mwe-math-element-inline\">\
    <span class=\"mwe-math-mathml-inline mwe-math-mathml-a11y\" style=\"display: none;\">\
    <math xmlns=\"http://www.w3.org/1998/Math/MathML\" \
    alttext=\"{\\displaystyle a^{2}+b^{2}=c^{2}.}\"><semantics><mrow><msup><mi>a</mi><mn>2\
    </mn></msup><mo>+</mo><msup><mi>b</mi><mn>2</mn></msup><mo>=</mo><msup><mi>c</mi><mn>2\
    </mn></msup><mo>.</mo></mrow><annotation encoding=\"application/x-tex\">\
    {\\displaystyle a^{2}+b^{2}=c^{2}.}</annotation></semantics></math></span>\
    <img src=\"https://wikimedia.org/api/rest_v1/media/math/render/svg/abc\" \
    class=\"mwe-math-fallback-image-inline\" aria-hidden=\"true\" \
    alt=\"{\\displaystyle a^{2}+b^{2}=c^{2}.}\"></span> holds.</p>";

#[test]
fn mediawiki_formula_keeps_latex_and_drops_the_fallback_picture() {
    let w = walked(WIKI_INLINE);
    assert_eq!(
        formulas(&w),
        vec![(
            Some("a^{2}+b^{2}=c^{2}.".to_string()),
            "a2+b2=c2.".to_string(),
            false,
            Some("https://wikimedia.org/api/rest_v1/media/math/render/svg/abc".to_string())
        )]
    );
    assert!(pictures(&w).is_empty(), "{:?}", w.blocks);
    // The TeX stays out of the text; the sentence around the formula stays whole.
    let text: String = all_inlines(&w)
        .iter()
        .filter_map(|i| match i {
            HInline::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "So  holds.", "{text}");
    assert_eq!(w.facts.not_read, 0);
}

#[test]
fn display_formula_is_a_block_with_its_fallback_after_the_wrapper() {
    let w = walked(
        "<p>Before</p><div class=\"mwe-math-element\"><div class=\"mwe-math-mathml-display \
         mwe-math-mathml-a11y\" style=\"display: none;\"><math display=\"block\" \
         alttext=\"{\\displaystyle x=1}\"><mi>x</mi><mo>=</mo><mn>1</mn></math></div>\
         <img src=\"f.svg\" alt=\"{\\displaystyle x=1}\"></div><p>After</p>",
    );
    let maths: Vec<&HBlock> = w
        .blocks
        .iter()
        .filter(|b| matches!(b, HBlock::Math { .. }))
        .collect();
    assert_eq!(
        maths,
        vec![&HBlock::Math {
            latex: Some("x=1".into()),
            text: "x=1".into(),
            display: true,
            fallback: Some("f.svg".into()),
        }]
    );
    assert!(pictures(&w).is_empty());
}

#[test]
fn a_picture_whose_alt_differs_is_no_fallback() {
    // Equal text is the evidence: a picture with another alt stays a picture.
    let w = walked(
        "<p><span><math alttext=\"x^2\"><mi>x</mi></math></span><img src=a.png alt=\"x^3\"></p>",
    );
    assert_eq!(formulas(&w)[0].3, None);
    assert_eq!(pictures(&w).len(), 1);
    // A picture two elements away is not looked at.
    let w = walked(
        "<p><span><math alttext=\"x^2\"><mi>x</mi></math></span><b>b</b>\
         <img src=a.png alt=\"x^2\"></p>",
    );
    assert_eq!(formulas(&w)[0].3, None);
    assert_eq!(pictures(&w).len(), 1);
}

#[test]
fn tex_wrappers_are_removed_only_around_the_whole_formula() {
    let tex = |a: &str| {
        let w = walked(&format!("<p><math alttext=\"{a}\"><mi>x</mi></math></p>"));
        formulas(&w)[0].0.clone()
    };
    assert_eq!(tex("{\\textstyle x_1}"), Some("x_1".into()));
    assert_eq!(
        tex("{\\displaystyle a}{b}"),
        Some("{\\displaystyle a}{b}".into())
    );
    assert_eq!(tex("{\\displaystylex}"), Some("{\\displaystylex}".into()));
    assert_eq!(tex("{\\displaystyle \\{a\\}}"), Some("\\{a\\}".into()));
}

#[test]
fn alttext_gives_tex_only_when_it_looks_like_tex() {
    let tex = |a: &str| {
        let w = walked(&format!("<p><math alttext=\"{a}\"><mi>x</mi></math></p>"));
        formulas(&w)[0].0.clone()
    };
    assert_eq!(tex("x squared"), None);
    assert_eq!(tex("x+y"), None);
    assert_eq!(tex("x^2"), Some("x^2".into()));
    assert_eq!(tex("\\alpha"), Some("\\alpha".into()));
    assert_eq!(tex("a_i"), Some("a_i".into()));
    // An annotation of another type gives no TeX; the characters stay, annotations left out.
    let w = walked(
        "<p><math><semantics><mi>y</mi><annotation encoding=\"text/plain\">ANNOT</annotation>\
         <annotation-xml encoding=\"MathML-Content\"><ci>XMLANNOT</ci></annotation-xml>\
         </semantics></math></p>",
    );
    assert_eq!(formulas(&w), vec![(None, "y".into(), false, None)]);
}

#[test]
fn display_formula_in_a_heading_or_cell_stays_in_its_line_and_in_pre_is_text() {
    let w = walked("<h2>See <math display=block alttext=\"x^2\"><mi>x</mi></math></h2>");
    assert_eq!(
        formulas(&w),
        vec![(Some("x^2".into()), "x".into(), true, None)]
    );
    let w = walked(
        "<table><tr><th>a</th><th>b</th></tr><tr><td><math display=block \
         alttext=\"y^2\"><mi>y</mi></math></td><td>2</td></tr></table>",
    );
    assert_eq!(formulas(&w).len(), 1, "{:?}", w.blocks);
    let w = walked("<pre>f = <math alttext=\"z^2\"><mi>z</mi></math></pre>");
    match &w.blocks[0] {
        HBlock::Code { text, .. } => assert_eq!(text, "f = z^2"),
        b => panic!("{b:?}"),
    }
}

#[test]
fn ids_in_svg_and_math_mark_their_place() {
    let w =
        walked("<p>A <math id=m1><mi id=m2>x</mi></math> and <svg id=s1><g id=s2></g></svg></p>");
    let ids: Vec<String> = all_inlines(&w)
        .into_iter()
        .filter_map(|i| match i {
            HInline::Id(v) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["m1", "m2", "s1", "s2"]);
}

#[test]
fn svg_and_math_parts_outside_their_root_are_counted_never_text() {
    // Below the depth cap an svg's children stand next to it.
    let caps = Caps {
        max_depth: 4,
        ..Caps::default()
    };
    let w = walk_with(
        "<div><svg><script>DEEPSCRIPT</script><text>DEEPTEXT</text></svg></div>",
        &caps,
    );
    let dump = format!("{:?}", w.blocks);
    assert!(!dump.contains("DEEPSCRIPT"), "{dump}");
    assert!(!dump.contains("DEEPTEXT"), "{dump}");
    // The lifted `text` is a part outside its svg; the lifted `script` is no content at all
    // (an SVG script is never shown), so it is not counted as a part.
    assert_eq!(w.facts.foreign_parts, 1, "{dump}");
}

#[test]
fn svg_facts_and_text_are_read() {
    let w = walked(
        "<p><svg width=\"100\" height=\"50\"><title>Sales</title><desc>By year</desc>\
         <text x=1>2023</text><text x=2>2024 <tspan>up</tspan></text>\
         <a href=\"https://example.com/more\"><text>more</text></a></svg></p>",
    );
    let p = &pictures(&w)[0];
    assert_eq!(p.alt.as_deref(), Some("Sales"));
    assert_eq!(p.width.as_deref(), Some("100"));
    assert_eq!(p.height.as_deref(), Some("50"));
    let svg = p.svg.as_ref().unwrap();
    assert_eq!(svg.title.as_deref(), Some("Sales"));
    assert_eq!(svg.desc.as_deref(), Some("By year"));
    assert_eq!(svg.text.as_deref(), Some("2023 2024 up more"));
    assert!(
        svg.inlines
            .iter()
            .any(|i| matches!(i, HInline::Link { href, .. } if href == "https://example.com/more"))
    );
    let m = svg.markup.as_deref().unwrap();
    assert!(
        m.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
        "{m}"
    );
    assert!(m.contains("<text x=\"1\">2023</text>"), "{m}");
}

#[test]
fn svg_with_one_raster_image_is_that_picture() {
    let w = walked(
        "<p><svg aria-label=\"Logo\"><defs><clipPath id=c><circle r=5/></clipPath></defs>\
         <image href=\"logo.png\" width=\"10\"/></svg></p>",
    );
    let p = &pictures(&w);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].src.as_deref(), Some("logo.png"));
    assert_eq!(p[0].alt.as_deref(), Some("Logo"));
    assert_eq!(p[0].svg.as_ref().unwrap().markup, None);
    // With a drawing beside it, the drawing is serialised and the image is its own picture.
    let w = walked("<p><svg><rect width=1 height=1/><image xlink:href=\"photo.png\"/></svg></p>");
    let p = &pictures(&w);
    assert_eq!(p.len(), 2);
    assert!(p[0].svg.as_ref().unwrap().markup.is_some());
    assert!(
        !p[0]
            .svg
            .as_ref()
            .unwrap()
            .markup
            .as_deref()
            .unwrap()
            .contains("photo.png")
    );
    assert_eq!(p[1].src.as_deref(), Some("photo.png"));
}

#[test]
fn svg_bytes_count_against_the_page_total_both_ways() {
    let page = "<p><svg><rect width=\"1\"/></svg></p>";
    let one = pictures(&walked(page))[0]
        .svg
        .as_ref()
        .unwrap()
        .markup
        .clone()
        .unwrap();
    let at = |max: usize| {
        let caps = Caps {
            max_svg_bytes: max,
            ..Caps::default()
        };
        let p = pictures(&walk_with(page, &caps)).remove(0);
        p.svg.unwrap()
    };
    let fits = at(one.len());
    assert_eq!(fits.markup.as_deref(), Some(one.as_str()));
    assert!(!fits.over_total);
    let over = at(one.len() - 1);
    assert_eq!(over.markup, None);
    assert!(over.over_total);
}

#[test]
fn svg_foreign_object_html_is_read_in_place() {
    let w = walked(
        "<p>Before <svg><rect width=\"1\"/><foreignObject><div>INSIDE <b>bold</b></div>\
         </foreignObject></svg> after</p>",
    );
    let dump = format!("{:?}", w.blocks);
    assert!(dump.contains("INSIDE"), "{dump}");
    let m = pictures(&w)[0]
        .svg
        .as_ref()
        .unwrap()
        .markup
        .clone()
        .unwrap();
    assert!(!m.contains("INSIDE"), "{m}");
}

#[test]
fn video_is_listed_with_its_sources_and_its_poster_is_a_picture() {
    let w = walked(
        "<p><video src=\"clip.mp4\" poster=\"still.jpg\" title=\"Clip\" width=\"640\">\
         <source src=\"clip.webm\"><track src=\"subs.vtt\">FALLBACKTEXT</video></p>\
         <audio><source src=\"talk.ogg\"></audio>",
    );
    assert_eq!(
        w.listed,
        vec![
            Listed::Media {
                kind: "video",
                src: Some("clip.mp4".into()),
                sources: vec!["clip.webm".into()],
                tracks: vec!["subs.vtt".into()],
                poster: Some("still.jpg".into()),
            },
            Listed::Media {
                kind: "audio",
                src: None,
                sources: vec!["talk.ogg".into()],
                tracks: vec![],
                poster: None,
            },
        ]
    );
    let p = &pictures(&w);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].src.as_deref(), Some("still.jpg"));
    assert_eq!(p[0].alt.as_deref(), Some("Clip"));
    assert_eq!(p[0].width.as_deref(), Some("640"));
    assert!(!format!("{:?}", w.blocks).contains("FALLBACKTEXT"));
}

#[test]
fn object_with_an_image_type_is_a_picture_else_its_fallback_is_read() {
    let w = walked("<p><object data=\"chart.png\" type=\"image/png\">Chart of sales</object></p>");
    let p = &pictures(&w);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].src.as_deref(), Some("chart.png"));
    assert_eq!(p[0].alt.as_deref(), Some("Chart of sales"));
    let w = walked("<p><object data=\"x.pdf\" type=\"application/pdf\">See the PDF</object></p>");
    assert!(pictures(&w).is_empty());
    assert!(format!("{:?}", w.blocks).contains("See the PDF"));
}
