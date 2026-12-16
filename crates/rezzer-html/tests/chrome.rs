// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The chrome move (spec 7.2): the main content first, the page chrome (navigation, header,
//! footer, sidebars) after it in sections; without one main region the chrome is wrapped
//! where it stands.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Anchor, Block, Confidence, Detection, Document, FormatId, Inline, Landmark, LossReason,
    Severity, SourceInfo, plain_text,
};
use rezzer_render::{RenderOptions, split};

fn input<'a>(bytes: &'a [u8], caps: &'a Caps, chrome: Chrome) -> BodyInput<'a> {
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
        chrome,
        extract_assets: false,
        caps,
    }
}

fn read_as(html: &str, chrome: Chrome) -> Body {
    let caps = Caps::default();
    read_body(
        &input(html.as_bytes(), &caps, chrome),
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_as(html, Chrome::Move)
}

/// The blocks as an outline, one line per block, two spaces per level: `section <title>
/// <anchor>`, `h<level> <text>`, `p <text>`, `place <text>` (a paragraph with role `place`),
/// `list` with its items' blocks under it as `- <first block>` lines.
fn outline(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    lines(blocks, 0, &mut out);
    out
}

fn lines(blocks: &[Block], depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    for b in blocks {
        match b {
            Block::Section {
                title,
                anchor,
                blocks,
                ..
            } => {
                out.push(format!(
                    "{pad}section {} {}",
                    title.as_deref().unwrap_or("-"),
                    anchor.as_ref().map_or("-", |a| a.0.as_str())
                ));
                lines(blocks, depth + 1, out);
            }
            Block::Heading { level, inlines, .. } => {
                out.push(format!("{pad}h{level} {}", plain_text(inlines)));
            }
            Block::Paragraph { inlines, role, .. } => {
                let kind = role.as_deref().unwrap_or("p");
                out.push(format!("{pad}{kind} {}", plain_text(inlines)));
            }
            Block::List { items, .. } => {
                out.push(format!("{pad}list"));
                for item in items {
                    let mut inner = Vec::new();
                    lines(item, 0, &mut inner);
                    out.push(format!("{pad}- {}", inner.join(" / ")));
                }
            }
            Block::Callout { title, blocks, .. } => {
                out.push(format!("{pad}callout {}", title.as_deref().unwrap_or("-")));
                lines(blocks, depth + 1, out);
            }
            Block::Quote { blocks, .. } => {
                out.push(format!("{pad}quote"));
                lines(blocks, depth + 1, out);
            }
            // Cell texts only: an id mark in a cell shows nothing.
            Block::Table { rows, .. } => {
                let cells: Vec<String> = rows
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| plain_text(&c.inlines))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .collect();
                out.push(format!("{pad}table {}", cells.join(" / ")));
            }
            other => out.push(format!("{pad}{other:?}")),
        }
    }
}

fn landmark(
    kind: &str,
    label: Option<&str>,
    anchor: Option<&str>,
    place: Option<&str>,
    characters: u64,
) -> Landmark {
    Landmark {
        kind: kind.into(),
        label: label.map(str::to_string),
        anchor: anchor.map(|a| Anchor(a.into())),
        moved: place.is_some() || anchor == Some("chrome:outside"),
        place: place.map(str::to_string),
        characters,
        section: None,
    }
}

/// The landmarks without their section anchors (pinned on their own).
fn plain(body: &Body) -> Vec<Landmark> {
    body.page
        .landmarks
        .iter()
        .map(|l| Landmark {
            section: None,
            ..l.clone()
        })
        .collect()
}

/// Each landmark's reserved name and its section anchor.
fn sections(body: &Body) -> Vec<(String, String)> {
    body.page
        .landmarks
        .iter()
        .map(|l| {
            let a = |x: &Option<Anchor>| x.as_ref().map(|a| a.0.clone()).unwrap_or_default();
            (a(&l.anchor), a(&l.section))
        })
        .collect()
}

const BEFORE: &str = "Before the main content";
const AFTER: &str = "After the main content";

#[test]
fn one_main_moves_chrome_after_it_in_page_order() {
    let page = "<body><header aria-label=Top><p>Site</p></header>\
        <nav aria-label=\"Main menu\"><ul><li>Home</li><li>About</li></ul></nav>\
        <div><p>Loose</p></div>\
        <main><h1>Title</h1><p>Body text</p></main>\
        <aside><p>Side</p></aside>\
        <footer><p>Legal</p></footer></body>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        [
            "h1 Title",
            "p Body text",
            "section Outside the main content h:outside-the-main-content",
            "  section Banner: Top h:banner-top",
            "    place Before the main content",
            "    p Site",
            "  section Navigation: Main menu h:navigation-main-menu",
            "    place Before the main content",
            "    list",
            "    - p Home",
            "    - p About",
            "  section Other content outside the main region \
             h:other-content-outside-the-main-region",
            "    place Before the main content",
            "    p Loose",
            "  section Sidebar h:sidebar",
            "    place After the main content",
            "    p Side",
            "  section Footer h:footer",
            "    place After the main content",
            "    p Legal",
        ],
        "{:#?}",
        body.blocks
    );
    assert_eq!(
        plain(&body),
        [
            landmark("outside", None, Some("chrome:outside"), None, 27),
            landmark("header", Some("Top"), Some("chrome:1"), Some(BEFORE), 4),
            landmark(
                "navigation",
                Some("Main menu"),
                Some("chrome:2"),
                Some(BEFORE),
                9
            ),
            landmark("other", None, Some("chrome:3"), Some(BEFORE), 5),
            landmark("main", None, None, None, 14),
            landmark("aside", None, Some("chrome:4"), Some(AFTER), 4),
            landmark("footer", None, Some("chrome:5"), Some(AFTER), 5),
        ]
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn no_main_wraps_regions_in_place() {
    let page = "<body><nav aria-label=Menu><ul><li>a</li></ul></nav>\
        <h1>T</h1><p>x</p><footer><p>f</p></footer></body>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        [
            "section Navigation: Menu h:navigation-menu",
            "  list",
            "  - p a",
            "h1 T",
            "p x",
            "section Footer h:footer",
            "  p f",
        ],
        "{:#?}",
        body.blocks
    );
    assert_eq!(
        plain(&body),
        [
            landmark("navigation", Some("Menu"), Some("chrome:1"), None, 1),
            landmark("footer", None, Some("chrome:2"), None, 1),
        ]
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn two_mains_move_nothing_with_a_loss() {
    let page = "<body><nav><p>n</p></nav><main><p>a</p></main><main><p>b</p></main></body>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        ["section Navigation h:navigation", "  p n", "p a", "p b"],
        "{:#?}",
        body.blocks
    );
    let mains: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("main region"))
        .collect();
    assert_eq!(mains.len(), 1, "{:?}", body.losses);
    assert_eq!(
        (mains[0].why, mains[0].severity),
        (LossReason::Uncertain, Severity::Info)
    );
    assert_eq!(
        mains[0].what,
        "the page has 2 main regions; none is taken as the main content"
    );
    assert_eq!(body.losses.len(), 1, "{:?}", body.losses);
    assert_eq!(
        plain(&body),
        [
            landmark("navigation", None, Some("chrome:1"), None, 1),
            landmark("main", None, None, None, 1),
            landmark("main", None, None, None, 1),
        ]
    );
}

#[test]
fn a_main_read_in_place_moves_nothing_with_a_loss() {
    // A `main` role on a list item is read in place: the main content cannot be told apart.
    let body = read("<nav><p>n</p></nav><ul><li role=main>x</li></ul>");
    assert_eq!(
        outline(&body.blocks),
        ["section Navigation h:navigation", "  p n", "list", "- p x"],
        "{:#?}",
        body.blocks
    );
    let mains: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("main region"))
        .collect();
    assert_eq!(mains.len(), 1, "{:?}", body.losses);
    assert_eq!(mains[0].why, LossReason::Uncertain);
    assert!(mains[0].what.contains("read in place"), "{}", mains[0].what);
    // A main region next to a main read in place: two mains, nothing moves.
    let body = read("<nav><p>n</p></nav><main><p>a</p></main><span role=main>b</span>");
    assert_eq!(
        outline(&body.blocks),
        ["section Navigation h:navigation", "  p n", "p a", "p b"],
        "{:#?}",
        body.blocks
    );
    assert!(
        body.losses
            .iter()
            .any(|l| l.what.starts_with("the page has 2 main regions")),
        "{:?}",
        body.losses
    );
}

#[test]
fn hidden_main_does_not_count_and_nothing_moves() {
    let page = "<body><nav><p>n</p></nav><main hidden><p>h</p></main><p>x</p></body>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        ["section Navigation h:navigation", "  p n", "p x"],
        "{:#?}",
        body.blocks
    );
    assert!(
        !body.losses.iter().any(|l| l.what.contains("main region")),
        "{:?}",
        body.losses
    );
    // A hidden main next to a shown one: one main, the chrome moves.
    let page = "<body><nav><p>n</p></nav><main hidden><p>h</p></main><main><p>m</p></main></body>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        [
            "p m",
            "section Outside the main content h:outside-the-main-content",
            "  section Navigation h:navigation",
            "    place Before the main content",
            "    p n",
        ],
        "{:#?}",
        body.blocks
    );
}

#[test]
fn chrome_off_keeps_regions_in_place_without_sections() {
    let page = "<body><header><p>Site</p></header><nav><p>n</p></nav>\
        <main><p>m</p></main><footer><p>f</p></footer></body>";
    let body = read_as(page, Chrome::Off);
    assert_eq!(
        outline(&body.blocks),
        ["p Site", "p n", "p m", "p f"],
        "{:#?}",
        body.blocks
    );
    assert!(body.page.landmarks.is_empty(), "{:?}", body.page.landmarks);
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    // With the chrome off no region is read, so a landmark the walk would read in place is no
    // loss either.
    let body = read_as(
        "<ul><li role=main>x</li></ul><span role=navigation>y</span>",
        Chrome::Off,
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn one_main_alone_gives_no_outside_section() {
    let body = read("<main><p>m</p></main>");
    assert_eq!(outline(&body.blocks), ["p m"], "{:#?}", body.blocks);
    assert_eq!(plain(&body), [landmark("main", None, None, None, 1)]);
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn a_main_inside_other_content_moves_nothing_with_a_loss() {
    let body = read("<nav><p>n</p></nav><blockquote><main><p>m</p></main></blockquote>");
    assert_eq!(
        outline(&body.blocks),
        ["section Navigation h:navigation", "  p n", "quote", "  p m"],
        "{:#?}",
        body.blocks
    );
    assert_eq!(body.losses.len(), 1, "{:?}", body.losses);
    assert_eq!(body.losses[0].why, LossReason::Uncertain);
    assert!(
        body.losses[0].what.contains("stands inside other content"),
        "{}",
        body.losses[0].what
    );
}

/// The targets of the links in paragraphs, in output order.
fn targets(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    collect(blocks, &mut |b| {
        if let Block::Paragraph { inlines, .. } = b {
            for i in inlines {
                if let Inline::Link { target, .. } = i {
                    out.push(target.clone());
                }
            }
        }
    });
    out
}

#[test]
fn an_id_at_the_end_of_the_main_content_lands_in_it() {
    // The empty paragraph with the id is the last block of the main content; the chrome
    // section after it in output order is not where the page shows it.
    let page = "<main><h1>A</h1><p><a href=\"#end\">e</a> x</p><p id=end></p></main>\
        <nav><p>n</p></nav>";
    let body = read(page);
    assert_eq!(targets(&body.blocks), ["#a"], "{:#?}", body.blocks);
    // The same at the end of a moved region: the id lands on that region's section.
    let page = "<nav aria-label=One><p>n</p><p id=end></p></nav><nav aria-label=Two><p>o</p>\
        </nav><main><h1>A</h1><p><a href=\"#end\">e</a> x</p></main>";
    let body = read(page);
    assert_eq!(
        targets(&body.blocks),
        ["#navigation-one"],
        "{:#?}",
        body.blocks
    );
}

#[test]
fn content_without_text_outside_main_stays_in_place() {
    // An anchor with no text before the main content shows nothing to move: it stays first,
    // so a link to the top of the page lands on the main content.
    let page = "<a name=top></a><nav><p>n</p></nav><main><h1>A</h1>\
        <p><a href=\"#top\">up</a> x</p></main><hr>";
    let body = read(page);
    assert_eq!(
        outline(&body.blocks),
        [
            "p ",
            "h1 A",
            "p up x",
            "Rule { anchor: None }",
            "section Outside the main content h:outside-the-main-content",
            "  section Navigation h:navigation",
            "    place Before the main content",
            "    p n",
        ],
        "{:#?}",
        body.blocks
    );
    assert_eq!(targets(&body.blocks), ["#a"]);
    let kinds: Vec<&str> = body
        .page
        .landmarks
        .iter()
        .map(|l| l.kind.as_str())
        .collect();
    assert_eq!(kinds, ["outside", "navigation", "main"]);
}

/// Every text run of the blocks (paragraph, heading and cell texts), `place` paragraphs left
/// out, in output order.
fn runs(blocks: &[Block], out: &mut Vec<String>) {
    for b in blocks {
        match b {
            Block::Paragraph { role, .. } if role.as_deref() == Some("place") => {}
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                out.extend(plain_text(inlines).split_whitespace().map(str::to_string));
            }
            Block::Table { rows, .. } => {
                for c in rows.iter().flatten() {
                    out.extend(
                        plain_text(&c.inlines)
                            .split_whitespace()
                            .map(str::to_string),
                    );
                }
            }
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => runs(blocks, out),
            Block::List { items, .. } => items.iter().for_each(|i| runs(i, out)),
            Block::Code { text, .. } => out.extend(text.split_whitespace().map(str::to_string)),
            _ => {}
        }
    }
}

#[test]
fn nothing_is_dropped() {
    // Every word is unique: each must stand exactly once in the moved read, as in the read
    // without the move.
    let page = "<body>\
        <header><p>w01</p><nav aria-label=Inner><ul><li>w02</li></ul></nav></header>\
        <div><p>w03</p><blockquote><p>w04</p><nav><p>w05</p></nav></blockquote></div>\
        <search><p>w06</p></search>\
        <dialog open><p>w07</p></dialog>\
        <main><h1>w08</h1><nav><p>w09</p></nav><aside><p>w10</p></aside>\
        <table><tr><th>w11</th><th>w12</th></tr><tr><td>w13</td><td>w14</td></tr></table>\
        <pre>w15</pre></main>\
        <p>w16</p>\
        <div role=complementary aria-label=Ads><p>w17</p></div>\
        <footer><p>w18</p><div role=navigation><p>w19</p></div></footer>\
        <p>w20</p></body>";
    let all: Vec<String> = (1..=20).map(|n| format!("w{n:02}")).collect();
    let mut off = Vec::new();
    runs(&read_as(page, Chrome::Off).blocks, &mut off);
    assert_eq!(off, all, "the read without the move");
    let moved = read(page);
    let mut on = Vec::new();
    runs(&moved.blocks, &mut on);
    let mut sorted = on.clone();
    sorted.sort();
    assert_eq!(sorted, all, "every run once: {on:?}");
    // The main content first, in page order; the chrome after it, in page order.
    assert_eq!(
        on,
        [
            "w08", "w09", "w10", "w11", "w12", "w13", "w14", "w15", "w01", "w02", "w03", "w04",
            "w05", "w06", "w07", "w16", "w17", "w18", "w19", "w20"
        ]
    );
    let kinds: Vec<&str> = moved
        .page
        .landmarks
        .iter()
        .map(|l| l.kind.as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "outside", "header", "other", "search", "dialog", "main", "other", "aside", "footer",
            "other"
        ]
    );
    assert!(moved.losses.is_empty(), "{:?}", moved.losses);
}

#[test]
fn same_heading_text_in_nav_and_main_lands_on_main() {
    let page = "<body><nav><h2>Contents</h2><ul><li><a href=\"#contents\">Top</a></li></ul></nav>\
        <main><h2 id=contents>Contents</h2><p><a href=\"#contents\">back</a> text</p></main>\
        </body>";
    let body = read(page);
    let mut heads = Vec::new();
    collect(&body.blocks, &mut |b| {
        if let Block::Heading {
            inlines, anchor, ..
        } = b
        {
            heads.push((
                plain_text(inlines),
                anchor.as_ref().map(|a| a.0.clone()).unwrap_or_default(),
            ));
        }
    });
    // In output order the main heading comes first and takes the plain slug.
    assert_eq!(
        heads,
        [
            ("Contents".to_string(), "h:contents".to_string()),
            ("Contents".to_string(), "h:contents-1".to_string()),
        ]
    );
    let mut targets = Vec::new();
    collect(&body.blocks, &mut |b| {
        if let Block::Paragraph { inlines, .. } = b {
            for i in inlines {
                if let Inline::Link { target, .. } = i {
                    targets.push(target.clone());
                }
            }
        }
    });
    assert_eq!(targets, ["#contents", "#contents"]);
}

fn collect<'a>(blocks: &'a [Block], f: &mut dyn FnMut(&'a Block)) {
    for b in blocks {
        f(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => collect(blocks, f),
            Block::List { items, .. } => items.iter().for_each(|i| collect(i, f)),
            _ => {}
        }
    }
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

#[test]
fn link_into_moved_chrome_points_at_its_section_title() {
    let page = format!(
        "<body><nav id=menu aria-label=\"Site menu\"><ul><li>Home</li></ul></nav>\
         <main><h1>Article</h1><p><a href=\"#menu\">the menu</a> {}</p>\
         <h2>More</h2><p>{}</p></main></body>",
        words(6_000),
        words(6_000)
    );
    let body = read(&page);
    let mut targets = Vec::new();
    collect(&body.blocks, &mut |b| {
        if let Block::Paragraph { inlines, .. } = b {
            for i in inlines {
                if let Inline::Link { target, .. } = i {
                    targets.push(target.clone());
                }
            }
        }
    });
    assert_eq!(targets, ["#navigation-site-menu"], "{:#?}", body.blocks);
    // Through the splitter: the link points at the part that holds the chrome section.
    let opts = RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    };
    let units =
        split(&doc(body.blocks), &opts, 2_500, "page").expect("the document is over the part size");
    let menu = units
        .iter()
        .find(|u| u.markdown.contains("Navigation: Site menu"))
        .expect("a part holds the chrome section");
    assert_ne!(menu.file, units[0].file, "the chrome is in its own part");
    assert!(
        units[0].markdown.contains(&format!(
            "[the menu]({}.md#navigation-site-menu)",
            menu.file
        )),
        "{}",
        units[0].markdown
    );
}

#[test]
fn the_top_of_the_page_never_lands_in_the_moved_chrome() {
    // The site's heading is in the header and the main content has none: the top of the page
    // is not in the chrome after the move, so `#top` and an id before any heading of the main
    // content stay text.
    let page = "<header><h1>Site</h1></header><main><p><a href=\"#top\">top</a> \
        <a href=\"#x\">x</a> t</p><p id=x>later</p></main><footer><p>f</p></footer>";
    let body = read(page);
    assert!(targets(&body.blocks).is_empty(), "{:#?}", body.blocks);
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    // A heading in the main content is the top.
    let page = "<header><h1>Site</h1></header><main><p><a href=\"#top\">top</a> t</p>\
        <h2>Part</h2></main>";
    assert_eq!(targets(&read(page).blocks), ["#part"]);
    // Without a move the chrome stands at the top of the page: landing on its section is
    // right.
    let page = "<header><h1>Site</h1></header><p><a href=\"#top\">top</a> t</p>";
    assert_eq!(targets(&read(page).blocks), ["#banner"]);
}

#[test]
fn each_landmark_names_its_section() {
    // Two navigation regions and a main heading "Navigation": the slugs take suffixes, and
    // each landmark holds the one its section got.
    let page = "<nav><p>a</p></nav><nav><p>b</p></nav><main><h2>Navigation</h2><p>m</p></main>\
        <footer><p>f</p></footer>";
    let body = read(page);
    assert_eq!(
        sections(&body),
        [
            ("chrome:outside".into(), "h:outside-the-main-content".into()),
            ("chrome:1".into(), "h:navigation-1".into()),
            ("chrome:2".into(), "h:navigation-2".into()),
            (String::new(), String::new()),
            ("chrome:3".into(), "h:footer".into()),
        ]
    );
    // Wrapped in place: the same.
    let body = read("<h2>Navigation</h2><nav><p>a</p></nav><p>x</p>");
    assert_eq!(
        sections(&body),
        [("chrome:1".into(), "h:navigation-1".into())]
    );
}

#[test]
fn a_main_in_a_data_cell_counts_as_a_main() {
    // P1: a main region and a main in a data table cell: two mains, nothing moves.
    let page = "<nav><p>n</p></nav><main><h1>M</h1><p>m</p></main><table><tr><th>A</th>\
        <th>B</th></tr><tr><td><main><p>x</p></main></td><td>y</td></tr></table>";
    let body = read(page);
    assert!(
        body.losses
            .iter()
            .any(|l| l.what == "the page has 2 main regions; none is taken as the main content"),
        "{:?}",
        body.losses
    );
    assert_eq!(outline(&body.blocks)[0], "section Navigation h:navigation");
    // P1b: the only main is in a data cell: read in place.
    let page = "<nav><p>n</p></nav><table><tr><th>A</th><th>B</th></tr><tr><td><main><p>x</p>\
        <p>z</p></main></td><td>y</td></tr></table>";
    let body = read(page);
    let mains: Vec<_> = body
        .losses
        .iter()
        .filter(|l| l.what.contains("main region"))
        .collect();
    assert_eq!(mains.len(), 1, "{:?}", body.losses);
    assert!(mains[0].what.contains("read in place"), "{}", mains[0].what);
}

/// The outline without paragraphs that hold only id marks (an id the page links to).
fn shown(blocks: &[Block]) -> Vec<String> {
    outline(blocks)
        .into_iter()
        .filter(|l| l.trim_end() != "p")
        .collect()
}

const EMPTY: &str = "the page's main region is empty; none is taken as the main content";

#[test]
fn an_empty_main_is_not_the_main_content() {
    // Q3 and Q4: a page shell whose script fills the main content, with and without an id on
    // the main. Both read the same: nothing moves, one loss.
    let with = read(
        "<header><p>Site</p></header><main id=app></main><noscript><p>Enable JS</p></noscript>\
         <footer><p>f</p></footer><p><a href=\"#app\">x</a> y</p>",
    );
    let without = read(
        "<header><p>Site</p></header><main></main><noscript><p>Enable JS</p></noscript>\
         <footer><p>f</p></footer><p>x y</p>",
    );
    assert_eq!(shown(&with.blocks), shown(&without.blocks));
    assert_eq!(
        shown(&with.blocks),
        [
            "section Banner h:banner",
            "  p Site",
            "p Enable JS",
            "section Footer h:footer",
            "  p f",
            "p x y",
        ]
    );
    assert_eq!(plain(&with), plain(&without));
    for body in [&with, &without] {
        let losses: Vec<&str> = body.losses.iter().map(|l| l.what.as_str()).collect();
        assert_eq!(losses, [EMPTY]);
        assert_eq!(body.losses[0].why, LossReason::Uncertain);
    }
    // R1: an `hr role=main` beside a real main shows nothing: it is no second main.
    let body = read("<nav><p>n</p></nav><hr role=main><main><p>m</p></main>");
    assert_eq!(
        outline(&body.blocks),
        [
            "Rule { anchor: None }",
            "p m",
            "section Outside the main content h:outside-the-main-content",
            "  section Navigation h:navigation",
            "    place Before the main content",
            "    p n",
        ],
        "{:#?}",
        body.blocks
    );
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn a_main_inside_the_main_is_a_second_main() {
    let body = read(
        "<nav><p>n</p></nav><main><p>a</p><blockquote><main><p>b</p></main></blockquote></main>",
    );
    assert!(
        body.losses
            .iter()
            .any(|l| l.what == "the page has 2 main regions; none is taken as the main content"),
        "{:?}",
        body.losses
    );
    assert_eq!(outline(&body.blocks)[0], "section Navigation h:navigation");
}

#[test]
fn an_id_before_a_wrapped_region_lands_on_it() {
    // P8: no main; the id of the wrapper stands right before the wrapped section.
    let page = "<h1>T</h1><p>x</p><div id=menu><nav aria-label=Site><p>n</p></nav></div>\
        <p><a href=\"#menu\">m</a> y</p>";
    assert_eq!(targets(&read(page).blocks), ["#navigation-site"]);
    // An anchor right before a wrapped section names it too, as before a heading.
    let page = "<h1>T</h1><p>x</p><a name=menu></a><nav aria-label=Site><p>n</p></nav>\
        <p><a href=\"#menu\">m</a> y</p>";
    assert_eq!(targets(&read(page).blocks), ["#navigation-site"]);
}

#[test]
fn the_id_of_a_wrapper_moves_with_its_region() {
    // P9: the wrapper holds only the nav: its id moves with it.
    let page = "<div id=menu><nav aria-label=Site><p>n</p></nav></div><main><h1>A</h1>\
        <p><a href=\"#menu\">m</a> y</p></main>";
    assert_eq!(targets(&read(page).blocks), ["#navigation-site"]);
    // P9c: after the main content.
    let page = "<main><h1>A</h1><p><a href=\"#foot\">m</a> y</p></main><div id=foot><footer>\
        <p>f</p></footer></div>";
    assert_eq!(targets(&read(page).blocks), ["#footer"]);
    // P3: a wrapper around the whole page stays where it is: the top of the main content.
    let page = "<div id=page><header><p>h</p></header><main><h1>A</h1><p><a href=\"#page\">pg\
        </a> b</p></main><footer><p>f</p></footer></div>";
    assert_eq!(targets(&read(page).blocks), ["#a"]);
    // P9b: an anchor before the nav is not its wrapper (see the chrome module): it stays
    // before the main content.
    let page = "<a name=menu></a><nav aria-label=Site><p>n</p></nav><main><h1>A</h1>\
        <p><a href=\"#menu\">m</a> y</p></main>";
    assert_eq!(targets(&read(page).blocks), ["#a"]);
    // Through the splitter: the link into the moved chrome points at its part.
    let page = format!(
        "<div id=menu><nav aria-label=\"Site menu\"><ul><li>Home</li></ul></nav></div>\
         <main><h1>Article</h1><p><a href=\"#menu\">the menu</a> {}</p>\
         <h2>More</h2><p>{}</p></main>",
        words(6_000),
        words(6_000)
    );
    let body = read(&page);
    let units = split(&doc(body.blocks), &split_opts(), 2_500, "page").expect("split");
    let menu = units
        .iter()
        .find(|u| u.markdown.contains("Navigation: Site menu"))
        .expect("a part holds the chrome section");
    assert!(
        units[0].markdown.contains(&format!(
            "[the menu]({}.md#navigation-site-menu)",
            menu.file
        )),
        "{}",
        units[0].markdown
    );
}

fn split_opts() -> RenderOptions {
    RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    }
}

/// The deepest nesting of sections, quotes, boxes and lists.
fn depth(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => 1 + depth(blocks),
            Block::List { items, .. } => 1 + items.iter().map(|i| depth(i)).max().unwrap_or(0),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn moved_content_stays_within_the_nesting_limit() {
    // 80 nested quotes: the read without the move keeps 64 levels. Moved under two sections
    // (Outside, then its own), it may not nest deeper.
    let q = |open: &str| open.repeat(80);
    for (name, page) in [
        (
            "loose",
            format!(
                "<div>{}<p>q</p>{}</div><main><p>m</p></main>",
                q("<blockquote>"),
                q("</blockquote>")
            ),
        ),
        (
            "nav",
            format!(
                "<nav>{}<p>q</p>{}</nav><main><p>m</p></main>",
                q("<blockquote>"),
                q("</blockquote>")
            ),
        ),
    ] {
        let off = depth(&read_as(&page, Chrome::Off).blocks);
        let moved = read(&page);
        assert!(outline(&moved.blocks)[0] == "p m", "{name}");
        assert!(
            depth(&moved.blocks) <= off,
            "{name}: {} > {off}",
            depth(&moved.blocks)
        );
    }
}

#[test]
fn ids_before_a_container_holding_a_region_land_as_without_regions() {
    // W1 to W9: an anchor or wrapper id before a quote, figure, cell, details or list item
    // that holds a nav lands on the heading before it, with the chrome moved, wrapped or off.
    let pages = [
        (
            "W1",
            "<a name=x></a><blockquote><nav><p>n</p></nav></blockquote>",
        ),
        ("W2", "<a name=x></a><figure><nav><p>n</p></nav></figure>"),
        (
            "W3",
            "<a name=x></a><table><tr><td><nav><p>n</p></nav></td></tr></table>",
        ),
        (
            "W4",
            "<a name=x></a><details open><nav><p>n</p></nav></details>",
        ),
        ("W5", "<blockquote id=x><nav><p>n</p></nav></blockquote>"),
        ("W6", "<a name=x></a><ul><li><nav><p>n</p></nav></li></ul>"),
        (
            "W7",
            "<section aria-label=S><a name=x></a><blockquote><nav><p>n</p></nav></blockquote>\
             </section>",
        ),
        (
            "W9",
            "<div id=x><blockquote><nav><p>n</p></nav></blockquote></div>",
        ),
    ];
    for (name, part) in pages {
        let page = format!("<h1>T</h1><p>t</p>{part}<h2>After</h2><p><a href=\"#x\">l</a> z</p>");
        for chrome in [Chrome::Move, Chrome::Off] {
            // W2 and W3 with the chrome on: the figure and the one-cell layout table leave no
            // container in the body, so the nav is wrapped in place right after the anchor,
            // which names its section (as an anchor right before a wrapped nav does,
            // `an_id_before_a_wrapped_region_lands_on_it`).
            let want = if matches!(name, "W2" | "W3") && chrome == Chrome::Move {
                "#navigation"
            } else {
                "#t"
            };
            assert_eq!(
                targets(&read_as(&page, chrome).blocks),
                [want],
                "{name} {chrome:?}"
            );
        }
    }
    // W8: the same in the main content, with the chrome moved.
    let page = "<nav><p>n0</p></nav><main><h1>A</h1><p>t</p><a name=x></a><blockquote><nav>\
        <p>n</p></nav></blockquote><h2>After</h2><p><a href=\"#x\">l</a> z</p></main>";
    assert_eq!(targets(&read(page).blocks), ["#a"], "W8");
}

/// The read of a page as the agent sees it: the outline without paragraphs of id marks, the
/// landmarks, and the losses.
fn seen(body: &Body) -> (Vec<String>, Vec<Landmark>, Vec<String>) {
    (
        shown(&body.blocks),
        plain(body),
        body.losses.iter().map(|l| l.what.clone()).collect(),
    )
}

#[test]
fn an_id_alone_never_changes_the_read() {
    // Each pair: with an id a link points at, and without both.
    let pairs = [
        (
            "N6 an empty nav in the main",
            "<header><p>Site</p></header><main><nav id=n></nav></main><footer><p>f</p></footer>\
             <p><a href=\"#n\">x</a> y</p>",
            "<header><p>Site</p></header><main><nav></nav></main><footer><p>f</p></footer>\
             <p>x y</p>",
        ),
        (
            "N2 an empty main in a data cell beside the main",
            "<main><h1>A</h1><p>m</p></main><table><tr><th>A</th><th>B</th></tr><tr><td>\
             <main id=x></main></td><td>y</td></tr></table><p><a href=\"#x\">l</a> z</p>",
            "<main><h1>A</h1><p>m</p></main><table><tr><th>A</th><th>B</th></tr><tr><td>\
             <main></main></td><td>y</td></tr></table><p>l z</p>",
        ),
        (
            "an empty main holding an empty aside",
            "<nav><p>n</p></nav><main><aside id=a></aside></main><p><a href=\"#a\">l</a> z</p>",
            "<nav><p>n</p></nav><main><aside></aside></main><p>l z</p>",
        ),
    ];
    for (name, with, without) in pairs {
        let (w, o) = (read(with), read(without));
        assert_eq!(seen(&w), seen(&o), "{name}");
        assert!(
            w.losses.iter().all(|l| l.what != "the page has 2 main regions; none is taken as the main content"),
            "{name}: {:?}",
            w.losses
        );
    }
    // N6 is an empty main: one loss.
    let body = read(pairs[0].1);
    let losses: Vec<&str> = body.losses.iter().map(|l| l.what.as_str()).collect();
    assert_eq!(losses, [EMPTY]);
}

#[test]
fn a_limit_stop_with_an_empty_main_gives_no_inside_loss() {
    // An empty main with an id, then filler, then the real main: the element limit stops the
    // read before the real main. The losses are those of the page without the id.
    let page = |id: bool| {
        let mut p = format!(
            "<nav><p>n</p></nav><main{}></main>",
            if id { " id=e" } else { "" }
        );
        for _ in 0..20 {
            p.push_str("<p>filler</p>");
        }
        p.push_str("<main><h1>A</h1><p>m</p>");
        if id {
            p.push_str("<p><a href=\"#e\">e</a></p>");
        }
        p.push_str("</main>");
        p
    };
    for max in [5, 10, 20, 39] {
        let read_limited = |id: bool| {
            let caps = Caps::default();
            let html = page(id);
            read_body(
                &input(html.as_bytes(), &caps, Chrome::Move),
                &mut BodyState::default(),
                &Budget::new(Limits {
                    max_elements: max,
                    ..Limits::default()
                }),
            )
        };
        let (w, o) = (read_limited(true), read_limited(false));
        let what = |b: &Body| -> Vec<String> {
            b.losses
                .iter()
                .map(|l| l.what.clone())
                .filter(|w| !w.contains("in-page links"))
                .collect()
        };
        assert!(
            w.losses.iter().all(|l| !l.what.contains("stands inside")),
            "{max}: {:?}",
            w.losses
        );
        assert_eq!(what(&w), what(&o), "{max}");
    }
}

/// The headings of the blocks in order, as `h<level> <text>`, at any depth.
fn heading_levels(body: &Body) -> Vec<String> {
    outline(&body.blocks)
        .into_iter()
        .map(|l| l.trim_start().to_string())
        .filter(|l| l.starts_with('h') && l.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        .collect()
}

#[test]
fn headings_in_moved_chrome_nest_below_their_section() {
    // A site title (h1) in the banner would stand at the level of the chrome sections and
    // take the sections after it. Each moved section's headings shift down together so the
    // shallowest is level 4, below the section titles whatever offset the renderer uses;
    // their order is kept. The main content keeps its levels as written.
    let page = "<body><header><h1>Site</h1><h2>Menu</h2><p>x</p></header>\
        <main><h2>Topic</h2><p>Body</p><h3>Detail</h3><p>More</p></main>\
        <footer><h3>Links</h3><h5>Small</h5><p>y</p></footer>\
        <aside><h5>Deep</h5><p>z</p></aside></body>";
    assert_eq!(
        heading_levels(&read(page)),
        [
            "h2 Topic",
            "h3 Detail",
            "h4 Site",
            "h5 Menu",
            "h4 Links",
            "h6 Small",
            // Already below the sections: kept as written.
            "h5 Deep",
        ]
    );
    // A level 1 heading inside the main content (not its first block, which the renderer
    // may take as the title) gives an offset of one: level 3 already renders below them.
    let page = "<body><header><h2>Site</h2><p>x</p></header>\
        <main><p>Intro</p><h1>Topic</h1><p>Body</p></main></body>";
    assert_eq!(heading_levels(&read(page)), ["h1 Topic", "h3 Site"]);
    // Nothing moves without a main region: the chrome keeps its levels.
    let page = "<body><header><h1>Site</h1><p>x</p></header><h2>Topic</h2><p>Body</p></body>";
    assert_eq!(heading_levels(&read(page)), ["h1 Site", "h2 Topic"]);
}

#[test]
fn a_chrome_heading_does_not_take_the_sections_after_it_in_markdown() {
    // The rendered outline: every heading of the banner lies below its section's title, and
    // the footer section stays a sibling of the banner section. The main content starts at
    // h2, at h3 or holds no heading at all (then the renderer's offset comes from the
    // chrome's own headings).
    for main in [
        "<h2>Topic</h2><p>Body</p>",
        "<h3>Topic</h3><p>Body</p>",
        "<p>Body</p>",
    ] {
        let page = format!(
            "<!DOCTYPE html><html><head><title>T</title></head><body>\
             <header><h1>Site</h1><p>x</p></header>\
             <main>{main}</main><footer><p>y</p></footer></body></html>"
        );
        let md = rezzer_render::render(
            &doc(read(&page).blocks),
            rezzer_model::Completeness::Complete,
            &split_opts(),
        );
        let heads: Vec<&str> = md.lines().filter(|l| l.starts_with('#')).collect();
        let at = |s: &str| heads.iter().position(|h| h.ends_with(s)).unwrap();
        let level = |s: &str| heads[at(s)].chars().take_while(|c| *c == '#').count();
        assert!(level("Site") > level("Banner"), "{main}: {heads:#?}");
        assert_eq!(level("Footer"), level("Banner"), "{main}: {heads:#?}");
        assert!(
            level("Banner") > level("Outside the main content"),
            "{main}: {heads:#?}"
        );
    }
}
