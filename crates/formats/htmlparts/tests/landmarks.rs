// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Landmarks: which elements are page chrome (spec 7.1), with the scoping rules of header,
//! footer and aside, roles, labels and hidden main elements.

use htmlparts::{
    Caps, HBlock, LandmarkKind, Landmarks, NodeId, Tree, WalkOptions, hidden, landmark, parse_html,
    walk,
};

fn tree(html: &str) -> Tree {
    parse_html(html, &Caps::default(), &mut || true).tree
}

fn by_id(tree: &Tree, id: &str) -> NodeId {
    let mut stack = vec![tree.document()];
    while let Some(n) = stack.pop() {
        if tree.attr(n, "id") == Some(id) {
            return n;
        }
        stack.extend(tree.children(n).iter().copied());
    }
    panic!("no element with id {id}");
}

fn kind(html: &str, id: &str) -> Option<LandmarkKind> {
    let t = tree(html);
    landmark(&t, by_id(&t, id)).map(|(k, _)| k)
}

#[test]
fn header_inside_article_is_content() {
    let page = "<body><header id=top>Site</header>\
        <article><header id=in>Title</header><footer id=inf>End</footer></article>\
        <section><header id=sh>S</header></section>\
        <footer id=bottom>Legal</footer></body>";
    assert_eq!(kind(page, "top"), Some(LandmarkKind::Banner));
    assert_eq!(kind(page, "in"), None);
    assert_eq!(kind(page, "inf"), None);
    assert_eq!(kind(page, "sh"), None);
    assert_eq!(kind(page, "bottom"), Some(LandmarkKind::ContentInfo));
}

#[test]
fn aside_inside_main_is_a_sidebar() {
    let page = "<body><aside id=out>Links</aside>\
        <main><aside id=inm>Note</aside></main>\
        <article><aside id=ina>Note</aside></article></body>";
    assert_eq!(kind(page, "out"), Some(LandmarkKind::Complementary));
    assert_eq!(kind(page, "inm"), None);
    assert_eq!(kind(page, "ina"), None);
    // The walk keeps the one in main as an Aside block.
    let t = tree(page);
    let h = hidden(&t, &[], &|_| false);
    let opts = WalkOptions { regions: true };
    let w = walk(
        &t,
        &h,
        &Default::default(),
        &opts,
        &Caps::default(),
        &mut || true,
    );
    fn has_aside(b: &[HBlock]) -> bool {
        b.iter().any(|b| match b {
            HBlock::Aside { .. } => true,
            HBlock::Region { blocks, .. } => has_aside(blocks),
            _ => false,
        })
    }
    assert!(has_aside(&w.blocks));
    assert!(matches!(
        w.blocks.first(),
        Some(HBlock::Region {
            kind: LandmarkKind::Complementary,
            ..
        })
    ));
}

#[test]
fn role_attributes_count() {
    let page = "<div id=a role=banner></div><div id=b role=navigation></div>\
        <div id=c role=contentinfo></div><div id=d role=complementary></div>\
        <div id=e role=search></div><div id=f role=main></div>\
        <div id=g role=dialog></div><div id=h role=alertdialog></div>\
        <div id=i role='bogus search'></div><div id=j role=region></div>\
        <section id=k aria-label=Intro></section><form id=l aria-label=Login></form>\
        <nav id=m></nav><search id=n></search>\
        <dialog id=o open></dialog><dialog id=p></dialog>";
    let want = [
        ("a", Some(LandmarkKind::Banner)),
        ("b", Some(LandmarkKind::Navigation)),
        ("c", Some(LandmarkKind::ContentInfo)),
        ("d", Some(LandmarkKind::Complementary)),
        ("e", Some(LandmarkKind::Search)),
        ("f", Some(LandmarkKind::Main)),
        ("g", Some(LandmarkKind::Dialog)),
        ("h", Some(LandmarkKind::Dialog)),
        ("i", Some(LandmarkKind::Search)),
        ("j", None),
        ("k", None),
        ("l", None),
        ("m", Some(LandmarkKind::Navigation)),
        ("n", Some(LandmarkKind::Search)),
        ("o", Some(LandmarkKind::Dialog)),
        ("p", None),
    ];
    for (id, k) in want {
        assert_eq!(kind(page, id), k, "element {id}");
    }
    let words: Vec<&str> = [
        LandmarkKind::Main,
        LandmarkKind::Banner,
        LandmarkKind::Navigation,
        LandmarkKind::ContentInfo,
        LandmarkKind::Complementary,
        LandmarkKind::Search,
        LandmarkKind::Dialog,
    ]
    .iter()
    .map(|k| k.words())
    .collect();
    assert_eq!(
        words,
        [
            "Main content",
            "Banner",
            "Navigation",
            "Footer",
            "Sidebar",
            "Search",
            "Dialog"
        ]
    );
}

#[test]
fn labels_from_aria() {
    let page = "<h2 id=h>Site  <b>menu</b></h2><span id=s>Docs</span>\
        <nav id=a aria-label='  Main   menu '></nav>\
        <nav id=b aria-labelledby='h s missing'></nav>\
        <nav id=c aria-labelledby=missing></nav>\
        <nav id=d aria-label='' aria-labelledby=s></nav>\
        <nav id=e aria-label=Own aria-labelledby=s></nav>\
        <nav id=f></nav>";
    let t = tree(page);
    let label = |id: &str| landmark(&t, by_id(&t, id)).unwrap().1;
    assert_eq!(label("a").as_deref(), Some("Main menu"));
    assert_eq!(label("b").as_deref(), Some("Site menu Docs"));
    assert_eq!(label("c"), None);
    assert_eq!(label("d").as_deref(), Some("Docs"));
    assert_eq!(label("e").as_deref(), Some("Own"));
    assert_eq!(label("f"), None);
    // The page-wide classifier gives the same answers.
    let h = hidden(&t, &[], &|_| false);
    let mut l = Landmarks::new(&t, &h);
    assert_eq!(
        l.classify(by_id(&t, "b")).unwrap().1.as_deref(),
        Some("Site menu Docs")
    );
}

#[test]
fn a_hidden_main_is_no_landmark() {
    let page = "<body><main id=m hidden>Old</main><div id=s style='display:none'>\
        <main id=n>Inner</main></div><main id=v>Shown</main></body>";
    assert_eq!(kind(page, "m"), None);
    assert_eq!(kind(page, "n"), None);
    assert_eq!(kind(page, "v"), Some(LandmarkKind::Main));
    let page = "<div id=r role=main hidden></div>";
    assert_eq!(kind(page, "r"), None);
}
