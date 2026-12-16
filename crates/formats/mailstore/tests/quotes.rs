// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Quoted history, reply headers and Outlook blocks.

use mailstore::{OUTLOOK_LABEL_WINDOW, Segment, is_reply_header, segments};

const SAMPLES: &str = include_str!("data/reply-header-samples.txt");

/// One sample of the samples file: a run of non-empty lines that are not comments.
struct Sample {
    language: &'static str,
    section: &'static str,
    /// 1-based line number of the first line in the samples file.
    line: usize,
    lines: Vec<&'static str>,
}

fn samples() -> Vec<Sample> {
    let mut out: Vec<Sample> = Vec::new();
    let mut language = "";
    let mut section = "";
    let mut current: Option<Sample> = None;
    for (i, line) in SAMPLES.lines().enumerate() {
        if let Some(l) = line.strip_prefix("## ") {
            language = l.trim();
        } else if let Some(s) = line.strip_prefix("### ") {
            section = s.trim();
        }
        if line.trim().is_empty() || line.starts_with('#') {
            if let Some(s) = current.take() {
                out.push(s);
            }
            continue;
        }
        match current.as_mut() {
            Some(s) => s.lines.push(line),
            None => {
                current = Some(Sample {
                    language,
                    section,
                    line: i + 1,
                    lines: vec![line],
                })
            }
        }
    }
    if let Some(s) = current.take() {
        out.push(s);
    }
    out
}

fn text(s: &str) -> Segment {
    Segment::Text(s.to_string())
}

fn quoted(depth: u32, s: &str) -> Segment {
    Segment::Quoted {
        depth,
        text: s.to_string(),
    }
}

fn header(s: &str) -> Segment {
    Segment::ReplyHeader(s.to_string())
}

/// The quote markers as the module doc removes them: leading spaces, every `>` with spaces
/// between them, then at most one space.
fn strip_markers(line: &str) -> Option<&str> {
    let mut rest = line.trim_start_matches(' ');
    if !rest.starts_with('>') {
        return None;
    }
    loop {
        let after = rest.trim_start_matches(' ');
        match after.strip_prefix('>') {
            Some(r) => rest = r,
            None => break,
        }
    }
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// Nothing is cut: the segments' lines are the input lines in order, each as written or
/// with its quote markers removed.
fn assert_round_trip(input: &str) {
    let got: Vec<String> = segments(input)
        .iter()
        .flat_map(|s| {
            let t = match s {
                Segment::Text(t) | Segment::ReplyHeader(t) | Segment::Quoted { text: t, .. } => t,
            };
            t.split('\n').map(str::to_string).collect::<Vec<_>>()
        })
        .collect();
    let want: Vec<&str> = input.lines().collect();
    assert_eq!(got.len(), want.len(), "line count for {input:?}");
    for (k, (g, w)) in got.iter().zip(&want).enumerate() {
        assert!(
            g == w || Some(g.as_str()) == strip_markers(w),
            "line {k} of {input:?}: got {g:?}, input {w:?}"
        );
    }
}

/// The input a sample is tested in and the segments it must give.
fn sample_case(s: &Sample) -> (String, Vec<Segment>) {
    let block = s.lines.join("\n");
    match s.section {
        "reply-header" | "reply-header-folded" => (
            format!("{block}\n> the quoted line"),
            vec![header(&block), quoted(1, "the quoted line")],
        ),
        "outlook-block" => (
            format!("{block}\nthe old body"),
            vec![header(&block), quoted(1, "the old body")],
        ),
        other => panic!("unknown section {other} at line {}", s.line),
    }
}

#[test]
fn samples_file_holds_every_section() {
    let all = samples();
    assert_eq!(all.len(), 46);
    let count = |lang: &str, sec: &str| {
        all.iter()
            .filter(|s| s.language == lang && s.section == sec)
            .count()
    };
    let want = [
        ("English", [6, 2, 1]),
        ("German", [5, 1, 1]),
        ("French", [6, 2, 1]),
        ("Spanish", [5, 1, 1]),
        ("Italian", [5, 2, 1]),
        ("Dutch", [5, 0, 1]),
    ];
    for (lang, [single, folded, outlook]) in want {
        assert_eq!(count(lang, "reply-header"), single, "{lang}");
        assert_eq!(count(lang, "reply-header-folded"), folded, "{lang}");
        assert_eq!(count(lang, "outlook-block"), outlook, "{lang}");
    }
    for s in &all {
        let want_lines = match s.section {
            "reply-header" => 1,
            "reply-header-folded" => 2,
            _ => 5,
        };
        assert_eq!(s.lines.len(), want_lines, "sample at line {}", s.line);
    }
}

#[test]
fn every_sample_is_a_reply_header() {
    for s in samples() {
        match s.section {
            "reply-header" => assert!(is_reply_header(s.lines[0]), "line {}", s.line),
            "reply-header-folded" => {
                let joined = format!("{} {}", s.lines[0].trim_end(), s.lines[1].trim_start());
                assert!(is_reply_header(&joined), "line {}", s.line);
            }
            _ => {}
        }
        let (input, want) = sample_case(&s);
        assert_eq!(segments(&input), want, "sample at line {}", s.line);
    }
}

#[test]
fn every_sample_allows_blank_lines_before_the_quote() {
    for s in samples().iter().filter(|s| s.section != "outlook-block") {
        let block = s.lines.join("\n");
        let input = format!("{block}\n\n \n> q");
        assert_eq!(
            segments(&input),
            vec![header(&block), text("\n "), quoted(1, "q")],
            "sample at line {}",
            s.line
        );
    }
}

/// The plain-text counterpart applies to the reply header sections, whose gate is the quote
/// after them. An Outlook block has no quote gate; its counterpart is a block with only one
/// label, below.
#[test]
fn reply_header_samples_before_plain_text_stay_text() {
    for s in samples().iter().filter(|s| s.section != "outlook-block") {
        let block = s.lines.join("\n");
        for input in [
            format!("{block}\nplain text"),
            format!("{block}\n\nplain text\n> late quote"),
            block.clone(),
        ] {
            let got = segments(&input);
            let first = got.first().cloned();
            assert!(
                matches!(first, Some(Segment::Text(ref t)) if t.starts_with(s.lines[0])),
                "sample at line {}: {got:?}",
                s.line
            );
            assert!(
                !got.iter().any(|g| matches!(g, Segment::ReplyHeader(_))),
                "sample at line {}: {got:?}",
                s.line
            );
        }
    }
}

#[test]
fn outlook_samples_with_one_label_stay_text() {
    for s in samples().iter().filter(|s| s.section == "outlook-block") {
        // From, the Sent label and the Cc line: one counted label kind only.
        let input = format!("{}\n{}\n{}\nthe body", s.lines[0], s.lines[1], s.lines[3]);
        assert_eq!(
            segments(&input),
            vec![text(&input)],
            "sample at line {}",
            s.line
        );
    }
}

#[test]
fn six_languages() {
    let all = samples();
    let first = |lang: &str, opener: &str| {
        all.iter()
            .find(|s| {
                s.language == lang && s.section == "reply-header" && s.lines[0].starts_with(opener)
            })
            .unwrap_or_else(|| panic!("no {opener} sample for {lang}"))
    };
    for (lang, opener) in [
        ("English", "On "),
        ("German", "Am "),
        ("French", "Le "),
        ("Spanish", "El "),
        ("Italian", "Il "),
        ("Dutch", "Op "),
    ] {
        let s = first(lang, opener);
        let input = format!("Answer.\n\n{}\n> old", s.lines[0]);
        assert_eq!(
            segments(&input),
            vec![text("Answer.\n"), header(s.lines[0]), quoted(1, "old")],
            "{lang}, line {}",
            s.line
        );
    }
}

#[test]
fn inline_answers_stay_between_their_quotes() {
    let input = "> first question\nfirst answer\n> second question\nsecond answer";
    assert_eq!(
        segments(input),
        vec![
            quoted(1, "first question"),
            text("first answer"),
            quoted(1, "second question"),
            text("second answer"),
        ]
    );
}

#[test]
fn nested_depths() {
    let input = "> one\n>> two\n> > two again\n  >>> three\n>\n> back";
    assert_eq!(
        segments(input),
        vec![
            quoted(1, "one"),
            quoted(2, "two\ntwo again"),
            quoted(3, "three"),
            quoted(1, "\nback"),
        ]
    );
}

#[test]
fn only_one_space_after_the_markers_is_removed() {
    assert_eq!(
        segments(">     indented code\n>no space"),
        vec![quoted(1, "    indented code\nno space")]
    );
}

#[test]
fn reply_header_needs_a_quote_after_it() {
    let input =
        "On Mon, Dec 7, 2026 at 10:15 AM Alice Example <alice@example.com> wrote:\nplain text";
    assert_eq!(segments(input), vec![text(input)]);
    let prose = "This is what I wrote:\nthe list of points";
    assert_eq!(segments(prose), vec![text(prose)]);
}

#[test]
fn a_fold_never_takes_a_prose_line() {
    let input = "Thanks for this.\nAlice Example wrote:\n> old";
    assert_eq!(
        segments(input),
        vec![
            text("Thanks for this."),
            header("Alice Example wrote:"),
            quoted(1, "old")
        ]
    );
    let input = "On the other hand, I agree.\nAlice Example wrote:\n> old";
    assert_eq!(
        segments(input),
        vec![
            text("On the other hand, I agree."),
            header("Alice Example wrote:"),
            quoted(1, "old")
        ]
    );
}

#[test]
fn special_spaces_count_as_spaces() {
    assert!(is_reply_header("Alice Example a écrit :"));
    assert!(is_reply_header("Alice Example a écrit\u{a0}:"));
    assert!(is_reply_header("Alice Example a écrit\u{202f}:"));
    assert!(is_reply_header("Alice Example a écrit:"));
    assert!(is_reply_header("Alice\u{a0}Example\u{a0}wrote:"));
    assert!(!is_reply_header("wrote:"));
    assert!(!is_reply_header("Alice rewrote"));
    assert!(!is_reply_header("Alice rewrote:"));
}

#[test]
fn outlook_block_quotes_the_rest() {
    let input = "My answer.\n\nFrom: Alice <alice@example.com>\nSent: Monday\nTo: Bob\nSubject: Plan\n\nOld body\n> old quote";
    assert_eq!(
        segments(input),
        vec![
            text("My answer.\n"),
            header("From: Alice <alice@example.com>\nSent: Monday\nTo: Bob\nSubject: Plan"),
            quoted(1, "\nOld body\n> old quote"),
        ]
    );
    // Date stands for Sent.
    let input = "Von: Alice\nDatum: Montag\nAn: Bob\nbody";
    assert_eq!(
        segments(input),
        vec![
            header("Von: Alice\nDatum: Montag\nAn: Bob"),
            quoted(1, "body")
        ]
    );
}

#[test]
fn outlook_label_folded_onto_an_indented_line_counts() {
    let input = "From: Alice\nTo: Bob <bob@example.com>;\n    Carol <carol@example.com>\nSubject: Plan\nbody";
    assert_eq!(
        segments(input),
        vec![
            header(
                "From: Alice\nTo: Bob <bob@example.com>;\n    Carol <carol@example.com>\nSubject: Plan"
            ),
            quoted(1, "body")
        ]
    );
}

#[test]
fn outlook_block_needs_two_labels() {
    let input = "From: Alice\nTo: Bob\nthe body";
    assert_eq!(segments(input), vec![text(input)]);
    // Two lines of one kind count once.
    let input = "From: Alice\nTo: Bob\nTo: Carol\nthe body";
    assert_eq!(segments(input), vec![text(input)]);
}

#[test]
fn outlook_prose_stays_text() {
    let input =
        "Hello all,\n\nFrom: the team\nTo: everyone\nwe wish you a good year.\n\nBest regards";
    assert_eq!(segments(input), vec![text(input)]);
}

/// The labels must follow From on consecutive lines: a blank line or a prose line between them
/// ends the run, so the writer's own text after it is never quoted.
#[test]
fn outlook_labels_broken_by_a_blank_or_prose_line_stay_text() {
    for input in [
        "Hi,\nFrom: the team\n\nTo: everyone\nSubject: our year\nmy own text",
        "Hi,\nFrom: the team\nTo: everyone\n\nSubject: our year\nmy own text",
        "Hi,\nFrom: the team\nTo: everyone\nwe wish you a good year\nSubject: our year\nmy own text",
        "Hi,\nFrom: the team\nwe all\nTo: everyone\nSubject: our year\nmy own text",
        "De : moi\n\nÀ : toi\nDate : hier\nmon texte",
        "De : moi\nÀ : toi\n\nDate : hier\nmon texte",
        "De : moi\nÀ : toi\net voilà\nDate : hier\nmon texte",
        "De : moi\nmerci\nÀ : toi\nDate : hier\nmon texte",
    ] {
        assert_eq!(segments(input), vec![text(input)], "{input:?}");
    }
}

#[test]
fn outlook_window_moves_both_ways() {
    assert_eq!(OUTLOOK_LABEL_WINDOW, 5);
    // The second counted label on line 5 after From: is inside the window.
    let inside = "From: Alice\nTo: Bob\nCc: a\nCc: b\nCc: c\nSubject: Plan\nbody";
    assert_eq!(
        segments(inside),
        vec![
            header("From: Alice\nTo: Bob\nCc: a\nCc: b\nCc: c\nSubject: Plan"),
            quoted(1, "body")
        ]
    );
    // On line 6 it is not.
    let outside = "From: Alice\nTo: Bob\nCc: a\nCc: b\nCc: c\nCc: d\nSubject: Plan\nbody";
    assert_eq!(segments(outside), vec![text(outside)]);
}

#[test]
fn a_sentence_never_opens_a_fold() {
    for first in [
        "On 12 Dec I will be away.",
        "On 3 points I agree!",
        "On 12 Dec, are you free?",
    ] {
        let input = format!("{first}\nBob Example wrote:\n> q");
        assert_eq!(
            segments(&input),
            vec![text(first), header("Bob Example wrote:"), quoted(1, "q")],
            "{first}"
        );
    }
}

#[test]
fn signature_dash_line_is_text() {
    let input = "Thanks\n-- \nAlice Example\nExample Ltd";
    assert_eq!(segments(input), vec![text(input)]);
}

#[test]
fn empty_input_gives_no_segment() {
    assert_eq!(segments(""), Vec::<Segment>::new());
}

#[test]
fn nothing_is_cut() {
    let mut inputs: Vec<String> = samples()
        .iter()
        .flat_map(|s| {
            let block = s.lines.join("\n");
            [
                sample_case(s).0,
                format!("{block}\nplain text"),
                format!("top\n{block}\n\n> > q\n> q\nafter\r\n> again"),
            ]
        })
        .collect();
    inputs.extend(
        [
            "> first question\nfirst answer\n> second question\nsecond answer",
            "> one\n>> two\n> > two again\n  >>> three\n>\n> back",
            ">     indented code\n>no space",
            "Thanks for this.\nAlice Example wrote:\n> old",
            "My answer.\n\nFrom: Alice\nSent: Monday\nTo: Bob\nSubject: Plan\n\nOld\n> old quote",
            "From: Alice\nTo: Bob\na\nb\nc\nSubject: Plan\nbody",
            "From: Alice\nTo: Bob\na\nb\nc\nd\nSubject: Plan\nbody",
            "Hello all,\n\nFrom: the team\nTo: everyone\nwe wish you a good year.",
            "Thanks\n-- \nAlice Example",
            "From: Alice\nTo: Bob <bob@example.com>;\n    Carol\nSubject: Plan\nbody",
            "Hi,\nFrom: the team\nTo: everyone\n\nSubject: our year\nmy own text",
            "On 12 Dec I will be away.\nBob Example wrote:\n> q",
            "\n\n\n",
            ">",
            "a\r\nb\r\n",
        ]
        .map(str::to_string),
    );
    for input in &inputs {
        assert_round_trip(input);
    }
}
