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
        container: "archive",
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

/// The clock readings the `k`-th of `k` copies of `piece` adds: what its nodes cost in the
/// parse, the hidden check and the walk (the same for each piece), plus the link pass's
/// reading when the piece's link or cite is the first, the 65th, the 129th...
fn reads_of(piece: &str, k: u64) -> u64 {
    let n = |k: u64| piece.repeat(usize::try_from(k).expect("small"));
    let (_, with) = timed(&n(k), u64::MAX);
    let (_, without) = timed(&n(k - 1), u64::MAX);
    with - without
}

fn reads_of_link(k: u64) -> u64 {
    reads_of("<p><a href=\"x\">t</a></p>", k)
}

#[test]
fn the_link_pass_reads_the_clock_every_64_links_both_ways() {
    // Written with numbers, not with the constant, so a change of the constant fails here.
    assert_eq!(LINK_TIME_EVERY, 64);
    let plain = reads_of_link(63);
    assert_eq!(reads_of_link(1), plain + 1);
    assert_eq!(reads_of_link(2), plain);
    assert_eq!(reads_of_link(64), plain);
    assert_eq!(reads_of_link(65), plain + 1);
    assert_eq!(reads_of_link(66), plain);
    assert_eq!(reads_of_link(128), plain);
    assert_eq!(reads_of_link(129), plain + 1);
}

#[test]
fn quote_cites_go_through_the_link_clock() {
    let cite = "<blockquote cite=\"x\"><p>q</p></blockquote>";
    let plain = reads_of(cite, 63);
    assert_eq!(reads_of(cite, 64), plain);
    assert_eq!(reads_of(cite, 65), plain + 1);
    // Links and cites count on one clock: 32 links and 33 cites read it twice, as 65 links do.
    let links = "<p><a href=\"x\">t</a></p>".repeat(32);
    let page = |cites: usize| format!("{links}{}", cite.repeat(cites));
    let (_, with) = timed(&page(33), u64::MAX);
    let (_, without) = timed(&page(32), u64::MAX);
    assert_eq!(with - without, plain + 1);
}

#[test]
fn a_tiny_time_budget_stops_the_cites_too() {
    let cite = "<blockquote cite=\"x\"><p>q</p></blockquote>";
    let k = 10 * 64;
    let html = cite.repeat(k);
    let (whole, total) = timed(&html, u64::MAX);
    assert_eq!(quotes_with_cite(&whole), k);
    let (body, _) = timed(&html, total - 3);
    let kept = quotes_with_cite(&body);
    assert!(0 < kept && kept < k, "{kept}");
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("while mapping the links"))
        .expect("a time loss");
    assert_eq!(
        l.what,
        format!(
            "the read reached its time limit while mapping the links; {} quote cites after \
             that point keep their quote, their addresses were not read",
            k - kept
        )
    );
    // Every quote keeps its text.
    assert_eq!(format!("{:?}", body.blocks).matches("\"q\"").count(), k);
}

fn quotes_with_cite(body: &Body) -> usize {
    body.blocks
        .iter()
        .filter(|b| matches!(b, Block::Quote { cite: Some(_), .. }))
        .count()
}

#[test]
fn a_stop_while_gathering_the_in_page_links_reads_no_target() {
    // `x#s` links make the scan resolve each against the base, reading the clock as the link
    // pass does. Some limit stops the read inside that scan: then no link target is read, and
    // the loss says where the read stopped.
    let html = format!(
        "{}<h2 id=s>S</h2>",
        "<p><a href=\"p#s\">t</a></p>".repeat(640)
    );
    let (_, total) = timed(&html, u64::MAX);
    let mut found = None;
    for limit in 0..total {
        let (body, reads) = timed(&html, limit);
        if body
            .losses
            .iter()
            .any(|l| l.what.contains("while gathering the in-page links"))
        {
            found = Some((body, reads - limit));
            break;
        }
    }
    let (body, after) = found.expect("a limit that stops the scan");
    // Past the limit the clock was read twice: the scan's reading that stopped it, and the
    // hidden check's first. The link pass reads it no more: it knows the scan stopped.
    assert_eq!(after, 2);
    assert!(body.page.link_list.is_empty(), "{:?}", body.page.link_list);
    assert!(!format!("{:?}", body.blocks).contains("target"));
    let l = body
        .losses
        .iter()
        .find(|l| l.what.contains("in-page links;"))
        .expect("the stop loss");
    assert_eq!((l.severity, l.why), (Severity::Warning, LossReason::Limit));
    assert_eq!(
        l.what,
        "the read reached its time limit while gathering the in-page links; 640 links keep \
         their text, their targets were not read, they are left out of the link list and the \
         link statistics"
    );
    assert!(
        !body
            .losses
            .iter()
            .any(|l| l.what.contains("while mapping the links")),
        "{:?}",
        body.losses
    );
    assert_eq!(link_text(&body).len(), 640);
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
             point keep their text, their targets were not read, they are left out of the link \
             list and the link statistics",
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
