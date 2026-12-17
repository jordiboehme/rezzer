// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A line that repeats at one place on the pages of a file (a footer, a form number, a
//! running title) is page furniture on every page alike, also where the text of one page
//! comes up to it or past it; a line that stands inside the text on most of its pages stays
//! text.

mod common;

use common::{Page, all_text, in_order, pdf, read, show};
use rezzer_model::{Anchor, Block, ReadOutcome, SectionKind, plain_text};

const FOOTER: &str = "Form QK 17 Quill";

/// The blocks of page `n`.
fn page(out: &ReadOutcome, n: u32) -> &[Block] {
    let want = Anchor(format!("p{n}"));
    out.document
        .body
        .iter()
        .find_map(|b| match b {
            Block::Section {
                kind: SectionKind::Page,
                anchor: Some(a),
                blocks,
                ..
            } if *a == want => Some(blocks.as_slice()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no section p{n}"))
}

/// The paragraphs and headings of page `n` with their roles, without the page marker.
fn roles_of(out: &ReadOutcome, n: u32) -> Vec<(Option<String>, String)> {
    page(out, n)
        .iter()
        .skip(1)
        .map(|b| match b {
            Block::Paragraph { inlines, role, .. } => (role.clone(), plain_text(inlines)),
            Block::Heading { inlines, .. } => (Some("heading".into()), plain_text(inlines)),
            _ => (Some("other".into()), format!("{b:?}")),
        })
        .collect()
}

/// A file of `n` pages of body text with `footer(page)` at the foot of each, and `last`
/// added to the last page.
fn file(n: u32, footer: &dyn Fn(u32) -> String, last: &str) -> Vec<u8> {
    let pages: Vec<Page> = (1..=n)
        .map(|p| {
            let mut c = show("F2", 14.0, 72.0, 780.0, "Quill Order");
            for k in 0..6 {
                c += &show(
                    "F1",
                    11.0,
                    72.0,
                    740.0 - 20.0 * k as f32,
                    &format!("Ink line {k} on page {p} with Bran words."),
                );
            }
            if p == n {
                c += last;
            }
            c += &footer(p);
            Page::text(c)
        })
        .collect();
    pdf(&pages, "")
}

/// The footer of every page is a page footer and stands after all text of the page.
fn assert_footer_last(bytes: &[u8], pages: u32, footer: &dyn Fn(u32) -> String, case: &str) {
    let out = read(bytes);
    for n in 1..=pages {
        let roles = roles_of(&out, n);
        let text = footer_text(&footer(n));
        let last = roles.last().map(|(r, t)| (r.as_deref(), t.as_str()));
        assert_eq!(
            last,
            Some((Some("page-footer"), text.as_str())),
            "{case}, page {n}: {roles:?}"
        );
    }
}

/// The text a content string of [`show`] draws.
fn footer_text(content: &str) -> String {
    let open = content.find('(').expect("a show");
    let close = content.rfind(')').expect("a show");
    content[open + 1..close].to_string()
}

#[test]
fn a_footer_under_a_low_signature_block_goes_last() {
    let footer = |_: u32| show("F1", 7.0, 72.0, 30.0, FOOTER);
    // The signature label at several gaps over the footer, its rule between, its caption
    // under the rule beside the footer and lower than it.
    for gap in [6.0f32, 12.0, 24.0] {
        let low = format!(
            "{}0.5 w 300 {y} m 520 {y} l S\n{}",
            show(
                "F1",
                10.0,
                300.0,
                30.0 + gap + 14.0,
                "Signature of the Tally"
            ),
            show("F1", 8.0, 300.0, 22.0, "Place, date, signature"),
            y = 30.0 + gap,
        );
        let bytes = file(3, &footer, &low);
        assert_footer_last(&bytes, 3, &footer, &format!("gap {gap}"));
        let text = all_text(&read(&bytes));
        in_order(
            &text,
            &["Signature of the Tally", "Place, date, signature", FOOTER],
        )
        .unwrap_or_else(|e| panic!("gap {gap}: {e}"));
    }
}

#[test]
fn a_footer_that_counts_the_pages_goes_last_under_a_full_page() {
    let footer = |p: u32| show("F1", 8.0, 72.0, 30.0, &format!("Bran page {p} of 4"));
    // The last page full to its foot: a line of text lower than the footer at the right.
    let low = show("F1", 9.0, 300.0, 24.0, "Ink Tally continues here.");
    let bytes = file(4, &footer, &low);
    assert_footer_last(&bytes, 4, &footer, "full page");
}

#[test]
fn a_line_inside_the_text_on_most_pages_stays_text() {
    // A line that repeats at the foot, but under it stands text on two of its three pages:
    // it is text there and on the page that shows it apart.
    let pages: Vec<Page> = (1..=3)
        .map(|p| {
            let mut c = show("F1", 11.0, 72.0, 700.0, &format!("Ink page {p} body."));
            c += &show("F1", 9.0, 72.0, 40.0, "Quill Bran:");
            if p > 1 {
                c += &show("F1", 9.0, 72.0, 20.0, &format!("Tally note {p}."));
            }
            Page::text(c)
        })
        .collect();
    let out = read(&pdf(&pages, ""));
    for n in 2..=3 {
        let roles = roles_of(&out, n);
        assert!(
            roles
                .iter()
                .any(|(r, t)| r.is_none() && t.contains("Quill Bran:")),
            "page {n}: {roles:?}"
        );
    }
}

#[test]
fn a_footer_marked_as_an_artifact_goes_last_under_a_low_block() {
    let footer = |_: u32| {
        format!(
            "/Artifact << /Type /Pagination /Subtype /Footer >> BDC\n{}EMC\n",
            show("F1", 7.0, 72.0, 30.0, FOOTER)
        )
    };
    let low = show("F1", 8.0, 300.0, 22.0, "Place, date, signature");
    let bytes = file(3, &footer, &low);
    assert_footer_last(&bytes, 3, &footer, "artifact");
}

#[test]
fn a_footer_on_a_tagged_page_goes_last_under_a_low_block() {
    let page = |p: u32| -> Vec<common::TaggedLine<'static>> {
        let mut lines: Vec<common::TaggedLine<'static>> = vec![
            (72.0, 780.0, 14.0, true, "Quill Order"),
            (72.0, 740.0, 11.0, false, "Ink line one with Bran words."),
            (72.0, 720.0, 11.0, false, "Ink line two with Bran words."),
        ];
        if p == 3 {
            lines.push((300.0, 50.0, 10.0, false, "Signature of the Tally"));
            lines.push((300.0, 22.0, 8.0, false, "Place, date, signature"));
        }
        lines
    };
    // The footer marked as a pagination artifact, outside the structure tree.
    let foot: Vec<common::TaggedLine<'static>> = vec![(72.0, 30.0, 7.0, false, FOOTER)];
    let bytes = common::tagged_with_artifacts(
        &[page(1), page(2), page(3)],
        &[foot.clone(), foot.clone(), foot],
    );
    let footer = |_: u32| show("F1", 7.0, 72.0, 30.0, FOOTER);
    assert_footer_last(&bytes, 3, &footer, "tagged");
}

#[test]
fn a_footer_tagged_as_text_stays_text() {
    // A tagged file that puts its foot line in a paragraph element says it is text: it is
    // never a footer, on any page.
    let page = |_: u32| -> Vec<common::TaggedLine<'static>> {
        vec![
            (72.0, 740.0, 11.0, false, "Ink line one with Bran words."),
            (72.0, 30.0, 7.0, false, FOOTER),
        ]
    };
    let out = read(&common::tagged_paragraphs(&[page(1), page(2), page(3)]));
    for n in 1..=3 {
        let roles = roles_of(&out, n);
        assert!(
            roles.iter().any(|(r, t)| r.is_none() && t == FOOTER),
            "page {n}: {roles:?}"
        );
    }
}
