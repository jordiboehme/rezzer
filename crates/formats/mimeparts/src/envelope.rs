// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The envelope of a message: its typed mail headers, built from the raw field values that
//! [`crate::Message::headers`] holds. The address, date, id and trace fields stay raw in
//! mail-parser (`RAW_HEADERS`); the `addr` and `date` modules read them here.

use crate::{MailDate, Mailbox, Problem, parse_date, parse_ids, parse_mailboxes};

/// The typed mail headers of a message. A field that is missing is `None` or empty; a field
/// that does not parse keeps its text where the type has room for it ([`MailDate::written`],
/// [`Mailbox::name`]) and is never guessed. The fields as written stay in
/// [`crate::Message::headers`]. Each field is read from its first occurrence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Envelope {
    /// The id of `Message-ID`, unfolded, brackets removed: the first bracket's text, or
    /// without brackets the value with comments dropped and trimmed (plan decision 2, so
    /// `normalize_id` can apply it); `None` when missing, empty, `<>` first, or a bracket
    /// with a second `<` in it.
    pub message_id: Option<String>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    /// `Subject` with RFC 2047 encoded words decoded; `None` when missing or empty.
    pub subject: Option<String>,
    pub date: Option<MailDate>,
    pub from: Vec<Mailbox>,
    pub sender: Vec<Mailbox>,
    pub reply_to: Vec<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    /// The date after the last `;` outside comments of the first (topmost, so the latest)
    /// `Received` field in header order; `None` when there is no `Received` field or the first has no `;`.
    pub delivered: Option<MailDate>,
    /// `X-Gmail-Labels` as written; `None` when missing or empty.
    pub gmail_labels: Option<String>,
}

impl Envelope {
    /// Builds the envelope from the top header fields in order (name, unfolded value),
    /// keeping at most `max` ids or addresses per field; each cut field is named in
    /// `problems`.
    pub(crate) fn build(
        headers: &[(String, String)],
        max: usize,
        problems: &mut Vec<Problem>,
    ) -> Envelope {
        let first = |name: &str| {
            headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        };
        let text = |name: &str| first(name).filter(|v| !v.is_empty()).map(str::to_string);
        let mut cut = |name: &str, more: u64| {
            if more > 0 {
                problems.push(Problem::ListCut {
                    field: name.to_string(),
                    more,
                });
            }
        };
        let mut mailboxes = |name: &str| listed(name, first(name), max, parse_mailboxes, &mut cut);
        let from = mailboxes("From");
        let sender = mailboxes("Sender");
        let reply_to = mailboxes("Reply-To");
        let to = mailboxes("To");
        let cc = mailboxes("Cc");
        let bcc = mailboxes("Bcc");
        let mut ids = |name: &str| listed(name, first(name), max, parse_ids, &mut cut);
        let in_reply_to = ids("In-Reply-To");
        let references = ids("References");
        Envelope {
            message_id: first("Message-ID").and_then(crate::addr::message_id),
            in_reply_to,
            references,
            subject: text("Subject"),
            date: first("Date").map(parse_date),
            from,
            sender,
            reply_to,
            to,
            cc,
            bcc,
            delivered: first("Received")
                .and_then(|v| {
                    let semicolon = crate::addr::last_semicolon(v)?;
                    v.get(semicolon + 1..)
                })
                .map(|date| parse_date(date.trim())),
            gmail_labels: text("X-Gmail-Labels"),
        }
    }
}

/// The items of the list field `name` (its first value, if any) read by `parse` up to `max`;
/// the count of items past `max` goes to `cut`.
fn listed<T>(
    name: &str,
    value: Option<&str>,
    max: usize,
    parse: fn(&str, usize) -> (Vec<T>, u64),
    cut: &mut impl FnMut(&str, u64),
) -> Vec<T> {
    let Some(value) = value else {
        return Vec::new();
    };
    let (list, more) = parse(value, max);
    cut(name, more);
    list
}
