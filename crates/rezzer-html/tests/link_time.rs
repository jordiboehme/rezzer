// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The time limit in the link pass, measured with a counted clock (each reading is one step),
//! so the tests count work, not wall time.

use std::time::Duration;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, LINK_TIME_EVERY, read_body};
use rezzer_limits::{Budget, CancelToken, Clock, Limits};
use rezzer_model::{Block, LossReason, Severity, plain_text};

/// `k` paragraphs with one link each.
fn page(k: u64) -> String {
    (0..k).map(|_| "<p><a href=\"x\">t</a></p>").collect()
}

/// The body and the clock readings of a read with a time limit of `max_steps` readings.
fn timed(html: &str, max_steps: u64) -> (Body, u64) {
    timed_with(html, max_steps, &Caps::default())
}

fn timed_with(html: &str, max_steps: u64, caps: &Caps) -> (Body, u64) {
    let input = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: Some("https://e.org/d/p"),
        resolver: None,
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    };
    let clock = Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::from_millis(max_steps),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, CancelToken::default(), clock.clone());
    let body = read_body(&input, &mut BodyState::default(), &budget);
    (body, clock.reads())
}

/// The clock readings the `k`-th link adds: what its nodes cost in the parse, the hidden
/// check and the walk (the same for each link), plus the link pass's reading when `k` is a
/// multiple of [`LINK_TIME_EVERY`].
fn reads_of_link(k: u64) -> u64 {
    let (_, with) = timed(&page(k), u64::MAX);
    let (_, without) = timed(&page(k - 1), u64::MAX);
    with - without
}

#[test]
fn the_link_pass_reads_the_clock_every_few_links_both_ways() {
    let e = LINK_TIME_EVERY;
    let plain = reads_of_link(e - 1);
    assert_eq!(reads_of_link(e - 2), plain);
    assert_eq!(reads_of_link(e), plain + 1);
    assert_eq!(reads_of_link(e + 1), plain);
    assert_eq!(reads_of_link(2 * e), plain + 1);
}

#[test]
fn a_tiny_time_budget_stops_the_link_pass() {
    let k = 10 * LINK_TIME_EVERY;
    let html = page(k);
    let (whole, total) = timed(&html, u64::MAX);
    assert_eq!(whole.page.link_list.len() as u64, k);
    assert!(!whole.cut);
    // The link pass reads the clock last, ten times: a limit three readings short of the
    // whole read runs out inside it.
    let (body, _) = timed(&html, total - 3);
    assert!(body.cut);
    let listed = body.page.link_list.len() as u64;
    assert!(0 < listed && listed < k, "{listed}");
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("while mapping the links"))
        .expect("a time loss");
    assert_eq!((l.severity, l.why), (Severity::Warning, LossReason::Limit));
    assert_eq!(
        l.what,
        format!(
            "the read reached its time limit while mapping the links; {} links after that \
             point keep their text, their targets were not read",
            k - listed
        )
    );
    // Every link keeps its text.
    let text: String = body
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { inlines, .. } => plain_text(inlines),
            _ => String::new(),
        })
        .collect();
    assert_eq!(text.len() as u64, k, "{text}");
}

fn link_text(body: &Body) -> String {
    body.blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph { inlines, .. } => plain_text(inlines),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn a_read_that_is_already_late_still_stops_the_link_pass() {
    // Pieces of 1 KiB: the parse stops after a few pieces, which hold some hundred links.
    let caps = Caps {
        chunk_bytes: 1024,
        ..Caps::default()
    };
    let (body, _) = timed_with(&page(2000), 6, &caps);
    assert!(body.cut);
    assert!(
        body.losses.iter().any(|l| l.what.contains("while parsing")),
        "{:?}",
        body.losses
    );
    assert!(
        body.losses
            .iter()
            .any(|l| l.what.contains("while mapping the links")),
        "{:?}",
        body.losses
    );
    let listed = body.page.link_list.len() as u64;
    assert!(listed < LINK_TIME_EVERY, "{listed}");
    // The links built keep their text past the stop.
    let text = link_text(&body).len() as u64;
    assert!(text > LINK_TIME_EVERY && text < 2000, "{text}");
}
