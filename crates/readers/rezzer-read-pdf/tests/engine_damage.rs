// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files whose drawing matrix overflows: text and boxes placed at heights and places that are
//! no finite number reach the region engine. Each read must end, keep the text it can place and
//! name what it leaves out. Each read runs on a thread, so a read that does not end fails its
//! test after a minute instead of holding the run.

mod common;

use std::time::Duration;

use common::{Page, pdf};
use rezzer_model::ReadOutcome;

/// A scale near the largest `f32`: two of them in a row overflow every place they touch.
const BIG: &str = "340000000000000000000000000000000000000";

/// The body line every file has, at a plain place and size.
const BODY: &str = "BT /F1 10 Tf 50 400 Td (Vell gorm zarn plim) Tj ET\n";

/// Reads `content` as a one-page file on a thread; fails when the read does not end within a
/// minute.
fn read_ends(what: &str, content: String) -> ReadOutcome {
    let bytes = pdf(&[Page::text(content)], "");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(common::read(&bytes));
    });
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("{what}: the read did not end"))
}

/// Text drawn under a matrix scaled past the largest `f32`: its place is infinite (scaled
/// twice) or no number (scaled nine times, with a shift), and the facts of the file grouped
/// its heights without taking a line a turn.
#[test]
fn text_at_a_place_that_is_no_finite_number_ends_the_read() {
    let twice = format!("{BIG} 0 0 {BIG} 0 0 cm ").repeat(2);
    let nine = format!("{BIG} 0 0 {BIG} 1 1 cm ").repeat(9);
    for (what, cm) in [("infinite", twice), ("no number", nine)] {
        let out = read_ends(
            what,
            format!("{BODY}q {cm}BT /F1 10 Tf 1 1 Td (Wexdorn) Tj ET Q\n"),
        );
        let text = common::all_text(&out);
        assert!(text.contains("Vell gorm zarn plim"), "{what}: {text}");
    }
}

/// Boxes drawn under a matrix that scales their heights past the largest `f32`: their tops
/// and bottoms are infinite, and the search for the joints of the flat rules took no rule a
/// turn.
#[test]
fn boxes_at_an_infinite_height_end_the_read() {
    let out = read_ends(
        "boxes",
        format!(
            "{BODY}q 1 0 0 {BIG} 0 0 cm 1 0 0 {BIG} 0 0 cm 0.5 w 50 1 200 1 re S \
             50 2 200 1 re f 250 1 100 1 re B Q 0.5 w 50 380 m 300 380 l S\n"
        ),
    );
    let text = common::all_text(&out);
    assert!(text.contains("Vell gorm zarn plim"), "{text}");
}

/// The losses of the read that say the region search left damaged pieces out.
fn damaged_pieces(out: &ReadOutcome) -> Vec<&rezzer_model::Loss> {
    out.document
        .losses
        .iter()
        .filter(|l| l.why == rezzer_model::LossReason::Damaged && l.what.contains("pieces"))
        .collect()
}

/// Text placed at infinity is a piece the region engine cannot read: the page names it once
/// as a damaged loss with the count, and its text is written once, where the page's flow puts
/// it. A clean page has no such loss.
#[test]
fn text_at_an_infinite_place_is_a_named_loss() {
    let twice = format!("{BIG} 0 0 {BIG} 0 0 cm ").repeat(2);
    let out = read_ends(
        "infinite",
        format!("{BODY}q {twice}BT /F1 10 Tf 1 1 Td (Wexdorn) Tj ET Q\n"),
    );
    let damaged = damaged_pieces(&out);
    assert_eq!(damaged.len(), 1, "{:?}", out.document.losses);
    // The reader hands the word over in pieces of its glyphs; the count is theirs.
    assert!(
        damaged[0].what.starts_with("page 1: ")
            && damaged[0]
                .what
                .contains(" pieces of the page have a size or a place"),
        "{}",
        damaged[0].what
    );
    // The glyphs at infinity have no order the page can tell: each is written once, wherever
    // the flow puts it, and the body line stays whole.
    let text = common::all_text(&out);
    assert_eq!(text.matches("Vell gorm zarn plim").count(), 1, "{text}");
    let mut rest: Vec<char> = text
        .replacen("Page 1", "", 1)
        .replacen("Vell gorm zarn plim", "", 1)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    rest.sort_unstable();
    let mut want: Vec<char> = "Wexdorn".chars().collect();
    want.sort_unstable();
    assert_eq!(rest, want, "{text}");
    let clean = read_ends("clean", BODY.to_string());
    assert!(
        damaged_pieces(&clean).is_empty(),
        "{:?}",
        clean.document.losses
    );
}

/// Rules drawn under a matrix that overflows reach the engine with ends at infinity: they are
/// left out of the region search and named once as a damaged loss.
#[test]
fn rules_at_infinity_are_a_named_loss() {
    let twice = format!("{BIG} 0 0 {BIG} 0 0 cm ").repeat(2);
    let out = read_ends(
        "rules",
        format!("{BODY}q {twice}0.5 w 0 1 m 1 1 l S 1 1 2 2 re S Q 0.5 w 50 380 m 300 380 l S\n"),
    );
    let damaged = damaged_pieces(&out);
    assert_eq!(damaged.len(), 1, "{:?}", out.document.losses);
    let text = common::all_text(&out);
    assert_eq!(text.matches("Vell gorm zarn plim").count(), 1, "{text}");
}
