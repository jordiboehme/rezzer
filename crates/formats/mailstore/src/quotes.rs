// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Quoted history and reply headers in a plain text mail body.
//!
//! [`segments`] splits the body into lines as [`str::lines`] does (LF or CR LF ends a line; the
//! line ends themselves are not kept) and gives each line one role:
//!
//! - **Quoted**: a line that starts with `>` after optional spaces (U+0020). Its depth is the
//!   number of leading `>`, with spaces allowed between them (`>>` and `> >` are depth 2). The
//!   markers are removed from the text: the leading spaces, every `>` with the spaces between
//!   them, then at most one space after the last `>`, so the indentation of quoted code stays.
//! - **Reply header**: a line, or two lines folded, that [`is_reply_header`] accepts, and only
//!   when the next non-empty line is quoted. Prose that ends in "wrote:" with no quote after it
//!   stays text. A fold is tried only at a first line that opens with a language's opener word
//!   (`On`, `Am`, `Le`, `El`, `Il`, `Op`), holds a digit and does not end in `.`, `!` or `?`
//!   (a sentence, not the start of a header), and the two lines joined must have the opener form.
//! - **Outlook block**: a `From:` line (`Von:`, `De:`, `Da:`, `Van:`) directly followed by a run
//!   of label lines: no blank or prose line between them. A label line starts with a counted
//!   label (Sent or Date, To, Subject, localized) or with `Cc:`; a line that starts with a space
//!   or tab right after a label line is that label folded onto a second line. The run must hold
//!   at least two different counted kinds within the next [`OUTLOOK_LABEL_WINDOW`] lines. The
//!   reply header then spans the `From:` line through the last line of the run, and every line
//!   after it to the end of the body is quoted at depth 1, as written (no `>` markers are removed
//!   there: Outlook does not write any). A blank or prose line inside the run ends it, so the
//!   writer's own text after a header-like block is not quoted.
//! - **Text**: every other line.
//!
//! Neighbouring lines of one role (text, or quoted at one depth) form one segment, their lines
//! joined with `\n`; each reply header is a segment of its own (a folded one holds its two lines
//! joined with `\n`). Nothing is cut: the segments' lines, in order, are the input lines, each
//! as written or with its quote markers removed as above. The work is linear in the number of
//! lines: each line is looked at a bounded number of times (a fold looks one line ahead, an
//! Outlook block at most [`OUTLOOK_LABEL_WINDOW`] lines).
//!
//! Spaces: U+00A0 (no-break space) and U+202F (narrow no-break space) count as spaces when a
//! reply header or a label is matched (French writes `a écrit`, U+00A0, `:`); the segment text
//! keeps them as written.
//!
//! Case: matching is case-sensitive, as the clients write the forms. The reply header samples
//! show every form in one case only. Of the Outlook labels only Cc appears in two cases (`Cc:`
//! and `CC:`); both spellings are listed, and no label is case-folded.

/// Lines after an Outlook `From:` line in which the run of label lines is looked at. The Outlook
/// block has at most four label lines after `From:` (Sent, To, Cc, Subject), so a window of 5
/// holds all of them plus one folded line; a longer window would take a run of `Cc:` or folded
/// lines that no Outlook block writes, and a wrong match quotes the rest of the mail.
pub const OUTLOOK_LABEL_WINDOW: usize = 5;

/// One run of a mail body with its role (see the module doc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Lines the writer wrote.
    Text(String),
    /// Quoted lines of one depth, with their quote markers removed.
    Quoted { depth: u32, text: String },
    /// A reply header line (two for a folded one) or the `From:` line of an Outlook block.
    ReplyHeader(String),
}

/// One language's reply header words.
struct Words {
    /// First word of the "On <date>, <name> wrote:" form.
    opener: &'static str,
    /// The verb; a header ends with it (`<name> wrote:`).
    verb: &'static str,
    /// The word after the verb in `<name> wrote on <date>:`.
    date_word: &'static str,
    /// The name follows the verb in the opener form (`Am <date> schrieb <name>:`).
    name_after_verb: bool,
}

/// The forms of the reply header samples (tests/data/reply-header-samples.txt): Thunderbird,
/// Apple Mail and Gmail in six languages.
const LANGUAGES: [Words; 6] = [
    Words {
        opener: "On",
        verb: "wrote",
        date_word: "on",
        name_after_verb: false,
    },
    Words {
        opener: "Am",
        verb: "schrieb",
        date_word: "am",
        name_after_verb: true,
    },
    Words {
        opener: "Le",
        verb: "a écrit",
        date_word: "le",
        name_after_verb: false,
    },
    Words {
        opener: "El",
        verb: "escribió",
        date_word: "el",
        name_after_verb: false,
    },
    Words {
        opener: "Il",
        verb: "ha scritto",
        date_word: "il",
        name_after_verb: false,
    },
    Words {
        opener: "Op",
        verb: "schreef",
        date_word: "op",
        name_after_verb: true,
    },
];

/// Endings that are not "<verb>:": Apple Mail in Dutch writes
/// `Op <date> heeft <name> het volgende geschreven:`.
const OTHER_ENDINGS: [&str; 1] = ["het volgende geschreven"];

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{202f}')
}

/// `s` with U+00A0 and U+202F as plain spaces, trimmed.
fn plain_spaces(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| if is_space(c) { ' ' } else { c })
        .collect()
}

/// `body` ends with `word` after a space and something before it.
fn ends_with_word(body: &str, word: &str) -> bool {
    body.strip_suffix(word)
        .and_then(|rest| rest.strip_suffix(' '))
        .is_some_and(|rest| !rest.trim().is_empty())
}

/// `body` holds ` <words joined with spaces> ` with text on both sides.
fn contains_words(body: &str, words: &[&str]) -> bool {
    let needle = format!(" {} ", words.join(" "));
    body.find(&needle)
        .is_some_and(|at| at > 0 && at + needle.len() < body.len())
}

fn opens_with(body: &str, opener: &str) -> bool {
    body.strip_prefix(opener)
        .is_some_and(|rest| rest.starts_with(' '))
}

/// The text before the final colon of a header line, or `None` when the line has none.
fn header_body(line: &str) -> Option<String> {
    let plain = plain_spaces(line);
    let body = plain.strip_suffix(':')?.trim_end();
    Some(body.to_string())
}

/// `line` is a reply header: one line, or two folded lines joined with one space. It ends with
/// a colon (spaces before it allowed) and has one of these forms, in English, German, French,
/// Spanish, Italian and Dutch:
///
/// - `<...> wrote:`, which covers `On <date>, <name> wrote:` and the bare `<name> wrote:`
///   (`schrieb`, `a écrit`, `escribió`, `ha scritto`, `schreef`);
/// - `<name> wrote on <date>:` (`schrieb am`, `a écrit le`, `escribió el`, `ha scritto il`,
///   `schreef op`);
/// - `Am <date> schrieb <name>:` and `Op <date> schreef <name>:`;
/// - `Op <date> heeft <name> het volgende geschreven:`.
///
/// This is the line test alone; [`segments`] also needs a quoted line after it.
pub fn is_reply_header(line: &str) -> bool {
    let Some(body) = header_body(line) else {
        return false;
    };
    if OTHER_ENDINGS.iter().any(|e| ends_with_word(&body, e)) {
        return true;
    }
    LANGUAGES.iter().any(|w| {
        ends_with_word(&body, w.verb)
            || contains_words(&body, &[w.verb, w.date_word])
            || (w.name_after_verb
                && opens_with(&body, w.opener)
                && contains_words(&body, &[w.verb]))
    })
}

/// The joined two lines have the opener form of one language: `On <...> wrote:`,
/// `Am <...> schrieb <...>:`, `Op <...> het volgende geschreven:` and so on. A fold only ever
/// takes this form, never the bare `<name> wrote:`, so a prose line before `<name> wrote:` is
/// not pulled into a header.
fn is_folded_opener_form(joined: &str) -> bool {
    let Some(body) = header_body(joined) else {
        return false;
    };
    LANGUAGES.iter().any(|w| {
        opens_with(&body, w.opener)
            && (ends_with_word(&body, w.verb)
                || (w.name_after_verb && contains_words(&body, &[w.verb]))
                || OTHER_ENDINGS.iter().any(|e| ends_with_word(&body, e)))
    })
}

/// The first line of a folded header: it opens with a language's opener and holds a digit (the
/// date; every folded form in the samples has the date on its first line), and does not end in
/// `.`, `!` or `?` (no folded sample does: they end in `>`, a digit, a name, `,` or a space). The
/// digit keeps "On the other hand, ..." out of a fold, the end mark "On 12 Dec I will be away.".
fn may_open_fold(line: &str) -> bool {
    let plain = plain_spaces(line);
    LANGUAGES.iter().any(|w| opens_with(&plain, w.opener))
        && plain.bytes().any(|b| b.is_ascii_digit())
        && !plain.ends_with(['.', '!', '?'])
}

/// Depth and text of a quoted line, or `None` when `line` is not quoted.
fn quote(line: &str) -> Option<(u32, &str)> {
    let mut rest = line.trim_start_matches(' ');
    if !rest.starts_with('>') {
        return None;
    }
    let mut depth: u32 = 0;
    while let Some(r) = rest.trim_start_matches(' ').strip_prefix('>') {
        depth = depth.saturating_add(1);
        rest = r;
    }
    Some((depth, rest.strip_prefix(' ').unwrap_or(rest)))
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// The kind of a counted Outlook label.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Label {
    Sent,
    To,
    Subject,
}

/// Labels that open an Outlook block, as the samples write them.
const FROM_LABELS: [&str; 5] = ["From", "Von", "De", "Da", "Van"];

/// Cc as the samples write it: a label line of the run that is not counted, as Cc is optional.
const CC_LABELS: [&str; 2] = ["Cc", "CC"];

/// Labels that count for an Outlook block, as the samples and the plan write them. Date stands
/// for Sent. Cc is not counted: it is optional in the block.
const COUNTED_LABELS: [(&str, Label); 20] = [
    ("Sent", Label::Sent),
    ("Gesendet", Label::Sent),
    ("Envoyé", Label::Sent),
    ("Enviado el", Label::Sent),
    ("Inviato", Label::Sent),
    ("Verzonden", Label::Sent),
    ("Date", Label::Sent),
    ("Datum", Label::Sent),
    ("To", Label::To),
    ("An", Label::To),
    ("À", Label::To),
    ("Para", Label::To),
    ("A", Label::To),
    ("Aan", Label::To),
    ("Subject", Label::Subject),
    ("Betreff", Label::Subject),
    ("Objet", Label::Subject),
    ("Asunto", Label::Subject),
    ("Oggetto", Label::Subject),
    ("Onderwerp", Label::Subject),
];

/// `line` starts (after spaces or tabs) with `label`, optional spaces, then a colon. French
/// writes a space before the colon (`De :`, `À :`).
fn has_label(line: &str, label: &str) -> bool {
    line.trim_start_matches([' ', '\t'])
        .strip_prefix(label)
        .is_some_and(|rest| rest.trim_start_matches(is_space).starts_with(':'))
}

fn counted_label(line: &str) -> Option<Label> {
    COUNTED_LABELS
        .iter()
        .find(|(l, _)| has_label(line, l))
        .map(|&(_, k)| k)
}

/// The last line of the Outlook block whose `From:` line is `lines[from]`, or `None` when the
/// label lines after it do not make one (see the module doc).
fn outlook_block_end(lines: &[&str], from: usize, work: &mut usize) -> Option<usize> {
    let mut kinds: Vec<Label> = Vec::new();
    // The last line of the run so far.
    let mut last: Option<usize> = None;
    for (k, next) in lines
        .iter()
        .enumerate()
        .skip(from + 1)
        .take(OUTLOOK_LABEL_WINDOW)
    {
        *work += 1;
        if let Some(kind) = counted_label(next) {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        } else if CC_LABELS.iter().any(|l| has_label(next, l)) {
            // Part of the run, not counted.
        } else if !(last.is_some() && next.starts_with([' ', '\t']) && !is_blank(next)) {
            // A blank or prose line ends the run.
            break;
        }
        last = Some(k);
    }
    if kinds.len() >= 2 { last } else { None }
}

/// `line` starts with a `From:` label (localized as in [`segments`]): the line an Outlook
/// block opens with. Only the start of the line is looked at.
pub fn opens_outlook_block(line: &str) -> bool {
    FROM_LABELS.iter().any(|l| has_label(line, l))
}

/// The index of the last line of the Outlook block that opens at `lines[0]`: the first line
/// starts with a `From:` label (localized as in [`segments`]) and the label lines after it make
/// an Outlook block by the same rule as in a text body (see the module doc). `None` when they
/// do not. At most [`OUTLOOK_LABEL_WINDOW`] lines after the first are looked at, so a caller
/// with lines from another source (the paragraphs of an HTML body) needs to give no more than
/// `OUTLOOK_LABEL_WINDOW + 1`.
pub fn outlook_block(lines: &[&str]) -> Option<usize> {
    if !opens_outlook_block(lines.first()?) {
        return None;
    }
    let mut work = 0;
    outlook_block_end(lines, 0, &mut work)
}

/// Collects lines into segments, joining neighbours of one role.
#[derive(Default)]
struct Builder {
    out: Vec<Segment>,
}

impl Builder {
    fn text(&mut self, line: &str) {
        if let Some(Segment::Text(t)) = self.out.last_mut() {
            t.push('\n');
            t.push_str(line);
        } else {
            self.out.push(Segment::Text(line.to_string()));
        }
    }

    fn quoted(&mut self, depth: u32, line: &str) {
        if let Some(Segment::Quoted { depth: d, text }) = self.out.last_mut()
            && *d == depth
        {
            text.push('\n');
            text.push_str(line);
        } else {
            self.out.push(Segment::Quoted {
                depth,
                text: line.to_string(),
            });
        }
    }

    fn header(&mut self, text: String) {
        self.out.push(Segment::ReplyHeader(text));
    }
}

/// Splits a plain text body into text, quoted runs and reply headers (see the module doc).
pub fn segments(text: &str) -> Vec<Segment> {
    let mut work = 0;
    split(text, &mut work)
}

/// [`segments`], counting each look at a line in `work`.
fn split(text: &str, work: &mut usize) -> Vec<Segment> {
    let lines: Vec<&str> = text.lines().collect();
    let n = lines.len();
    // next_filled[i]: the first non-blank line at or after i, or n.
    let mut next_filled = vec![n; n + 1];
    for i in (0..n).rev() {
        *work += 1;
        next_filled[i] = if is_blank(lines[i]) {
            next_filled[i + 1]
        } else {
            i
        };
    }
    // The first non-blank line after `last` is quoted.
    let quote_follows = |last: usize| {
        let j = next_filled[last + 1];
        j < n && quote(lines[j]).is_some()
    };

    let mut b = Builder::default();
    let mut i = 0;
    while i < n {
        *work += 1;
        let line = lines[i];
        if let Some((depth, rest)) = quote(line) {
            b.quoted(depth, rest);
            i += 1;
            continue;
        }
        if is_blank(line) {
            b.text(line);
            i += 1;
            continue;
        }
        if i + 1 < n && may_open_fold(line) && !is_reply_header(line) {
            *work += 1;
            let second = lines[i + 1];
            if !is_blank(second)
                && quote(second).is_none()
                && is_folded_opener_form(&format!("{} {}", line.trim_end(), second.trim_start()))
                && quote_follows(i + 1)
            {
                b.header(format!("{line}\n{second}"));
                i += 2;
                continue;
            }
        }
        if is_reply_header(line) && quote_follows(i) {
            b.header(line.to_string());
            i += 1;
            continue;
        }
        if FROM_LABELS.iter().any(|l| has_label(line, l))
            && let Some(end) = outlook_block_end(&lines, i, work)
        {
            b.header(lines[i..=end].join("\n"));
            if end + 1 < n {
                b.quoted(1, &lines[end + 1..].join("\n"));
            }
            break;
        }
        b.text(line);
        i += 1;
    }
    b.out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`outlook_block`] follows the text rule: a From line with two counted label kinds is a
    /// block, a From line alone or with one kind is none, a localized block is one.
    #[test]
    fn outlook_block_follows_the_text_rule() {
        let block = [
            "From: Somebody <s@example.com>",
            "Sent: Monday, November 20, 2023 9:00 AM",
            "To: Olaf <olaf@example.com>",
            "Subject: question",
        ];
        assert_eq!(outlook_block(&block), Some(3));
        assert_eq!(outlook_block(&block[..2]), None);
        assert_eq!(outlook_block(&block[1..]), None);
        let german = [
            "Von: Somebody",
            "Gesendet: Montag",
            "An: Olaf",
            "Betreff: Frage",
        ];
        assert_eq!(outlook_block(&german), Some(3));
        let prose = ["From: the start we said so.", "Then we went on."];
        assert_eq!(outlook_block(&prose), None);
        assert_eq!(outlook_block(&[]), None);
    }

    /// Lines that start a costly check on every line still give work linear in the lines.
    #[test]
    fn work_is_linear_in_lines() {
        let n = 10_000;
        for line in [
            "From: Alice",
            "On 7 Dec 2026 Alice",
            "Alice wrote:",
            "",
            "> q",
        ] {
            let text = vec![line; n].join("\n");
            let mut work = 0;
            split(&text, &mut work);
            assert!(
                work <= (OUTLOOK_LABEL_WINDOW + 3) * n,
                "{line:?}: {work} for {n} lines"
            );
        }
        // Blank runs between header candidates are looked at once, in the reverse pass.
        let text = format!("{}\n> q", ["Alice wrote:", "", "", ""].repeat(n).join("\n"));
        let mut work = 0;
        split(&text, &mut work);
        assert!(work <= 3 * 4 * n + 3, "{work}");
    }
}
