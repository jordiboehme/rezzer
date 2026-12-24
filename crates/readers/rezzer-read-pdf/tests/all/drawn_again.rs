// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Text drawn more than once over itself (a fake bold, a shadow, a running title drawn twice
//! a little apart, a copy cut at its start or its end) is one text, written once; the same
//! text a word or a cell apart is written as often as it stands.

use crate::common::{
    Page, TaggedLine, all_text, helvetica_width, pdf, read, show, tagged_paragraphs,
};

const TITLE: &str = "Quill Price List";

/// Three pages, each with `title` (the content that draws the title at the top) and a line
/// of body text.
fn pages(title: &dyn Fn(u32) -> String) -> Vec<u8> {
    let pages: Vec<Page> = (1..=3)
        .map(|n| {
            Page::text(format!(
                "{}{}",
                title(n),
                show(
                    "F1",
                    11.0,
                    72.0,
                    700.0,
                    &format!("Ink and Bran cost {n} Tally.")
                )
            ))
        })
        .collect();
    pdf(&pages, "")
}

/// How often `needle` stands in `hay`.
fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// The title is written once on each of the three pages, and no piece of it stands alone.
fn assert_title_once(bytes: &[u8], case: &str) {
    let text = all_text(&read(bytes));
    assert_eq!(count(&text, TITLE), 3, "{case}: {text}");
    // No cut copy (`ice List`, `Quill Pr`) stands beside the whole.
    assert_eq!(count(&text, "List"), 3, "{case}: {text}");
    assert_eq!(count(&text, "Quill"), 3, "{case}: {text}");
}

#[test]
fn a_title_drawn_twice_in_place_is_written_once() {
    // At two sizes: the offsets are shares of the size.
    for size in [9.0f32, 24.0] {
        // The real shape: whole, whole again a little shifted.
        let twice = |_: u32| {
            show("F2", size, 72.0, 800.0, TITLE)
                + &show("F2", size, 72.0 + 0.05 * size, 800.0 + 0.04 * size, TITLE)
        };
        assert_title_once(&pages(&twice), &format!("twice at {size}"));
        // A fake bold by two to four offsets along the line.
        for n in 2..=4 {
            let bold = |_: u32| {
                (0..n)
                    .map(|k| show("F1", size, 72.0 + 0.04 * size * k as f32, 800.0, TITLE))
                    .collect::<String>()
            };
            assert_title_once(&pages(&bold), &format!("{n} offsets at {size}"));
        }
        // A shadow: a copy below and right of the text by a fifth of its size.
        let shadow = |_: u32| {
            show("F1", size, 72.0 + 0.2 * size, 800.0 - 0.2 * size, TITLE)
                + &show("F1", size, 72.0, 800.0, TITLE)
        };
        assert_title_once(&pages(&shadow), &format!("shadow at {size}"));
    }
}

#[test]
fn a_title_drawn_twice_in_place_is_written_once_on_a_scaled_page() {
    // The same shape drawn at half and at twice the size by the page's matrix.
    for scale in [0.5f32, 2.0] {
        let title = |_: u32| {
            format!(
                "q {scale} 0 0 {scale} 0 0 cm {}{}Q\n",
                show("F1", 14.0, 40.0, 380.0, TITLE),
                show("F1", 14.0, 40.6, 380.5, TITLE),
            )
        };
        assert_title_once(&pages(&title), &format!("scale {scale}"));
    }
}

#[test]
fn a_clipped_copy_of_a_title_is_dropped() {
    let size = 14.0;
    let start_of = |head: &str| 72.0 + helvetica_width(head, size);
    // The real shape: whole, whole a little shifted, a copy cut at the start, ending where
    // the whole ends.
    let cut_start = |_: u32| {
        show("F1", size, 72.0, 800.0, TITLE)
            + &show("F1", size, 72.7, 800.5, TITLE)
            + &show("F1", size, start_of("Quill Pr"), 800.0, "ice List")
    };
    assert_title_once(&pages(&cut_start), "cut at the start");
    // The cut copy drawn first, then the whole.
    let cut_first = |_: u32| {
        show("F1", size, start_of("Quill "), 800.0, "Price List")
            + &show("F1", size, 72.0, 800.0, TITLE)
    };
    assert_title_once(&pages(&cut_first), "cut copy first");
    // A copy cut at the end, drawn before and after the whole.
    let cut_end = |_: u32| {
        show("F1", size, 72.0, 800.0, "Quill Pri")
            + &show("F1", size, 72.0, 800.0, TITLE)
            + &show("F1", size, 72.0, 800.0, "Quill Price")
    };
    assert_title_once(&pages(&cut_end), "cut at the end");
    // A whole copy under a clip that hides its start.
    let clipped = |_: u32| {
        show("F1", size, 72.0, 800.0, TITLE)
            + &format!(
                "q 110 780 400 40 re W n {}Q\n",
                show("F1", size, 72.0, 800.0, TITLE)
            )
    };
    assert_title_once(&pages(&clipped), "under a clip");
}

#[test]
fn a_title_drawn_twice_on_a_tagged_page_is_written_once() {
    let size = 14.0;
    let page: Vec<TaggedLine<'_>> = vec![
        (72.0, 800.0, size, true, TITLE),
        (72.6, 800.5, size, true, TITLE),
        (
            72.0 + helvetica_width("Quill Pr", size) * 1.06,
            800.0,
            size,
            true,
            "ice List",
        ),
        (72.0, 700.0, 11.0, false, "Ink and Bran cost one Tally."),
    ];
    let text = all_text(&read(&tagged_paragraphs(&[
        page.clone(),
        page.clone(),
        page,
    ])));
    assert_eq!(count(&text, TITLE), 3, "{text}");
    assert_eq!(count(&text, "List"), 3, "{text}");
}

#[test]
fn real_repeats_are_written_as_often_as_they_stand() {
    let size = 11.0;
    let mut c = String::new();
    // A word written twice in a sentence, in one show and as shows of their own.
    c += &show("F1", size, 72.0, 760.0, "Ink Ink Ink");
    let w = helvetica_width("Ink ", size);
    for k in 0..3 {
        c += &show("F1", size, 72.0 + w * k as f32, 740.0, "Bran");
    }
    // A word and the tail of it as the next word.
    c += &show("F1", size, 72.0, 720.0, "Tally");
    c += &show(
        "F1",
        size,
        72.0 + helvetica_width("Tally ", size),
        720.0,
        "ally",
    );
    // A table column with the same value in two rows, and a head repeated in two columns.
    c += &show("F2", size, 72.0, 680.0, "Quill");
    c += &show("F2", size, 272.0, 680.0, "Quill");
    for row in 0..2 {
        let y = 660.0 - 16.0 * row as f32;
        c += &show("F1", size, 72.0, y, "12");
        c += &show("F1", size, 272.0, y, "12");
    }
    // Dots of a leader drawn one by one, each its own width on.
    let dot = helvetica_width(".", size);
    for k in 0..6 {
        c += &show("F1", size, 72.0 + dot * k as f32, 600.0, ".");
    }
    // Two different texts printed over each other.
    c += &show("F1", size, 72.0, 580.0, "Quill");
    c += &show("F1", size, 72.0, 580.0, "Bran");
    let text = all_text(&read(&pdf(&[Page::text(c)], "")));
    assert_eq!(count(&text, "Ink"), 3, "{text}");
    assert_eq!(count(&text, "Bran"), 4, "{text}");
    assert_eq!(count(&text, "ally"), 2, "{text}");
    assert_eq!(count(&text, "Quill"), 3, "{text}");
    assert_eq!(count(&text, "12"), 4, "{text}");
    assert_eq!(count(&text, "."), 6, "{text}");
}

#[test]
fn a_title_drawn_twice_on_a_turned_page_is_written_once() {
    // The page drawn a quarter turn round: the title reads up the page.
    let title = |_: u32| {
        format!(
            "q 0 1 -1 0 595 0 cm {}{}Q\n",
            show("F1", 14.0, 72.0, 500.0, TITLE),
            show("F1", 14.0, 72.6, 500.5, TITLE),
        )
    };
    assert_title_once(&pages(&title), "turned");
}
