// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures in the neutral walk: the address (`src`, the `img` of a `picture`, the first
//! `srcset` candidate), the alternatives, the alt text, the caption, the decorative marks, the
//! size attributes as written, and a `data:` address the parser dropped for its size.

use htmlparts::{
    Caps, ControlMap, DataCut, HBlock, HInline, HPicture, WalkOptions, Walked, hidden, parse_html,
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

fn blocks(html: &str) -> Vec<HBlock> {
    walk_with(html, &Caps::default()).blocks
}

/// The pictures of inlines, links looked into.
fn pics_in(list: &[HInline], out: &mut Vec<HPicture>) {
    for i in list {
        match i {
            HInline::Picture(p) => out.push((**p).clone()),
            HInline::Link { inlines, .. } => pics_in(inlines, out),
            _ => {}
        }
    }
}

/// Every picture of the blocks, in order.
fn pics_of(bs: &[HBlock], out: &mut Vec<HPicture>) {
    for b in bs {
        match b {
            HBlock::Paragraph { inlines, .. } | HBlock::Heading { inlines, .. } => {
                pics_in(inlines, out);
            }
            HBlock::Figure { blocks, .. }
            | HBlock::Quote { blocks, .. }
            | HBlock::Aside { blocks, .. }
            | HBlock::Region { blocks, .. } => pics_of(blocks, out),
            HBlock::List { items, .. } => items.iter().for_each(|i| pics_of(i, out)),
            HBlock::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| pics_in(&c.inlines, out)),
            _ => {}
        }
    }
}

fn pics(html: &str) -> Vec<HPicture> {
    let mut out = Vec::new();
    pics_of(&blocks(html), &mut out);
    out
}

fn one(html: &str) -> HPicture {
    let p = pics(html);
    assert_eq!(p.len(), 1, "{html}: {p:?}");
    p.into_iter().next().unwrap()
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

#[test]
fn img_gives_a_picture_with_its_facts() {
    assert_eq!(
        blocks("<p><img src=\"a.png\" alt=\"A cat\" width=\"10\" height=\"20%\"></p>"),
        vec![HBlock::Paragraph {
            inlines: vec![HInline::Picture(Box::new(HPicture {
                src: s("a.png"),
                alt: s("A cat"),
                width: s("10"),
                height: s("20%"),
                ..HPicture::default()
            }))],
            role: None,
            id: None,
        }]
    );
    // A tracking pixel keeps its size as written: the picture design decides on it later.
    let p = one("<img src=\"https://t.example/p.gif\" width=\"1\" height=\"1\">");
    assert_eq!((p.width, p.height), (s("1"), s("1")));
}

#[test]
fn src_first_then_the_first_srcset_candidate() {
    let p = one("<img src=\"a.png\" srcset=\"b.png 1x, c.png 2x\">");
    assert_eq!(p.src, s("a.png"));
    assert_eq!(p.srcset, vec!["b.png".to_owned(), "c.png".to_owned()]);
    let p = one("<img srcset=\"b.png 1x, c.png 2x\">");
    assert_eq!(p.src, s("b.png"), "no src: the first candidate");
    let p = one("<img srcset=\"  ,b.png 480w,  c.png 800w\">");
    assert_eq!(p.srcset, vec!["b.png".to_owned(), "c.png".to_owned()]);
    // No src and no srcset: a picture without address, still marked.
    let p = one("<img alt=\"x\">");
    assert_eq!((p.src, p.alt), (None, s("x")));
}

#[test]
fn srcset_candidates_follow_the_html_parsing_rules() {
    // A `data:` candidate holds commas: the address runs to the white space.
    let p = one("<img srcset=\"data:image/png;base64,AAAA 1x, x.png 2x\">");
    assert_eq!(
        p.srcset,
        vec!["data:image/png;base64,AAAA".to_owned(), "x.png".to_owned()]
    );
    // Trailing commas end an address; descriptors with parentheses hold their commas.
    let p = one("<img srcset=\"a.png, b.png 2x (x, y), c.png\">");
    assert_eq!(
        p.srcset,
        vec!["a.png".to_owned(), "b.png".to_owned(), "c.png".to_owned()]
    );
}

#[test]
fn picture_takes_its_img_and_lists_its_sources() {
    let p = one("<picture><source srcset=\"a.webp\" type=\"image/webp\">\
         <source srcset=\"b.avif 1x, c.avif 2x\"><img src=\"d.jpg\" alt=\"D\"></picture>");
    assert_eq!(p.src, s("d.jpg"));
    assert_eq!(p.alt, s("D"));
    assert_eq!(
        p.sources.to_vec(),
        vec![
            "a.webp".to_owned(),
            "b.avif".to_owned(),
            "c.avif".to_owned()
        ]
    );
    // A picture element without an img shows nothing.
    assert!(pics("<p>x<picture><source srcset=\"a.webp\"></picture></p>").is_empty());
}

#[test]
fn lazy_data_attributes_are_not_read() {
    let p = one("<img src=\"placeholder.gif\" data-src=\"real.jpg\">");
    assert_eq!(p.src, s("placeholder.gif"));
    let p = one("<img data-src=\"real.jpg\" data-srcset=\"real.jpg 1x\">");
    assert_eq!(p.src, None);
    assert!(p.srcset.is_empty());
}

#[test]
fn alt_from_alt_then_aria_label_then_title() {
    assert_eq!(
        one("<img alt=\"a\" aria-label=\"b\" title=\"c\">").alt,
        s("a")
    );
    assert_eq!(one("<img aria-label=\"b\" title=\"c\">").alt, s("b"));
    assert_eq!(one("<img title=\"c\">").alt, s("c"));
    assert_eq!(one("<img>").alt, None);
    // Folded white space; an empty alt is no alt text (and decorative).
    assert_eq!(one("<img alt=\"  two \n words \">").alt, s("two words"));
    assert_eq!(one("<img alt=\"\" title=\"c\">").alt, None);
}

#[test]
fn decorative_by_empty_alt_role_or_aria_hidden_both_ways() {
    for html in [
        "<img src=a.png alt=\"\">",
        "<img src=a.png alt>",
        "<img src=a.png role=\"presentation\">",
        "<img src=a.png role=\"none\">",
        "<img src=a.png aria-hidden=\"true\">",
        "<img src=a.png alt=\"Logo\" aria-hidden=\"TRUE\">",
    ] {
        assert!(one(html).decorative, "{html}");
    }
    for html in [
        "<img src=a.png>",
        "<img src=a.png alt=\" x \">",
        "<img src=a.png role=\"img\">",
        "<img src=a.png aria-hidden=\"false\">",
    ] {
        assert!(!one(html).decorative, "{html}");
    }
}

#[test]
fn decorative_reasons_are_kept_as_facts() {
    assert_eq!(one("<img src=a.png alt=\"\">").decorative_by, vec!["alt"]);
    assert_eq!(
        one("<img src=a.png alt=\"\" role=presentation aria-hidden=true>").decorative_by,
        vec!["alt", "role", "aria-hidden"]
    );
    // `role` is a token list: the first token is the role.
    for (html, decorative) in [
        ("<img src=a.png role=\"none presentation\">", true),
        ("<img src=a.png role=\" presentation img\">", true),
        ("<img src=a.png role=\"img presentation\">", false),
        ("<img src=a.png role=\"NONE\">", true),
        // An unknown first token is skipped: the first valid role decides (WAI-ARIA 1.2).
        ("<img src=a.png role=\"foo presentation\">", true),
        ("<img src=a.png role=\"foo img presentation\">", false),
        ("<img src=a.png role=\"foo bar\">", false),
        // A named picture or a focusable one is not presentational (conflict resolution).
        (
            "<img src=a.png role=presentation aria-label=\"Sales chart\">",
            false,
        ),
        ("<img src=a.png role=none aria-labelledby=t>", false),
        ("<img src=a.png role=none aria-describedby=t>", false),
        ("<img src=a.png role=none tabindex=0>", false),
        (
            "<img src=a.png role=none aria-description=\"Sales\">",
            false,
        ),
        ("<img src=a.png role=none aria-details=d>", false),
        // Present counts, also empty: the safe side.
        ("<img src=a.png role=none aria-label=\"\">", false),
    ] {
        let p = one(html);
        assert_eq!(p.decorative, decorative, "{html}");
        assert_eq!(p.decorative_by == vec!["role"], decorative, "{html}");
    }
    assert!(one("<img src=a.png>").decorative_by.is_empty());
    // An empty alt with a name of its own is named, not decoration.
    let p = one("<img src=a.png alt=\"\" aria-label=\"Sales chart\">");
    assert!(!p.decorative);
    assert_eq!(p.alt.as_deref(), Some("Sales chart"));
    let p = one("<img src=a.png alt=\"\" aria-labelledby=t>");
    assert!(!p.decorative);
    assert!(p.decorative_by.is_empty());
}

/// The bytes the pictures of a walk hold in captions and source lists, each shared list
/// counted once.
fn held_bytes(ps: &[HPicture]) -> usize {
    let mut seen = std::collections::BTreeSet::new();
    let mut n = 0;
    for p in ps {
        if let Some(c) = &p.caption
            && seen.insert(c.as_ptr() as usize)
        {
            n += c
                .iter()
                .map(|i| match i {
                    HInline::Text { text, .. } => text.len(),
                    _ => 0,
                })
                .sum::<usize>();
        }
        if !p.sources.is_empty() && seen.insert(p.sources.as_ptr() as usize) {
            n += p.sources.iter().map(String::len).sum::<usize>();
        }
    }
    n
}

#[test]
fn a_large_figcaption_is_held_once_for_all_its_pictures() {
    let caption = "word ".repeat(20_000);
    let page = |n: usize| {
        format!(
            "<figure><p>{}</p><figcaption>{caption}</figcaption></figure>",
            "<img src=\"cid:x\">".repeat(n)
        )
    };
    for n in [50, 500] {
        let html = page(n);
        let ps = pics(&html);
        assert_eq!(ps.len(), n);
        assert!(ps.iter().all(|p| p.caption.is_some()));
        // A copy per picture would hold n times the caption.
        assert!(held_bytes(&ps) <= html.len(), "{n}: {}", held_bytes(&ps));
    }
}

#[test]
fn the_sources_of_a_picture_are_held_once_for_all_its_imgs() {
    let long = format!("https://e.example/{}", "a".repeat(100_000));
    let page = |n: usize| {
        format!(
            "<picture><source srcset=\"{long} 1x\">{}</picture>",
            "<img src=\"cid:x\">".repeat(n)
        )
    };
    for n in [50, 500] {
        let html = page(n);
        let ps = pics(&html);
        assert_eq!(ps.len(), n);
        assert!(ps.iter().all(|p| p.sources.len() == 1));
        assert!(held_bytes(&ps) <= html.len(), "{n}: {}", held_bytes(&ps));
    }
}

#[test]
fn a_nested_picture_does_not_make_the_outer_sources_copied_again() {
    let long = format!("https://e.example/{}", "a".repeat(100_000));
    let page = |n: usize| {
        format!(
            "<picture><source srcset=\"{long} 1x\">{}</picture>",
            "<img src=\"cid:x\"><picture><img src=\"cid:y\"></picture>".repeat(n)
        )
    };
    for n in [50, 200] {
        let html = page(n);
        let ps = pics(&html);
        assert_eq!(ps.len(), 2 * n);
        // Every outer img shares the outer list; the inner pictures have none.
        assert_eq!(ps.iter().filter(|p| p.sources.len() == 1).count(), n);
        assert!(held_bytes(&ps) <= html.len(), "{n}: {}", held_bytes(&ps));
    }
}

#[test]
fn a_dropped_src_falls_back_to_the_srcset_and_keeps_the_drop() {
    let caps = Caps {
        max_data_url_bytes: 40,
        ..Caps::default()
    };
    let big = format!("data:image/png;base64,{}", "A".repeat(60));
    let w = walk_with(
        &format!("<img src=\"{big}\" srcset=\"data:image/png;base64,AAAA 1x\">"),
        &caps,
    );
    let mut ps = Vec::new();
    pics_of(&w.blocks, &mut ps);
    assert_eq!(ps[0].src, s("data:image/png;base64,AAAA"));
    assert!(ps[0].data_cut.is_some());
}

#[test]
fn figure_caption_goes_to_its_pictures() {
    let cap = [HInline::Text {
        text: "A cat".into(),
        em: false,
        strong: false,
        strike: false,
        code: false,
    }];
    // After the picture and before it.
    let p = one("<figure><img src=a.png><figcaption>A cat</figcaption></figure>");
    assert_eq!(p.caption.as_deref(), Some(&cap[..]));
    let p = one("<figure><figcaption>A cat</figcaption><p><img src=a.png></p></figure>");
    assert_eq!(p.caption.as_deref(), Some(&cap[..]));
    // Each picture of the figure shares its caption.
    let ps = pics("<figure><img src=a.png><img src=b.png><figcaption>A cat</figcaption></figure>");
    assert_eq!(ps.len(), 2);
    assert!(ps.iter().all(|p| p.caption.as_deref() == Some(&cap[..])));
    // Not a picture outside the figure.
    let ps = pics("<img src=x.png><figure><img src=a.png><figcaption>A cat</figcaption></figure>");
    assert_eq!(ps[0].caption, None);
    assert_eq!(ps[1].caption.as_deref(), Some(&cap[..]));
}

#[test]
fn aria_describedby_text_is_the_caption_without_a_figcaption() {
    let p = one("<p><img src=a.png aria-describedby=\"d\"></p><p id=d>A  long\ndescription</p>");
    assert_eq!(
        p.caption.as_deref(),
        Some(
            &[HInline::Text {
                text: "A long description".into(),
                em: false,
                strong: false,
                strike: false,
                code: false,
            }][..]
        )
    );
    // A missing target gives no caption.
    assert_eq!(
        one("<img src=a.png aria-describedby=\"nope\">").caption,
        None
    );
    // The figcaption wins.
    let p = one(
        "<figure><img src=a.png aria-describedby=d><figcaption>Cap</figcaption></figure>\
         <p id=d>Desc</p>",
    );
    assert!(
        matches!(&p.caption, Some(c) if matches!(&c[0], HInline::Text { text, .. } if text == "Cap"))
    );
}

#[test]
fn hidden_pictures_give_nothing() {
    assert!(pics("<p hidden><img src=a.png></p>").is_empty());
    assert!(pics("<p>x<img src=a.png hidden></p>").is_empty());
    assert!(pics("<p>x<img src=a.png style=\"display:none\"></p>").is_empty());
}

#[test]
fn picture_stays_where_it_stands_in_text_and_links() {
    let b = blocks("<p>See <a href=\"/x\"><img src=a.png alt=\"A\"></a> here</p>");
    let [HBlock::Paragraph { inlines, .. }] = b.as_slice() else {
        panic!("{b:?}")
    };
    assert!(matches!(&inlines[0], HInline::Text { text, .. } if text == "See "));
    let HInline::Link { inlines: link, .. } = &inlines[1] else {
        panic!("{inlines:?}")
    };
    assert!(matches!(&link[..], [HInline::Picture(p)] if p.src == s("a.png")));
    assert!(matches!(&inlines[2], HInline::Text { text, .. } if text == " here"));
    // In a table cell.
    assert_eq!(
        pics("<table><tr><th>A</th></tr><tr><td><img src=c.png></td></tr></table>").len(),
        1
    );
}

#[test]
fn picture_in_preformatted_text_is_counted() {
    let w = walk_with("<pre>a<img src=a.png>b</pre>", &Caps::default());
    assert_eq!(w.facts.pictures_in_code, 1);
    let w = walk_with("<pre>ab</pre>", &Caps::default());
    assert_eq!(w.facts.pictures_in_code, 0);
}

#[test]
fn data_url_over_the_cap_keeps_the_picture_marked() {
    let caps = Caps {
        max_data_url_bytes: 40,
        ..Caps::default()
    };
    let url = |n: usize| {
        let head = "data:image/png;base64,";
        format!("{head}{}", "A".repeat(n - head.len()))
    };
    // Under the cap: the address is kept, nothing is cut.
    let w = walk_with(&format!("<img src=\"{}\" alt=\"Chart\">", url(40)), &caps);
    let mut ps = Vec::new();
    pics_of(&w.blocks, &mut ps);
    assert_eq!(ps[0].src.as_deref().map(str::len), Some(40));
    assert_eq!(ps[0].data_cut, None);
    // Over it: the picture stays with its alt text, the drop is marked with the type.
    let w = walk_with(&format!("<img src=\"{}\" alt=\"Chart\">", url(41)), &caps);
    let mut ps = Vec::new();
    pics_of(&w.blocks, &mut ps);
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].src, None);
    assert_eq!(ps[0].alt, s("Chart"));
    assert_eq!(
        ps[0].data_cut,
        Some(DataCut {
            mime: "image/png".into(),
            bytes: 41
        })
    );
}

#[test]
fn input_of_type_image_is_a_picture() {
    let p = one("<form><input type=\"image\" src=\"go.png\" alt=\"Go\" width=\"20\"></form>");
    assert_eq!(p.src, s("go.png"));
    assert_eq!(p.alt, s("Go"));
    assert_eq!(p.width, s("20"));
    // The type is matched without case.
    assert_eq!(
        one("<input type=\"IMAGE\" src=\"go.png\">").src,
        s("go.png")
    );
    // Other inputs, a type with white space (an unknown value: a text field) and a hidden
    // input are no picture.
    for html in [
        "<input type=\"text\" src=\"go.png\">",
        "<input src=\"go.png\">",
        "<input type=\" image\" src=\"go.png\">",
        "<input type=\"hidden\" src=\"go.png\">",
    ] {
        assert!(pics(html).is_empty(), "{html}");
    }
}

#[test]
fn the_title_is_kept_apart_from_the_alt_text() {
    let p = one("<img src=\"a.png\" alt=\"A\" title=\"  Big \n A \">");
    assert_eq!((p.alt, p.title), (s("A"), s("Big A")));
    assert_eq!(one("<img src=\"a.png\" title=\" \">").title, None);
}
