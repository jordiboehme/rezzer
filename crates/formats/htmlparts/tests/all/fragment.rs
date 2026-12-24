// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fragment parsing (spec 23): a piece of HTML read as the content of a `body`, and whether
//! it closes every element it opens.

use htmlparts::{Caps, Parsed, parse_fragment};

fn parse(html: &str) -> Parsed {
    parse_fragment(html, &Caps::default(), &mut || true)
}

fn balanced(html: &str) -> bool {
    parse(html).facts.balanced == Some(true)
}

/// The local names of the elements under the fragment's root, in pre-order.
fn names(p: &Parsed) -> Vec<String> {
    let tree = &p.tree;
    let mut out = Vec::new();
    let mut stack: Vec<_> = tree
        .children(tree.document())
        .iter()
        .rev()
        .copied()
        .collect();
    while let Some(id) = stack.pop() {
        if let Some(e) = tree.element(id) {
            out.push(e.local.to_string());
        }
        stack.extend(tree.children(id).iter().rev().copied());
    }
    out
}

#[test]
fn a_fragment_has_no_head_and_no_body() {
    let p = parse("<p>x</p><title>t</title>");
    // The fragment's root holds the content; a `title` in a body is content too.
    assert_eq!(names(&p), ["html", "p", "title"]);
    assert!(!p.stopped);
}

#[test]
fn a_page_parse_says_nothing_about_balance() {
    let p = htmlparts::parse_html("<p>x</p>", &Caps::default(), &mut || true);
    assert_eq!(p.facts.balanced, None);
}

#[test]
fn closed_blocks_are_balanced() {
    for html in [
        "<p align=\"center\">\n  <img src=\"logo.png\" alt=\"Logo\">\n</p>\n",
        "<table><tr><td>a</td></tr></table>",
        "<details>\n<summary>More</summary>\n\nText.\n</details>",
        "<br>",
        "<hr/>",
        "<div><svg><path d=\"M0 0\"/></svg></div>",
        "<!-- a note -->",
        "<!-- one -->\n<!-- two -->",
        "",
    ] {
        assert!(balanced(html), "{html}");
    }
}

#[test]
fn an_end_tag_an_ancestor_writes_closes_the_elements_whose_end_tag_may_be_left_out() {
    for html in [
        "<ul><li>a<li>b</ul>",
        "<table><tr><td>a<td>b<tr><td>c</table>",
        "<dl><dt>t<dd>d</dl>",
        "<div><p>a<p>b</div>",
    ] {
        assert!(balanced(html), "{html}");
    }
}

#[test]
fn an_element_left_open_or_an_end_tag_without_start_is_unbalanced() {
    for html in [
        // The opening half of the `<details>` / Markdown / `</details>` pattern.
        "<details>\n<summary>More</summary>\n",
        // Its closing half.
        "</details>",
        "<p align=\"center\">\n",
        "</p>",
        "<div><span></div></span>",
        // HTML ignores the slash on a `div`: it opens one.
        "<div/>",
        "<li>a",
        "<plaintext>x",
    ] {
        assert!(!balanced(html), "{html}");
    }
}

#[test]
fn a_fragment_deeper_than_the_open_element_cap_is_unbalanced() {
    // `body` start tags in a body are ignored by the tree builder, so its stack stays short
    // and no cap of the parse is reached: only the count of tags as written crosses the cap.
    let tags = format!("{}{}", "<body>".repeat(50), "</body>".repeat(50));
    let at = |max: usize| {
        let caps = Caps {
            max_open_elements: max,
            ..Caps::default()
        };
        let p = parse_fragment(&tags, &caps, &mut || true);
        assert!(p.facts.cut.is_empty(), "{:?}", p.facts.cut);
        p.facts.balanced
    };
    assert_eq!(at(49), Some(false));
    assert_eq!(at(50), Some(true));
}
