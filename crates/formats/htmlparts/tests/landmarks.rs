// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Landmarks: which elements are page chrome (spec 7.1), with the scoping rules of header,
//! footer and aside, roles, labels and hidden main elements.

use htmlparts::{
    Caps, ControlMap, HBlock, HInline, LABEL_CHARS, LABEL_READ, LABEL_TARGETS, LandmarkKind,
    Landmarks, NodeId, ScopedSheet, Tree, WRAPPER_DEPTH, WRAPPER_SIBLINGS, WalkFacts, WalkOptions,
    Walked, hidden, landmark, parse_html, style_sheet, walk, work_steps,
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
    // aria-labelledby comes first (accname 1.2), as browsers and screen readers show it.
    assert_eq!(label("e").as_deref(), Some("Docs"));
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

fn walked(html: &str, regions: bool) -> Walked {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions { regions },
        &Caps::default(),
        &mut || true,
    )
}

/// The blocks with each region replaced by its blocks, at every level.
fn unwrap(blocks: Vec<HBlock>) -> Vec<HBlock> {
    let mut out = Vec::new();
    for b in blocks {
        match b {
            HBlock::Region { blocks, id, .. } => {
                assert_eq!(id, None, "a wrapping region keeps no id");
                out.extend(unwrap(blocks));
            }
            HBlock::List {
                ordered,
                start,
                numbers,
                items,
                id,
            } => out.push(HBlock::List {
                ordered,
                start,
                numbers,
                items: items.into_iter().map(unwrap).collect(),
                id,
            }),
            HBlock::Quote {
                blocks,
                cite,
                mail,
                id,
            } => out.push(HBlock::Quote {
                blocks: unwrap(blocks),
                cite,
                mail,
                id,
            }),
            HBlock::Aside { blocks, id } => out.push(HBlock::Aside {
                blocks: unwrap(blocks),
                id,
            }),
            HBlock::Details {
                summary,
                open,
                blocks,
                id,
            } => out.push(HBlock::Details {
                summary,
                open,
                blocks: unwrap(blocks),
                id,
            }),
            HBlock::Figure {
                blocks,
                caption,
                id,
            } => out.push(HBlock::Figure {
                blocks: unwrap(blocks),
                caption,
                id,
            }),
            b => out.push(b),
        }
    }
    out
}

/// The regions at every level.
fn regions(blocks: &[HBlock]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            HBlock::Region { blocks, .. } => 1 + regions(blocks),
            HBlock::List { items, .. } => items.iter().map(|i| regions(i)).sum(),
            HBlock::Quote { blocks, .. }
            | HBlock::Aside { blocks, .. }
            | HBlock::Details { blocks, .. }
            | HBlock::Figure { blocks, .. } => regions(blocks),
            _ => 0,
        })
        .sum()
}

/// The facts both reads must share: every fact that is not about regions.
fn shared(f: &WalkFacts) -> WalkFacts {
    WalkFacts {
        landmarks_in_place: 0,
        mains_in_place: 0,
        empty_mains: 0,
        ..f.clone()
    }
}

#[test]
fn a_region_keeps_the_structure_of_its_element() {
    // (page, regions the read with regions opens). A table part or list item with a
    // landmark role inside its table or list stays a cell or item: no region. The five
    // probe shapes of the review have tests of their own below.
    let cases = [
        ("<ul><div><li role=main>a</li></div><li>b</li></ul>", 0),
        ("<p role=navigation>Text <b>bold</b></p><p>after</p>", 1),
        ("<pre role=main>code\n  line</pre>", 1),
        ("<dl role=navigation><dt>T</dt><dd>D</dd></dl>", 1),
        (
            "<dl><dt role=banner>T</dt><dd role=navigation>D</dd></dl>",
            0,
        ),
        (
            "<blockquote role=complementary cite=x><p>Q</p></blockquote>",
            1,
        ),
        (
            "<details role=navigation open><summary>S</summary>B</details>",
            1,
        ),
        (
            "<details><summary role=navigation>S</summary>B</details>",
            0,
        ),
        (
            "<figure role=main><p>F</p><figcaption>C</figcaption></figure>",
            1,
        ),
        (
            "<figure><p>F</p><figcaption role=main>C</figcaption></figure>",
            0,
        ),
        (
            "<table><caption role=navigation>Cap</caption><tr><td>1</td><td>2</td></tr>\
             <tr><td>3</td><td>4</td></tr></table>",
            0,
        ),
        (
            "<table><thead role=banner><tr><th>H</th><th>I</th></tr></thead>\
             <tbody role=main><tr role=navigation><td>1</td><td>2</td></tr></tbody></table>",
            0,
        ),
        (
            "<address role=contentinfo>Street<br>Town</address><p>x</p>",
            1,
        ),
        ("<p>a</p><hr role=navigation><p>b</p>", 1),
        ("<form role=search>Find <b>it</b></form>", 1),
        ("<div role=main><h2>H</h2><ul><li>a</li></ul></div>", 1),
        // In cells: the layout read of the table does not change.
        (
            "<table><tr><td><ul role=navigation><li>a</li></ul><p>x</p></td><td>y</td></tr>\
             </table>",
            1,
        ),
        (
            "<table><tr><td><nav><h2>N</h2><p>p</p></nav></td><td>y</td></tr></table>",
            1,
        ),
        // Two rows, two columns, no marks: only block structure in a cell (read through the
        // region) makes the table layout.
        (
            "<table><tr><td><nav><ul><li>a</li></ul></nav><p>x</p></td><td>y</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>",
            1,
        ),
        (
            "<table><tr><td><nav><div role=search><ul><li>a</li></ul></div></nav><p>x</p></td>\
             <td>y</td></tr><tr><td>c</td><td>d</td></tr></table>",
            2,
        ),
        (
            "<table><tr><td><nav><table><tr><td>a</td></tr><tr><td>b</td></tr></table></nav>\
             </td><td>y</td></tr><tr><td>c</td><td>d</td></tr></table>",
            1,
        ),
        // A list alone in a cell keeps a data table: the region is flattened with the cell.
        (
            "<table><tr><td><nav><ul><li>a</li><li>b</li></ul></nav></td><td>y</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>",
            0,
        ),
        (
            "<table><tr><td><form role=search>q</form></td><td>z</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>",
            1,
        ),
        (
            "<table><tr><td>w<table role=main><tr><td>a</td><td>b</td></tr></table></td>\
             <td>c</td></tr></table>",
            1,
        ),
        (
            "<table><tr><th>H</th><th>I</th></tr><tr><td><nav>n</nav></td><td>2</td></tr>\
             </table>",
            0,
        ),
        // Inline elements open across the region.
        ("<a href=x>t<ul role=navigation><li>A</li></ul>u</a>", 1),
        ("<b>x<div role=main>y</div>z</b>", 1),
    ];
    for (page, want) in cases {
        let off = walked(page, false);
        let on = walked(page, true);
        assert_eq!(regions(&on.blocks), want, "regions in {page}");
        assert_eq!(unwrap(on.blocks), off.blocks, "{page}");
        assert_eq!(shared(&on.facts), shared(&off.facts), "{page}");
    }
}

/// The regions read equals the read without regions apart from the wrapping.
fn same_read(page: &str) {
    let off = walked(page, false);
    let on = walked(page, true);
    assert_eq!(unwrap(on.blocks), off.blocks, "{page}");
    assert_eq!(shared(&on.facts), shared(&off.facts), "{page}");
}

/// A probe shape of the review: the regions it opens, and the read without regions apart
/// from the wrapping.
fn probe(page: &str, want: usize) {
    assert_eq!(regions(&walked(page, true).blocks), want, "{page}");
    same_read(page);
}

#[test]
fn a_navigation_list_stays_a_list() {
    probe("<ul role=navigation><li>A</li><li>B</li></ul>", 1);
}

#[test]
fn a_main_table_stays_a_table() {
    probe(
        "<table role=main><tr><th>H</th><th>I</th></tr><tr><td>1</td><td>2</td></tr></table>",
        1,
    );
}

#[test]
fn a_main_cell_stays_in_its_column() {
    probe(
        "<table><tr><th>H</th><th>I</th></tr><tr><td role=main>1</td><td>2</td></tr></table>",
        0,
    );
}

#[test]
fn a_navigation_item_stays_an_item() {
    probe(
        "<ol><li>one</li><li role=navigation>two</li><li>three</li></ol>",
        0,
    );
}

#[test]
fn a_banner_heading_stays_a_heading() {
    probe("<h1 role=banner>Title</h1><p>Text</p>", 1);
}

#[test]
fn a_region_at_the_depth_cap_keeps_the_read() {
    // Some of these depths put the nav at the cap with its content flat below it.
    let body = "<nav><p>a</p><ul><li>b</li><li>c</li></ul><p>d</p></nav>";
    let in_cell =
        format!("<table><tr><td>{body}</td><td>y</td></tr><tr><td>c</td><td>d</td></tr></table>");
    let mut seen = (false, false);
    for depth in 246..=260 {
        let open = "<div>".repeat(depth);
        same_read(&format!("{open}{body}"));
        same_read(&format!("{open}{in_cell}"));
        let w = walked(&format!("{open}{body}"), true);
        seen.0 |= regions(&w.blocks) == 1;
        seen.1 |= w.facts.landmarks_in_place == 1;
    }
    // The range spans the cap: the nav opens a region above it and is read in place below.
    assert_eq!(seen, (true, true));
}

#[test]
fn a_region_in_a_cell_keeps_marked_values() {
    // A data table: the value is the cell's sort key.
    same_read(
        "<table><tr><th>K</th><th>V</th></tr><tr><td>a</td>\
         <td><nav><data value=5>five</data></nav></td></tr>\
         <tr><td>b</td><td><data value=7>seven</data></td></tr></table>",
    );
    // A layout table inside a region inside a cell of a layout table: the value is written.
    same_read(
        "<table><tr><td><nav><table><tr><td><data value=5>five</data></td></tr>\
         <tr><td>x</td></tr></table></nav></td><td>y</td></tr>\
         <tr><td>c</td><td>d</td></tr></table>",
    );
    same_read(
        "<table><tr><td><nav><data value=5>five</data><h2>H</h2></nav></td><td>y</td></tr>\
         <tr><td>c</td><td><data value=6>six</data></td></tr></table>",
    );
}

#[test]
fn a_region_in_a_one_row_layout_table_stays_a_block() {
    // Without regions the cells of a one-row layout table join into one line. A region is a
    // block of its own, so its text is not joined with the next cell's.
    let w = walked(
        "<table><tr><td><form role=search>q</form></td><td>z</td></tr></table>",
        true,
    );
    let text = format!("{:?}", w.blocks);
    assert!(
        matches!(
            w.blocks.as_slice(),
            [
                HBlock::Region {
                    kind: LandmarkKind::Search,
                    ..
                },
                HBlock::Paragraph { .. }
            ]
        ),
        "{text}"
    );
}

#[test]
fn a_region_names_each_id_once() {
    let page = "<ul role=navigation id=navx><li>A</li></ul>\
        <aside id=asidey><p>S</p></aside><nav id=navz>N</nav>\
        <table role=main id=tablew><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>";
    let w = walked(page, true);
    let text = format!("{:?}", w.blocks);
    for id in ["navx", "asidey", "navz", "tablew"] {
        assert_eq!(
            text.matches(&format!("\"{id}\"")).count(),
            1,
            "{id} in {text}"
        );
    }
    // The aside is the region itself and keeps its id there.
    assert!(
        w.blocks
            .iter()
            .any(|b| matches!(b, HBlock::Region { id: Some(i), .. } if i == "asidey"))
    );
}

#[test]
fn header_and_footer_scoping_follows_every_sectioning_ancestor() {
    let page = "<body><aside><header id=a>A</header></aside>\
        <main><footer id=m>M</footer></main><nav><header id=n>N</header></nav>\
        <article><div role=banner id=rb>B</div></article>\
        <div role=region><header id=rr>R</header></div>\
        <div role=Article><header id=ra>R</header></div>\
        <div role='x article'><header id=rx>R</header></div>\
        <div role=navigation><footer id=rn>F</footer></div></body>";
    assert_eq!(kind(page, "a"), None);
    assert_eq!(kind(page, "m"), None);
    assert_eq!(kind(page, "n"), None);
    // An explicit role is taken as written.
    assert_eq!(kind(page, "rb"), Some(LandmarkKind::Banner));
    // Roles scope as their elements do, read like any role (case and fallback tokens).
    assert_eq!(kind(page, "rr"), None);
    assert_eq!(kind(page, "ra"), None);
    assert_eq!(kind(page, "rx"), None);
    assert_eq!(kind(page, "rn"), None);
}

#[test]
fn aside_scoping_follows_main_article_and_section() {
    let page = "<body><section><aside id=s>S</aside></section>\
        <main><div role=complementary id=cm>C</div></main>\
        <div role=complementary id=cb>C</div>\
        <div role=main><aside id=rm>A</aside></div></body>";
    assert_eq!(kind(page, "s"), None);
    assert_eq!(kind(page, "cm"), None);
    assert_eq!(kind(page, "cb"), Some(LandmarkKind::Complementary));
    assert_eq!(kind(page, "rm"), None);
}

#[test]
fn the_first_valid_role_decides() {
    let page = "<nav id=a role=presentation>Links</nav><aside id=b role=note>N</aside>\
        <header id=c role=none>H</header><div id=d role='list navigation'>L</div>\
        <nav id=e role=region>R</nav><nav id=f role=doc-toc>T</nav>\
        <nav id=g role=presentation aria-label=Menu>M</nav>\
        <div id=h role='bogus navigation'>B</div><main id=i role=MAIN>M</main>\
        <dialog id=j open role=navigation>D</dialog><dialog id=k role=navigation>D</dialog>\
        <div id=l role=form>F</div>";
    assert_eq!(kind(page, "a"), None);
    assert_eq!(kind(page, "b"), None);
    assert_eq!(kind(page, "c"), None);
    assert_eq!(kind(page, "d"), None);
    assert_eq!(kind(page, "e"), None);
    // DPUB and graphics roles are valid roles that are no landmark here: read in place.
    assert_eq!(kind(page, "f"), None);
    // `presentation` with a global ARIA attribute is ignored (ARIA's conflict rule): the
    // element decides.
    assert_eq!(kind(page, "g"), Some(LandmarkKind::Navigation));
    assert_eq!(kind(page, "h"), Some(LandmarkKind::Navigation));
    assert_eq!(kind(page, "i"), Some(LandmarkKind::Main));
    assert_eq!(kind(page, "j"), Some(LandmarkKind::Navigation));
    // A closed dialog is not shown.
    assert_eq!(kind(page, "k"), None);
    assert_eq!(kind(page, "l"), None);
}

#[test]
fn labels_fold_and_pick_the_first_element_of_an_id() {
    let page = format!(
        "<h2 id=h>{}Menu</h2><span id=d>First</span><span id=d>Second</span>\
         <nav id=a aria-labelledby=h></nav><nav id=b aria-labelledby=d></nav>\
         <nav id=c aria-labelledby=missing aria-label=Fallback></nav>",
        " ".repeat(250)
    );
    let t = tree(&page);
    let label = |id: &str| landmark(&t, by_id(&t, id)).unwrap().1;
    // White space is folded before the cap is counted: nothing was cut.
    assert_eq!(label("a").as_deref(), Some("Menu"));
    assert_eq!(label("b").as_deref(), Some("First"));
    // No target text: the aria-label is the name.
    assert_eq!(label("c").as_deref(), Some("Fallback"));
}

#[test]
fn a_main_hidden_by_a_style_sheet_is_no_landmark_for_the_page() {
    let page = "<main id=m class=gone>Old</main><main id=v>Shown</main>";
    let t = tree(page);
    let sheet = ScopedSheet {
        sheet: style_sheet(".gone { display: none }", &Caps::default()).0,
        scope: None,
        noframes: false,
    };
    let h = hidden(&t, &[sheet], &|_| false);
    let mut l = Landmarks::new(&t, &h);
    assert_eq!(l.classify(by_id(&t, "m")), None);
    assert_eq!(
        l.classify(by_id(&t, "v")).map(|(k, _)| k),
        Some(LandmarkKind::Main)
    );
    // The free function knows no style sheets: it reads the element's own cues only.
    assert_eq!(kind(page, "m"), Some(LandmarkKind::Main));
}

#[test]
fn the_free_function_reads_hiding_as_the_hidden_check_does() {
    let page = "<body><div hidden><main id=a>A</main></div>\
        <div hidden=until-found><main id=b>B</main></div>\
        <div style='display:none'><main id=c>C</main></div>\
        <dialog><main id=d>D</main></dialog><dialog open><main id=e>E</main></dialog>\
        <noscript><main id=f>F</main></noscript>\
        <section style='visibility:hidden'><main id=g>G</main></section>\
        <main id=h>H</main></body>";
    let t = tree(page);
    let h = hidden(&t, &[], &|_| false);
    for id in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        let n = by_id(&t, id);
        assert_eq!(
            landmark(&t, n).is_none(),
            h.is_hidden(n),
            "main {id}: free function and hidden check differ"
        );
    }
    // Cues on `html` and `body` are not read (a script's anti-flicker pattern).
    let page = "<html style='display:none'><body hidden><main id=m>M</main></body></html>";
    assert_eq!(kind(page, "m"), Some(LandmarkKind::Main));
}

/// Steps of a regions walk of `html`, when the build counts them.
fn walk_steps(html: &str) -> Option<u64> {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    let before = work_steps()?;
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions { regions: true },
        &Caps::default(),
        &mut || true,
    );
    Some(work_steps()? - before)
}

/// Twice the input takes about twice the steps (a square would take four times).
fn linear(page: impl Fn(usize) -> String, steps: impl Fn(&str) -> Option<u64>) {
    let (small, large) = (page(1000), page(2000));
    if let (Some(s), Some(l)) = (steps(&small), steps(&large)) {
        assert!(s > 0);
        assert!(l <= s * 3, "{s} {l}");
    }
}

#[test]
fn labels_of_many_regions_naming_one_large_element_take_linear_work() {
    // Each shape grows the target with the number of regions that name it.
    let empty = |n: usize| {
        format!(
            "<div id=big>{}</div>{}",
            "<i></i>".repeat(n),
            "<nav aria-labelledby=big>x</nav>".repeat(n)
        )
    };
    let text = |n: usize| {
        format!(
            "<div id=big>{}</div>{}",
            "a".repeat(200 * n),
            "<nav aria-labelledby=big>x</nav>".repeat(n)
        )
    };
    let space = |n: usize| {
        format!(
            "<div id=big>{}a</div>{}",
            " ".repeat(200 * n),
            "<nav aria-labelledby=big>x</nav>".repeat(n)
        )
    };
    linear(empty, walk_steps);
    linear(text, walk_steps);
    linear(space, walk_steps);
}

#[test]
fn a_long_role_on_an_ancestor_is_read_once() {
    let page = |n: usize| {
        format!(
            "<div role='{}'>{}</div>",
            "x ".repeat(10 * n),
            "<aside>a</aside>".repeat(n)
        )
    };
    linear(page, walk_steps);
}

#[test]
fn the_free_function_takes_work_by_the_depth_of_the_element() {
    let page = |n: usize| "<main>m</main>".repeat(n);
    let steps = |html: &str| {
        let t = tree(html);
        let mains: Vec<NodeId> = (0..t.len() as u32)
            .map(NodeId)
            .filter(|&n| t.element(n).is_some_and(|e| e.local == "main"))
            .collect();
        let before = work_steps()?;
        for m in mains {
            assert!(landmark(&t, m).is_some());
        }
        Some(work_steps()? - before)
    };
    linear(page, steps);
}

#[test]
fn nested_layout_tables_with_landmark_roles_are_read_in_linear_work() {
    let page = |n: usize| {
        format!(
            "<body>{}{}",
            "<table><tr><td>x<table role=navigation><tr><td>".repeat(n),
            "</td></tr></table>y</td></tr></table>".repeat(n)
        )
    };
    for n in [5, 20] {
        let p = page(n);
        assert_eq!(unwrap(walked(&p, true).blocks), walked(&p, false).blocks);
    }
    let (small, large) = (page(20), page(100));
    if let (Some(s), Some(l)) = (walk_steps(&small), walk_steps(&large)) {
        assert!(l <= s * 6, "{s} {l}");
    }
}

fn label_of(html: &str) -> Option<String> {
    let t = tree(html);
    landmark(&t, by_id(&t, "n")).unwrap().1
}

#[test]
fn a_label_holds_label_chars_characters() {
    let full = "a".repeat(LABEL_CHARS);
    let over = "a".repeat(LABEL_CHARS + 1);
    let cut = format!("{full}...");
    assert_eq!(
        label_of(&format!("<nav id=n aria-label='{full}'></nav>")),
        Some(full.clone())
    );
    assert_eq!(
        label_of(&format!("<nav id=n aria-label='{over}'></nav>")),
        Some(cut.clone())
    );
    assert_eq!(
        label_of(&format!(
            "<p id=t>{full}</p><nav id=n aria-labelledby=t></nav>"
        )),
        Some(full.clone())
    );
    assert_eq!(
        label_of(&format!(
            "<p id=t>{over}</p><nav id=n aria-labelledby=t></nav>"
        )),
        Some(cut)
    );
}

#[test]
fn a_label_reads_label_targets_targets() {
    let page = |n: usize| {
        let targets: String = (0..n).map(|i| format!("<i id=t{i}>w{i}</i>")).collect();
        let refs: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        format!(
            "{targets}<nav id=n aria-labelledby='{}'></nav>",
            refs.join(" ")
        )
    };
    let last = format!("w{}", LABEL_TARGETS - 1);
    let l = label_of(&page(LABEL_TARGETS)).unwrap();
    assert!(l.ends_with(&last), "{l}");
    let l = label_of(&page(LABEL_TARGETS + 1)).unwrap();
    assert!(l.ends_with(&last), "{l}");
    assert!(!l.contains(&format!("w{LABEL_TARGETS}")), "{l}");
}

#[test]
fn a_label_target_is_read_within_label_read() {
    // The target element and its text node take one unit each; each byte of text one more.
    let target = |spaces: usize| {
        format!(
            "<div id=t>{}ab</div><nav id=n aria-labelledby=t></nav>",
            " ".repeat(spaces)
        )
    };
    assert_eq!(label_of(&target(LABEL_READ - 4)).as_deref(), Some("ab"));
    assert_eq!(label_of(&target(LABEL_READ - 3)).as_deref(), Some("a..."));
    // An aria-label: each byte one unit.
    let own = |spaces: usize| format!("<nav id=n aria-label='{}a'></nav>", " ".repeat(spaces));
    assert_eq!(label_of(&own(LABEL_READ - 1)).as_deref(), Some("a"));
    assert_eq!(label_of(&own(LABEL_READ)), None);
}

#[test]
fn landmarks_read_in_place_are_counted() {
    let count = |page: &str| {
        let w = walked(page, true);
        (w.facts.landmarks_in_place, w.facts.mains_in_place)
    };
    assert_eq!(
        count("<table><tr><td role=main>1</td><td>2</td></tr></table>"),
        (1, 1)
    );
    assert_eq!(count("<ol><li role=navigation>x</li></ol>"), (1, 0));
    assert_eq!(count("<h2>T <div role=navigation>x</div></h2>"), (1, 0));
    assert_eq!(count("<pre>a<div role=main>b</div></pre>"), (1, 1));
    assert_eq!(count("<main>m</main><nav>n</nav>"), (0, 0));
    // A main below the depth cap: no region opens there.
    let deep = format!("{}<main>m</main>", "<div>".repeat(300));
    assert_eq!(count(&deep), (1, 1));
    let w = walked(&deep, true);
    assert_eq!(regions(&w.blocks), 0);
    assert!(format!("{:?}", w.blocks).contains("\"m\""));
    // Without regions nothing is counted.
    let w = walked("<table><tr><td role=main>1</td></tr></table>", false);
    assert_eq!((w.facts.landmarks_in_place, w.facts.mains_in_place), (0, 0));
}

/// The kinds of the top-level blocks. A region of an `aside` element reads as the `Aside` it
/// replaces. The test pages give every `aside` an id and no other landmark one: an aside's
/// region carries the aside's id, a wrapping region never has an id of its own (its element
/// keeps it). So only a region with an id reads as "Aside"; any other region, a
/// `role="complementary"` one too, gives the kinds of its blocks, and a wrong region type
/// shows.
fn kinds(blocks: &[HBlock], out: &mut Vec<&'static str>) {
    for b in blocks {
        match b {
            HBlock::Region { id: Some(_), .. } => out.push("Aside"),
            HBlock::Region { blocks, .. } => kinds(blocks, out),
            HBlock::Aside { .. } => out.push("Aside"),
            HBlock::Paragraph { .. } => out.push("P"),
            HBlock::List { .. } => out.push("List"),
            HBlock::Table(_) => out.push("Table"),
            _ => out.push("Other"),
        }
    }
}

#[test]
fn an_aside_region_in_a_cell_reads_as_its_aside() {
    let rest = "<td>y</td></tr><tr><td>c</td><td>d</td></tr></table>";
    let pages = [
        format!("<table><tr><td><aside id=s1><ul><li>a</li></ul></aside><p>x</p></td>{rest}"),
        format!(
            "<table><tr><td><aside id=s1><table><tr><td>a</td></tr><tr><td>b</td></tr></table>\
             </aside></td>{rest}"
        ),
        format!(
            "<table><tr><td><ul><li>a</li></ul><aside id=s1><ul><li>b</li></ul></aside></td>{rest}"
        ),
        format!(
            "<table><tr><td><aside id=s1><p>a</p></aside><aside id=s2><ul><li>b</li></ul>\
             </aside></td>{rest}"
        ),
        // A complementary region that wraps a list is no aside: it reads as its list.
        format!("<table><tr><td><div role=complementary><ul><li>a</li></ul></div></td>{rest}"),
    ];
    // Each page is checked and reported on its own, so a failure names every page that reads
    // differently, not only the first.
    let differ: Vec<String> = pages
        .iter()
        .enumerate()
        .filter_map(|(n, page)| {
            let (mut on, mut off) = (Vec::new(), Vec::new());
            kinds(&walked(page, true).blocks, &mut on);
            kinds(&walked(page, false).blocks, &mut off);
            (on != off).then(|| format!("page {n}: on {on:?}, off {off:?}"))
        })
        .collect();
    assert!(differ.is_empty(), "{differ:#?}");
}

#[test]
fn a_landmark_on_an_inline_element_is_counted() {
    let count = |page: &str| {
        let w = walked(page, true);
        (w.facts.landmarks_in_place, w.facts.mains_in_place)
    };
    assert_eq!(count("<span role=main>x</span>"), (1, 1));
    assert_eq!(count("<my-app role=main><p>x</p></my-app>"), (1, 1));
    assert_eq!(count("<div><span role=navigation>n</span></div>"), (1, 0));
    assert_eq!(count("<main>m</main><span role=main>z</span>"), (1, 1));
    assert_eq!(count("<span>x</span><my-app><p>y</p></my-app>"), (0, 0));
}

#[test]
fn an_empty_landmark_gives_a_region_only_for_its_id() {
    let w = walked("<nav aria-label=Menu></nav><p>after</p>", true);
    assert_eq!(regions(&w.blocks), 0);
    let w = walked("<div role=main id=d></div><p>after</p>", true);
    assert!(
        matches!(w.blocks.first(), Some(HBlock::Region { blocks, .. })
            if format!("{blocks:?}").contains("Id(\"d\")") && blocks.len() == 1),
        "{:?}",
        w.blocks
    );
    // An empty aside gives its id as a paragraph, as an empty Aside does.
    let w = walked("<aside id=a></aside><p>after</p>", true);
    assert_eq!(regions(&w.blocks), 0);
    assert!(format!("{:?}", w.blocks).contains("Id(\"a\")"));
}

#[test]
fn a_landmark_role_on_html_or_body_is_a_region() {
    // The page's root and body open regions as any block element does: one each, never
    // counted as read in place, so a `main` role there is the page's main content.
    let read = |page: &str| {
        let w = walked(page, true);
        assert!(format!("{:?}", w.blocks).contains("\"x\""), "{page}");
        let kinds: Vec<LandmarkKind> = w
            .blocks
            .iter()
            .filter_map(|b| match b {
                HBlock::Region { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect();
        (
            kinds,
            regions(&w.blocks),
            w.facts.landmarks_in_place,
            w.facts.mains_in_place,
        )
    };
    use LandmarkKind::{Main, Navigation};
    assert_eq!(read("<body role=main>x</body>"), (vec![Main], 1, 0, 0));
    assert_eq!(
        read("<body role=main><p>x</p></body>"),
        (vec![Main], 1, 0, 0)
    );
    assert_eq!(read("<html role=main>x</html>"), (vec![Main], 1, 0, 0));
    assert_eq!(
        read("<html role=main><body role=main><p>x</p></body></html>"),
        (vec![Main], 2, 0, 0)
    );
    assert_eq!(
        read("<body role=navigation><p>x</p></body>"),
        (vec![Navigation], 1, 0, 0)
    );
    assert_eq!(read("<body><p>x</p></body>"), (vec![], 0, 0, 0));
}

#[test]
fn a_landmark_role_on_a_void_or_replaced_element_is_not_counted() {
    let count = |page: &str| {
        let w = walked(page, true);
        (w.facts.landmarks_in_place, w.facts.mains_in_place)
    };
    assert_eq!(count("<p>a <img role=main alt=pic> b</p>"), (0, 0), "img");
    assert_eq!(count("<p><input role=search></p>"), (0, 0), "input");
    assert_eq!(count("<select role=navigation></select>"), (0, 0), "select");
    assert_eq!(
        count("<textarea role=main>t</textarea>"),
        (0, 0),
        "textarea"
    );
    assert_eq!(count("<p>a<br role=main>b</p>"), (0, 0), "br");
    assert_eq!(count("<p>a <hr role=navigation></p>"), (0, 0), "hr");
    // One real main and an `img role=main`: one main, all of it a region.
    let w = walked("<main><p>m</p></main><img role=main alt=pic>", true);
    assert_eq!((w.facts.landmarks_in_place, w.facts.mains_in_place), (0, 0));
    assert_eq!(regions(&w.blocks), 1);
    // An element with content still counts.
    assert_eq!(count("<p><a role=navigation href=x>n</a></p>"), (1, 0), "a");
}

#[test]
fn a_landmark_role_on_an_embedded_element_is_not_counted() {
    let count = |page: &str| {
        let w = walked(page, true);
        (w.facts.landmarks_in_place, w.facts.mains_in_place)
    };
    // Each beside a real main: no second main.
    let main = "<main><p>m</p></main>";
    assert_eq!(
        count(&format!("{main}<video role=main src=x></video>")),
        (0, 0),
        "video"
    );
    assert_eq!(
        count(&format!("{main}<audio role=main src=x></audio>")),
        (0, 0),
        "audio"
    );
    assert_eq!(
        count(&format!("{main}<canvas role=main></canvas>")),
        (0, 0),
        "canvas"
    );
    assert_eq!(
        count(&format!("{main}<object role=main data=x></object>")),
        (0, 0),
        "object"
    );
    assert_eq!(
        count(&format!("{main}<iframe role=main src=x></iframe>")),
        (0, 0),
        "iframe"
    );
}

/// A data table with a header row whose second row holds `cell` in its first cell.
fn data_table(cell: &str) -> String {
    format!("<table><tr><th>A</th><th>B</th></tr><tr><td>{cell}</td><td>y</td></tr></table>")
}

#[test]
fn a_region_flattened_into_a_data_cell_is_counted() {
    let read = |page: &str| {
        let w = walked(page, true);
        assert!(format!("{:?}", w.blocks).contains("\"x\""), "{page}");
        (
            regions(&w.blocks),
            w.facts.landmarks_in_place,
            w.facts.mains_in_place,
        )
    };
    assert_eq!(
        read(&data_table("<main><p>x</p></main>")),
        (0, 1, 1),
        "main"
    );
    assert_eq!(
        read(&data_table("<nav><p>x</p><p>z</p></nav>")),
        (0, 1, 0),
        "nav"
    );
    assert_eq!(
        read(&data_table(
            "<blockquote><main><p>x</p></main></blockquote>"
        )),
        (0, 1, 1),
        "main in a quote"
    );
    assert_eq!(
        read(&data_table("<nav><main><p>x</p></main></nav>")),
        (0, 2, 1),
        "main in a nav"
    );
    // A layout table keeps the region.
    assert_eq!(
        read("<table><tr><td><main><p>x</p></main></td><td><nav><p>n</p></nav></td></tr></table>"),
        (2, 0, 0),
        "layout"
    );
}

#[test]
fn an_empty_main_is_counted() {
    let count = |page: &str| walked(page, true).facts.empty_mains;
    assert_eq!(count("<main></main><p>x</p>"), 1, "empty");
    assert_eq!(
        count("<main>  <!-- c --> </main><p>x</p>"),
        1,
        "white space"
    );
    assert_eq!(count("<div role=main></div>"), 1, "role");
    assert_eq!(
        count("<aside role=main id=a></aside>"),
        1,
        "aside with an id"
    );
    assert_eq!(count("<main><p>m</p></main>"), 0, "content");
    assert_eq!(count("<nav></nav>"), 0, "not a main");
    assert_eq!(walked("<main></main>", false).facts.empty_mains, 0, "off");
}

/// The ids of the first region's top-level paragraphs and lists (their own id and the id
/// marks in their text), and those of the blocks before it.
fn ids_in_and_before(blocks: &[HBlock]) -> (Vec<String>, Vec<String>) {
    let ids = |b: &HBlock| -> Vec<String> {
        match b {
            HBlock::Paragraph { inlines, id, .. } => id
                .iter()
                .cloned()
                .chain(inlines.iter().filter_map(|i| match i {
                    HInline::Id(v) => Some(v.clone()),
                    _ => None,
                }))
                .collect(),
            HBlock::List { id, .. } => id.iter().cloned().collect(),
            _ => Vec::new(),
        }
    };
    let mut before = Vec::new();
    for b in blocks {
        if let HBlock::Region { blocks, .. } = b {
            return (blocks.iter().flat_map(ids).collect(), before);
        }
        before.extend(ids(b));
    }
    panic!("no region: {blocks:?}")
}

#[test]
fn the_id_of_a_wrapper_holding_only_a_region_goes_inside_it() {
    let read = |page: &str| ids_in_and_before(&walked(page, true).blocks);
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        read("<div id=menu><nav aria-label=Site><p>n</p></nav></div><p>x</p>"),
        (s(&["menu"]), s(&[])),
        "one wrapper"
    );
    assert_eq!(
        read("<div id=a>\n <div id=b> <!-- c --><nav><p>n</p></nav></div></div>"),
        (s(&["a", "b"]), s(&[])),
        "two wrappers, white space and a comment"
    );
    assert_eq!(
        read("<div id=foot><footer><ul><li>f</li></ul></footer></div>"),
        (s(&["foot"]), s(&[])),
        "a footer with a list"
    );
    // A wrapper that holds more keeps its id where it is.
    assert_eq!(
        read("<div id=page><nav><p>n</p></nav><p>x</p></div>"),
        (s(&[]), s(&["page"])),
        "more content"
    );
    assert_eq!(
        read("<div id=page>t<nav><p>n</p></nav></div>"),
        (s(&[]), s(&["page"])),
        "text before"
    );
    // An anchor before the region is no wrapper: it stays.
    assert_eq!(
        read("<a name=menu></a><nav><p>n</p></nav>"),
        (s(&[]), s(&["menu"])),
        "an anchor before"
    );
    assert_eq!(
        read("<a name=top></a><div id=menu><nav><p>n</p></nav></div>"),
        (s(&["menu"]), s(&["top"])),
        "an anchor and a wrapper"
    );
    // Without regions the ids read as before.
    let w = walked("<div id=menu><nav><p>n</p></nav></div>", false);
    assert!(
        matches!(&w.blocks[0], HBlock::Paragraph { inlines, .. }
            if inlines == &[HInline::Id("menu".into())]),
        "{:?}",
        w.blocks
    );
}

/// `n` wrappers `div id=w<k>` around a nav.
fn wrapped(n: usize) -> String {
    let open: String = (0..n).map(|k| format!("<div id=w{k}>")).collect();
    format!("{open}<nav><p>n</p></nav>{}<p>x</p>", "</div>".repeat(n))
}

#[test]
fn wrapper_ids_are_read_through_at_most_wrapper_depth_levels() {
    let ids = |n: usize| ids_in_and_before(&walked(&wrapped(n), true).blocks);
    let names = |r: std::ops::Range<usize>| r.map(|k| format!("w{k}")).collect::<Vec<_>>();
    // At the limit every wrapper id goes into the region.
    assert_eq!(ids(WRAPPER_DEPTH), (names(0..WRAPPER_DEPTH), vec![]));
    // One level more: the outermost id stays before it, as without the look-ahead.
    assert_eq!(
        ids(WRAPPER_DEPTH + 1),
        (names(1..WRAPPER_DEPTH + 1), names(0..1))
    );
}

#[test]
fn a_wrapper_holds_at_most_wrapper_siblings_other_children() {
    let page = |hidden: usize| {
        format!(
            "<div id=w>{}<nav><p>n</p></nav></div><p>x</p>",
            "<span hidden>h</span>".repeat(hidden)
        )
    };
    let ids = |n: usize| ids_in_and_before(&walked(&page(n), true).blocks);
    let w = || vec!["w".to_string()];
    assert_eq!(ids(WRAPPER_SIBLINGS), (w(), vec![]), "at the limit");
    assert_eq!(ids(WRAPPER_SIBLINGS + 1), (vec![], w()), "one more");
    // After the region too.
    let after = |hidden: usize| {
        format!(
            "<div id=w><nav><p>n</p></nav>{}</div><p>x</p>",
            "<span hidden>h</span>".repeat(hidden)
        )
    };
    let ids = |n: usize| ids_in_and_before(&walked(&after(n), true).blocks);
    assert_eq!(ids(WRAPPER_SIBLINGS), (w(), vec![]), "after, at the limit");
    assert_eq!(ids(WRAPPER_SIBLINGS + 1), (vec![], w()), "after, one more");
}

#[test]
fn ids_before_a_container_are_not_carried_through_it() {
    // A quote, a figure, details or a list item opens a container of its own: ids before it
    // and around it stay before it, as without regions. (A one-cell layout table is unwrapped
    // and places its ids at the region as before this look-ahead; its landing is pinned in the
    // rezzer-html chrome tests.)
    for page in [
        "<a name=x></a><blockquote><nav><p>n</p></nav></blockquote>",
        "<a name=x></a><figure><nav><p>n</p></nav></figure>",
        "<a name=x></a><details open><nav><p>n</p></nav></details>",
        "<a name=x></a><ul><li><nav><p>n</p></nav></li></ul>",
        "<div id=x><blockquote><nav><p>n</p></nav></blockquote></div>",
    ] {
        let on = walked(page, true);
        let off = walked(page, false);
        assert_eq!(unwrap(on.blocks), off.blocks, "{page}");
    }
}

/// Steps a regions walk adds over the same walk without regions.
fn region_steps(html: &str) -> Option<u64> {
    let t = tree(html);
    let h = hidden(&t, &[], &|_| false);
    let run = |regions: bool| {
        let before = work_steps()?;
        walk(
            &t,
            &h,
            &ControlMap::default(),
            &WalkOptions { regions },
            &Caps::default(),
            &mut || true,
        );
        Some(work_steps()? - before)
    };
    Some(run(true)?.saturating_sub(run(false)?))
}

#[test]
fn nested_landmarks_with_ids_take_linear_work() {
    // Each nav is the only content of the one around it: the climb of each id is capped at
    // `WRAPPER_DEPTH` levels and counted. Measured as the steps the ids add over the same
    // nesting without ids (nested regions cost more than linear steps of their own, bounded by
    // the depth cap; that is not the ids' work).
    let page = |n: usize, ids: bool| {
        let open: String = (0..n)
            .map(|k| {
                if ids {
                    format!("<nav id=n{k}>")
                } else {
                    "<nav>".to_string()
                }
            })
            .collect();
        format!("{open}<p>x</p>{}", "</nav>".repeat(n))
    };
    let added = |n: usize| Some(region_steps(&page(n, true))? - region_steps(&page(n, false))?);
    if let (Some(s), Some(l)) = (added(100), added(200)) {
        assert!(s > 0);
        assert!(l <= s * 3, "{s} {l}");
    }
}

#[test]
fn an_empty_main_in_a_data_cell_reads_as_without_its_id() {
    let facts = |cell: &str| {
        let f = walked(&data_table(cell), true).facts;
        (f.landmarks_in_place, f.mains_in_place, f.empty_mains)
    };
    assert_eq!(facts("x<main id=m></main>"), (0, 0, 1), "with an id");
    assert_eq!(facts("x<main></main>"), (0, 0, 1), "without");
    assert_eq!(
        facts("x<main><nav id=n></nav></main>"),
        (0, 0, 1),
        "an empty nav with an id"
    );
}
