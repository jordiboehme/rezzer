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
    }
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
        body.page.landmarks,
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
        body.page.landmarks,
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
        body.page.landmarks,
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
    assert_eq!(body.page.landmarks, [landmark("main", None, None, None, 1)]);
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
