// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of a mail: the header table, the copies note, the choice of the body parts, their
//! charsets and `format=flowed` (RFC 3676), and the losses of header fields with bytes that
//! are not text.
//!
//! The body is chosen among the parts of the mail itself (`in_message == None`): the parts
//! [`is_body_text`] says are shown, in part order. Which parts those are is decided there
//! only. Until the HTML reader is in this build an HTML body part is never shown: beside a
//! text version of a `multipart/alternative` it is one Info loss, as the only body (or beside
//! text it is no version of) a Warning, and the parts table lists it.

use mimeparts::{Mailbox, Message, Part, Problem};
use rezzer_limits::Budget;
use rezzer_model::{Block, Cell, Inline, Loss, LossReason, MailAddress, MailFacts, Severity};

use crate::MessageContext;
use crate::envelope::loss;
use crate::parts::{holder, is_body_part, is_body_text, is_html};

/// The loss of an HTML version next to the text that is read (plan, "Branch base").
pub(crate) const HTML_VERSION: &str = "HTML version not read: the HTML reader is not in this build";

/// The loss of an HTML body that is the only body, or that is no version of the text read.
pub(crate) const HTML_BODY: &str = "HTML body not read: the HTML reader is not in this build";

/// The fields of the header table, in table order.
const TABLE_FIELDS: [&str; 5] = ["From", "To", "Cc", "Date", "Subject"];

/// The header fields whose raw values reach the mail facts as written (ids and the date).
const RAW_FACT_FIELDS: [&str; 4] = ["Date", "Message-ID", "In-Reply-To", "References"];

/// The labels of US-ASCII (the IANA name and its aliases). A part that names one of them is
/// read as a part that names no charset: senders write it as a default over 8-bit text, and
/// WHATWG maps it to Windows-1252, which would hide UTF-8 text as mojibake.
const ASCII_LABELS: [&str; 11] = [
    "us-ascii",
    "ascii",
    "us",
    "ansi_x3.4-1968",
    "ansi_x3.4-1986",
    "iso-ir-6",
    "iso_646.irv:1991",
    "iso646-us",
    "ibm367",
    "cp367",
    "csascii",
];

/// The most characters of a charset label a loss shows. 64: the longest IANA charset name
/// has 45 characters, so a longer label is crafted, and the loss that names it stays short.
const MAX_LABEL_CHARS: usize = 64;

/// Model elements a line costs: the paragraph (first line) or a line break (further lines),
/// and its text. The same count as the text reader.
const LINE_ELEMENTS: u64 = 2;

/// Model elements a row of the header table costs: the row and its two cells.
const ROW_ELEMENTS: u64 = 3;

/// Lines read between two time checks: a check is one clock read, and 1000 short lines are
/// read in far less time than the limit's resolution, while one paragraph of millions of lines
/// is still checked as it is read.
const CHECK_LINES: usize = 1000;

/// The header table (role `headers`) and the copies note: the blocks that open the body. A
/// row the element budget refuses ends the table: one Warning loss at `headers` names the
/// fields not written.
pub(crate) fn head(
    mail: &MailFacts,
    ctx: &MessageContext<'_>,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let values = [
        addresses(&mail.from),
        addresses(&mail.to),
        addresses(&mail.cc),
        mail.date
            .clone()
            .or_else(|| mail.date_written.clone())
            .unwrap_or_default(),
        mail.subject.clone().unwrap_or_default(),
    ];
    let mut rows = vec![row("Field", "Value")];
    let mut refused: Vec<&str> = Vec::new();
    for (field, value) in TABLE_FIELDS.iter().zip(values) {
        if value.is_empty() {
            continue;
        }
        if refused.is_empty() && budget.add_elements(ROW_ELEMENTS).is_ok() {
            rows.push(row(field, &value));
        } else {
            refused.push(field);
        }
    }
    if !refused.is_empty() {
        losses.push(loss(
            "headers",
            format!(
                "the header table is cut by the element limit: the rows {} are not written",
                refused.join(", ")
            ),
            LossReason::Limit,
            Severity::Warning,
        ));
    }
    if rows.len() > 1 {
        blocks.push(Block::Table {
            caption: None,
            header_rows: 1,
            role: Some("headers".to_string()),
            rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        });
    }
    if let Some(copies) = ctx.copies.as_ref().filter(|c| c.count >= 2) {
        let how = if copies.differ {
            "the copies differ"
        } else {
            "the copies are the same"
        };
        blocks.push(Block::paragraph(vec![Inline::plain(format!(
            "This mail was met {} times in this run; {how}.",
            copies.count
        ))]));
    }
    blocks
}

fn row(field: &str, value: &str) -> Vec<Cell> {
    vec![
        Cell::new(vec![Inline::plain(field)]),
        Cell::new(vec![Inline::plain(value)]),
    ]
}

/// An address list as one line: `Name <address>` (the name quoted when it holds a character
/// that separates addresses), a bare address, an item that is not an address as written, and
/// a group as `Name: members;`.
fn addresses(list: &[MailAddress]) -> String {
    let mut pieces: Vec<String> = Vec::new();
    let mut i = 0;
    while let Some(item) = list.get(i) {
        match &item.group {
            Some(group) => {
                let mut members = Vec::new();
                while let Some(m) = list.get(i).filter(|m| m.group.as_ref() == Some(group)) {
                    members.extend(address(m));
                    i += 1;
                }
                pieces.push(format!("{group}: {};", members.join(", ")));
            }
            None => {
                pieces.extend(address(item));
                i += 1;
            }
        }
    }
    let mut out = String::new();
    for piece in pieces {
        if !out.is_empty() {
            // A group already ends in `;`.
            out.push_str(if out.ends_with(';') { " " } else { ", " });
        }
        out.push_str(&piece);
    }
    out
}

/// One item; `None` for the entry of an empty group.
fn address(item: &MailAddress) -> Option<String> {
    match (&item.name, &item.address) {
        (Some(name), Some(address)) => Some(format!("{} <{address}>", display_name(name))),
        (None, Some(address)) => Some(address.clone()),
        // Not an address: the item as written, never shaped as a name.
        (Some(text), None) => Some(text.clone()),
        (None, None) => None,
    }
}

/// A display name, quoted (RFC 5322 quoted-string) when it holds a special character.
fn display_name(name: &str) -> String {
    if !name.contains(|c| ",;:<>\"()@[]\\".contains(c)) {
        return name.to_string();
    }
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// One Damaged Info loss per header field whose value, as it reaches the header table or the
/// mail facts, holds U+FFFD: bytes that are not text, read as replacement characters by
/// `mimeparts` (raw 8-bit bytes that are not UTF-8, RFC 6532, or bytes of an encoded word that
/// its charset does not allow). The decoded values are checked (the subject, every display
/// name and address), and the raw value of the ids and the date, which are kept as written. A
/// field whose charset is named as one that cannot be decoded has its loss already
/// ([`Problem::UnknownCharset`]).
pub(crate) fn header_losses(message: &Message, losses: &mut Vec<Loss>) {
    let env = &message.envelope;
    let bad = |text: &str| text.contains(char::REPLACEMENT_CHARACTER);
    let bad_list = |list: &[Mailbox]| {
        list.iter().any(|m| {
            [&m.name, &m.address, &m.group]
                .into_iter()
                .flatten()
                .any(|t| bad(t))
        })
    };
    let mut fields: Vec<&str> = Vec::new();
    for (field, list) in [
        ("From", &env.from),
        ("To", &env.to),
        ("Cc", &env.cc),
        ("Bcc", &env.bcc),
        ("Reply-To", &env.reply_to),
    ] {
        if bad_list(list) {
            fields.push(field);
        }
    }
    if env.subject.as_deref().is_some_and(bad) {
        fields.push("Subject");
    }
    for field in RAW_FACT_FIELDS {
        if message.header(field).is_some_and(bad) {
            fields.push(field);
        }
    }
    for field in fields {
        let named = message.problems.iter().any(|p| {
            matches!(p, Problem::UnknownCharset { part, field: f, .. }
                if part == "0" && f.eq_ignore_ascii_case(field))
        });
        if !named {
            losses.push(loss(
                &format!("header/{field}"),
                format!(
                    "{field} holds bytes that are not text in its charset (or UTF-8 when none \
                     is named): they are read as replacement characters"
                ),
                LossReason::Damaged,
                Severity::Info,
            ));
        }
    }
}

/// The body text of the mail as blocks, with the losses of the body choice, the charsets and
/// the limits.
pub(crate) fn read(message: &Message, budget: &Budget, losses: &mut Vec<Loss>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut shown: Vec<&Part> = Vec::new();
    let mut html: Vec<&Part> = Vec::new();
    let mut missing: Vec<&Part> = Vec::new();
    for part in message.parts.iter().filter(|p| is_body_part(p)) {
        if is_body_text(part) {
            shown.push(part);
        } else if is_html(part) && part.bytes().is_some() {
            html.push(part);
        } else {
            missing.push(part);
        }
    }
    let mut stopped = false;
    let mut lines_read = 0usize;
    for part in &shown {
        let Some(bytes) = part.bytes() else {
            continue;
        };
        if stopped {
            break;
        }
        let text = part_text(part, bytes, losses);
        stopped = !push_paragraphs(
            &text,
            &part.id,
            budget,
            &mut lines_read,
            &mut blocks,
            losses,
        );
    }
    if shown.is_empty() {
        if !html.is_empty() {
            losses.push(html_loss(HTML_BODY, Severity::Warning));
        } else if !missing.is_empty() {
            losses.push(no_readable_body(&missing));
        }
    } else {
        let alternatives: Vec<Option<&str>> = shown
            .iter()
            .filter(|p| p.multipart.as_deref() == Some("multipart/alternative"))
            .map(|p| holder(&p.id))
            .collect();
        let version = |p: &Part| {
            alternatives.iter().any(|alt| match alt {
                None => true,
                Some(a) => p.id.strip_prefix(a).is_some_and(|r| r.starts_with('.')),
            })
        };
        if html.iter().any(|p| version(p)) {
            losses.push(html_loss(HTML_VERSION, Severity::Info));
        }
        if html.iter().any(|p| !version(p)) {
            losses.push(html_loss(HTML_BODY, Severity::Warning));
        }
    }
    blocks
}

fn html_loss(what: &str, severity: Severity) -> Loss {
    loss(
        "body/html",
        what.to_string(),
        LossReason::NotImplemented,
        severity,
    )
}

/// The loss of a mail whose body parts all have no bytes.
fn no_readable_body(missing: &[&Part]) -> Loss {
    let ids: Vec<&str> = missing.iter().map(|p| p.id.as_str()).collect();
    let named = match ids.as_slice() {
        [one] => format!("part {one} has"),
        many => format!("parts {} have", many.join(", ")),
    };
    loss(
        "body",
        format!(
            "no readable body: {named} no bytes (cut by a limit, or in a transfer encoding \
             that is not known)"
        ),
        LossReason::Damaged,
        Severity::Warning,
    )
}

/// The text of a body part: decoded by its charset, line ends as LF, `format=flowed` lines
/// joined.
fn part_text(part: &Part, bytes: &[u8], losses: &mut Vec<Loss>) -> String {
    let text = decode(part, bytes, losses);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let param = |name: &str| {
        part.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.trim())
    };
    if param("format").is_some_and(|v| v.eq_ignore_ascii_case("flowed")) {
        let delsp = param("delsp").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        unflow(&text, delsp)
    } else {
        text
    }
}

/// The bytes of a body part as text, by its `charset`. No charset (or US-ASCII): UTF-8 when
/// the bytes are valid UTF-8, else Windows-1252 with an Info loss (the usual 8-bit charset of
/// mails without a label; the read is a guess). A label mail-parser knows (its full set:
/// the WHATWG encodings, UTF-7 and the others, through [`mimeparts::decode_charset`]):
/// decoded by it, a Damaged loss when bytes were not valid there, a byte order mark dropped. A
/// label it does not know (or one WHATWG maps to the replacement encoding): read as UTF-8 with
/// replacement characters and a Damaged loss naming the part and the label.
fn decode(part: &Part, bytes: &[u8], losses: &mut Vec<Loss>) -> String {
    let at = format!("part/{}", part.id);
    let id = &part.id;
    let label = part
        .charset
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let ascii = label.is_none_or(|l| ASCII_LABELS.iter().any(|a| a.eq_ignore_ascii_case(l)));
    if ascii {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_string();
        }
        let named = match label {
            Some(l) => format!("names the charset {} but", shown_label(l)),
            None => "names no charset and".to_string(),
        };
        losses.push(loss(
            &at,
            format!("part {id} {named} is not UTF-8: read as Windows-1252"),
            LossReason::Uncertain,
            Severity::Info,
        ));
        return mimeparts::decode_charset("windows-1252", bytes)
            .map(|(text, _)| text)
            .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned());
    }
    let label = label.unwrap_or_default();
    match mimeparts::decode_charset(label, bytes) {
        Some((text, malformed)) => {
            if malformed {
                losses.push(loss(
                    &at,
                    format!(
                        "part {id} holds bytes that are not valid in its charset {}: they are \
                         read as replacement characters",
                        shown_label(label)
                    ),
                    LossReason::Damaged,
                    Severity::Info,
                ));
            }
            match text.strip_prefix('\u{FEFF}') {
                Some(rest) => rest.to_string(),
                None => text,
            }
        }
        None => {
            losses.push(loss(
                &at,
                format!(
                    "part {id} names the charset {}, which is not known: read as UTF-8 with \
                     replacement characters",
                    shown_label(label)
                ),
                LossReason::Damaged,
                Severity::Info,
            ));
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

/// `label` cut to [`MAX_LABEL_CHARS`] characters, with `...` when cut.
fn shown_label(label: &str) -> String {
    match label.char_indices().nth(MAX_LABEL_CHARS) {
        Some((end, _)) => format!("{}...", &label[..end]),
        None => label.to_string(),
    }
}

/// Joins the lines of `format=flowed` text (RFC 3676 section 4): a line that ends in a space
/// is soft broken and joins the next line of the same quote depth; one leading space (space
/// stuffing) is removed; with `delsp` the space of a soft break is deleted. A flowed line
/// followed by a line of another quote depth ends there (section 4.5), and the signature
/// separator `-- ` is never flowed (section 4.3). Quoted lines are written back with their
/// depth as `>` marks and one space.
fn unflow(text: &str, delsp: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    // The quote depth and the text of a paragraph whose last line was flowed.
    let mut open: Option<(usize, String)> = None;
    let line_of = |depth: usize, content: &str| {
        if depth == 0 {
            content.to_string()
        } else if content.is_empty() {
            ">".repeat(depth)
        } else {
            format!("{} {content}", ">".repeat(depth))
        }
    };
    for raw in text.split('\n') {
        let depth = raw.bytes().take_while(|&b| b == b'>').count();
        let rest = &raw[depth..];
        let content = rest.strip_prefix(' ').unwrap_or(rest);
        let signature = content == "-- ";
        if signature {
            // Neither fixed nor flowed (section 4.3): it ends an open paragraph of any depth
            // and is never joined to it.
            if let Some((d, acc)) = open.take() {
                out.push(line_of(d, &acc));
            }
            out.push(line_of(depth, content));
            continue;
        }
        let flowed = content.ends_with(' ');
        if let Some((d, acc)) = open.take_if(|(d, _)| *d != depth) {
            out.push(line_of(d, &acc));
        }
        let piece = if flowed && delsp {
            &content[..content.len() - 1]
        } else {
            content
        };
        let mut acc = open.take().map(|(_, acc)| acc).unwrap_or_default();
        acc.push_str(piece);
        if flowed {
            open = Some((depth, acc));
        } else {
            out.push(line_of(depth, &acc));
        }
    }
    if let Some((d, acc)) = open {
        out.push(line_of(d, &acc));
    }
    out.join("\n")
}

/// Adds the paragraphs of `text` (split at blank lines, lines kept apart by hard line breaks)
/// within the element and text limits and the time. Each line is charged as it is read (its
/// elements, and the paragraph's text up to it), so a refused line ends the read at once and
/// the lines before it are kept; the time is checked every [`CHECK_LINES`] lines, blank ones
/// included (`count` counts the lines of the whole body). Returns false when a limit stopped the read, with a
/// Warning loss at `body/<part id>`.
fn push_paragraphs(
    text: &str,
    part: &str,
    budget: &Budget,
    count: &mut usize,
    blocks: &mut Vec<Block>,
    losses: &mut Vec<Loss>,
) -> bool {
    let flush = |lines: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if lines.is_empty() {
            return;
        }
        let mut inlines = Vec::with_capacity(lines.len() * 2);
        for (i, line) in lines.drain(..).enumerate() {
            if i > 0 {
                inlines.push(Inline::LineBreak);
            }
            inlines.push(Inline::plain(line));
        }
        blocks.push(Block::paragraph(inlines));
    };
    let mut lines: Vec<&str> = Vec::new();
    // The text bytes of the paragraph in `lines`, line breaks included.
    let mut paragraph_bytes = 0usize;
    let mut stop: Option<&str> = None;
    for line in text.split('\n') {
        // Every line is a work step, a blank one too, so a part of only blank lines reaches
        // the time check.
        *count += 1;
        if count.is_multiple_of(CHECK_LINES) && budget.check_time().is_err() {
            stop = Some("time");
            break;
        }
        if line.trim().is_empty() {
            flush(&mut lines, blocks);
            paragraph_bytes = 0;
            continue;
        }
        if budget.add_elements(LINE_ELEMENTS).is_err() {
            stop = Some("element");
            break;
        }
        let bytes = paragraph_bytes + usize::from(!lines.is_empty()) + line.len();
        if budget.charge_text(bytes).is_err() {
            stop = Some("text");
            break;
        }
        paragraph_bytes = bytes;
        lines.push(line);
    }
    flush(&mut lines, blocks);
    match stop {
        None => true,
        Some(limit) => {
            losses.push(loss(
                &format!("body/{part}"),
                format!(
                    "the body text is cut by the {limit} limit in part {part}: the rest of the \
                     body is not read"
                ),
                LossReason::Limit,
                Severity::Warning,
            ));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unflow_keeps_fixed_lines() {
        assert_eq!(unflow("a\nb", false), "a\nb");
        assert_eq!(unflow("a \nb", false), "a b");
        assert_eq!(unflow("a \nb", true), "ab");
        assert_eq!(unflow("> a \n>> b", false), "> a \n>> b");
        assert_eq!(unflow("-- \nAnn", false), "-- \nAnn");
        assert_eq!(unflow("end ", false), "end ");
        assert_eq!(unflow("regards \n-- \nAnn", false), "regards \n-- \nAnn");
        assert_eq!(unflow("> soft \n> -- \n> Bo", true), "> soft\n> -- \n> Bo");
    }

    #[test]
    fn addresses_write_groups_and_unread_items() {
        let item = |name: Option<&str>, address: Option<&str>, group: Option<&str>| MailAddress {
            name: name.map(str::to_string),
            address: address.map(str::to_string),
            group: group.map(str::to_string),
        };
        assert_eq!(
            addresses(&[
                item(Some("A, B"), Some("a@example.com"), None),
                item(None, Some("b@example.com"), Some("Team")),
                item(Some("C"), Some("c@example.com"), Some("Team")),
                item(Some("just words"), None, None),
                item(None, None, Some("Empty")),
            ]),
            "\"A, B\" <a@example.com>, Team: b@example.com, C <c@example.com>; just words, \
             Empty: ;"
        );
    }

    #[test]
    fn long_labels_are_cut() {
        let label = "x".repeat(100);
        assert_eq!(shown_label(&label), format!("{}...", "x".repeat(64)));
        assert_eq!(shown_label("utf-8"), "utf-8");
    }
}
