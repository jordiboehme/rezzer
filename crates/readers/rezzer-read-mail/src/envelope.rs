// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The envelope of a mail into [`MailFacts`]: keys, thread, dates, addresses, references,
//! direction, resource, the title and description, the links to other mails, and the losses
//! of the header block.

use mailstore::{
    ContentKeyInput, GmailLabel, MailKey, MailboxRole, content_key, gmail_label, id_key,
    normalize_id, parse_gmail_labels, thread_key,
};
use mimeparts::{Caps, Envelope, Mailbox, Message, MimeError, Problem};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use rezzer_limits::Budget;
use rezzer_model::{
    Completeness, DocLink, Document, Loss, LossReason, MailAddress, MailFacts, MailRef,
    ReadOptions, ReadOutcome, ReaderInfo, Severity, Source, source_info,
};

use crate::{MailRead, MessageContext, READER_ID};

/// The loss of a mail without a usable Message-ID.
const NO_MESSAGE_ID: &str = "no Message-ID: replies cannot point to this mail";

/// The characters of a Message-ID that are percent-encoded in a `mid:` resource (RFC 2392,
/// which asks for the escapes of RFC 1738). Besides the controls (and every byte that is not
/// ASCII, which [`utf8_percent_encode`] always encodes): `%` so an escape is never ambiguous,
/// `#` because the resource splits there into mailbox path and id, `/` and `?` so no reader
/// takes part of the id for a path or a query, space and `"` because RFC 1738 forbids them
/// bare, and `<>[]\^`{|}` which RFC 1738 calls unsafe.
const MID_ESCAPED: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'?')
    .add(b'<')
    .add(b'>')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// The caps of the MIME parse of one mail: the defaults of `mimeparts`. The one place that
/// sets them.
pub(crate) fn caps() -> Caps {
    Caps::default()
}

pub(crate) fn read(
    src: &Source,
    ctx: &MessageContext<'_>,
    _opts: &ReadOptions,
    _budget: &Budget,
) -> MailRead {
    let mut info = source_info(src);
    info.reader = Some(ReaderInfo {
        id: READER_ID.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    });
    let mut doc = Document::new(info);
    let caps = caps();
    let message = match mimeparts::parse(src.bytes(), &caps) {
        Ok(message) => message,
        Err(error) => {
            let what = match error {
                MimeError::NotMime => "not a mail: no header field before the body".to_string(),
                MimeError::Damaged(why) => why,
            };
            doc.losses
                .push(loss("document", what, LossReason::Damaged, Severity::Error));
            doc.losses.extend(ctx.notes.iter().cloned());
            return outcome(doc, Completeness::Failed);
        }
    };
    let mut losses = header_losses(&message.problems, &caps);
    let mail = facts(&message, ctx, &mut losses);
    doc.facets.links = links(&mail);
    doc.properties.title = mail.subject.clone();
    doc.properties.description = Some(description(&mail));
    doc.facets.mail = Some(mail);
    doc.losses = losses;
    doc.losses.extend(ctx.notes.iter().cloned());
    let cut = doc
        .losses
        .iter()
        .any(|l| l.why == LossReason::Limit || l.severity >= Severity::Warning);
    let completeness = if cut {
        Completeness::Partial
    } else {
        Completeness::Complete
    };
    outcome(doc, completeness)
}

fn outcome(document: Document, completeness: Completeness) -> MailRead {
    MailRead {
        outcome: ReadOutcome {
            document,
            completeness,
            blobs: Vec::new(),
        },
        derived: Vec::new(),
    }
}

fn loss(location: &str, what: String, why: LossReason, severity: Severity) -> Loss {
    Loss {
        location: location.to_string(),
        what,
        why,
        severity,
    }
}

/// The losses of the problems of the mail's own header block (part `0`) and of its lists, in
/// problem order. The problems of the parts are not mapped here.
pub(crate) fn header_losses(problems: &[Problem], caps: &Caps) -> Vec<Loss> {
    problems
        .iter()
        .filter_map(|problem| header_loss(problem, caps))
        .collect()
}

fn header_loss(problem: &Problem, caps: &Caps) -> Option<Loss> {
    Some(match problem {
        Problem::ListCut { field, more } => {
            let unit = if is_id_field(field) {
                "ids"
            } else {
                "addresses"
            };
            loss(
                &format!("header/{field}"),
                format!(
                    "{field} cut at {} {unit}, {more} more not written",
                    caps.max_list_items
                ),
                LossReason::Limit,
                Severity::Info,
            )
        }
        Problem::UnknownCharset { part, field, label } if part == "0" => loss(
            &format!("header/{field}"),
            format!(
                "{field} names the charset {label}, which cannot be decoded: its text is read \
                 with replacement characters or kept as written"
            ),
            LossReason::Damaged,
            Severity::Info,
        ),
        Problem::HeaderTooLarge { part, size } if part == "0" => loss(
            "header",
            format!(
                "the header block of {size} bytes is over the limit of {} bytes: the fields \
                 past the limit are not read",
                caps.max_header_bytes
            ),
            LossReason::Limit,
            Severity::Warning,
        ),
        Problem::HeadersTotalCut { part, parts, .. } if part == "0" => loss(
            "header",
            format!(
                "the header bytes of the mail are over the limit of {} bytes: the fields of \
                 the header block past the limit are not read ({parts} header blocks cut in \
                 all)",
                caps.max_total_header_bytes
            ),
            LossReason::Limit,
            Severity::Warning,
        ),
        Problem::Malformed { part, what } if part == "0" => loss(
            "header",
            format!("the header block is damaged ({what}) and was read leniently"),
            LossReason::Damaged,
            Severity::Info,
        ),
        _ => return None,
    })
}

/// The fields whose items are Message-IDs.
fn is_id_field(field: &str) -> bool {
    field.eq_ignore_ascii_case("References") || field.eq_ignore_ascii_case("In-Reply-To")
}

/// The mail facts of `message`, with the losses of fields kept raw or left out.
fn facts(message: &Message, ctx: &MessageContext<'_>, losses: &mut Vec<Loss>) -> MailFacts {
    let env = &message.envelope;
    let normalized = env.message_id.as_deref().and_then(normalize_id);
    let key = match &normalized {
        Some(id) => id_key(id),
        None => {
            let written = message.header("Message-ID").is_some_and(|v| !v.is_empty());
            if written {
                losses.push(loss(
                    "header/Message-ID",
                    "the Message-ID field holds no usable id: it is left out".to_string(),
                    LossReason::Damaged,
                    Severity::Info,
                ));
            }
            losses.push(loss(
                "header/Message-ID",
                NO_MESSAGE_ID.to_string(),
                LossReason::Unsupported,
                Severity::Info,
            ));
            own_content_key(message)
        }
    };
    let (date, date_written) = date(env, losses);
    let mut addresses = |field: &str, list: &[Mailbox]| addresses(field, list, losses);
    let from = addresses("From", &env.from);
    let to = addresses("To", &env.to);
    let cc = addresses("Cc", &env.cc);
    let bcc = addresses("Bcc", &env.bcc);
    let reply_to = addresses("Reply-To", &env.reply_to);
    let in_reply_to = refs("In-Reply-To", &env.in_reply_to, losses);
    let references = refs("References", &env.references, losses);
    let mut folders: Vec<String> = ctx.folders.iter().map(|p| p.0.join("/")).collect();
    folders.sort();
    folders.dedup();
    let resource = resource(
        folders.first().map(String::as_str),
        normalized.as_deref(),
        &key,
    );
    let mut mail = MailFacts {
        id: normalized.as_ref().and(env.message_id.clone()),
        key: key.as_str().to_string(),
        id_from: normalized.is_none().then(|| "content".to_string()),
        thread: thread_key(&env.references, &env.in_reply_to, &key)
            .as_str()
            .to_string(),
        date,
        date_written,
        subject: env.subject.clone(),
        from,
        to,
        cc,
        bcc,
        reply_to,
        folders,
        direction: None,
        labels: Vec::new(),
        source_format: ctx.source_format.name().to_string(),
        resource: Some(resource),
        in_reply_to,
        references,
        attachments: Vec::new(),
        forwards: Vec::new(),
        copies: ctx.copies.clone(),
    };
    mail.direction = direction(&mail, env, ctx);
    mail
}

/// The content key of a mail without a usable Message-ID: Date, From, To and Subject as the
/// header block holds them (unfolded), and the transfer-decoded bytes of the first part of the
/// mail's own (a `message/rfc822` part is the mail's own; the parts inside it are not).
fn own_content_key(message: &Message) -> MailKey {
    let field = |name: &str| message.header(name).unwrap_or_default();
    let first_part = message
        .parts
        .iter()
        .find(|p| p.in_message.is_none())
        .and_then(|p| p.bytes())
        .unwrap_or_default();
    content_key(&ContentKeyInput {
        date: field("Date"),
        from: field("From"),
        to: field("To"),
        subject: field("Subject"),
        first_part,
    })
}

/// `date` (RFC 3339 with the mail's own offset) when the Date field has an instant, else
/// `date_written` (the field as written) with a loss naming the field.
fn date(env: &Envelope, losses: &mut Vec<Loss>) -> (Option<String>, Option<String>) {
    let Some(date) = &env.date else {
        return (None, None);
    };
    if let Some(rfc3339) = &date.rfc3339 {
        return (Some(rfc3339.clone()), None);
    }
    let written = date.written.trim();
    if written.is_empty() {
        return (None, None);
    }
    losses.push(loss(
        "header/Date",
        "the Date field is not read as a date (a zone or form whose instant is not known): it \
         is kept as written"
            .to_string(),
        LossReason::Unsupported,
        Severity::Info,
    ));
    (None, Some(written.to_string()))
}

/// The items of an address field one by one. An item that is not an address keeps its text
/// in `name` (never a guessed address); one loss per field counts such items.
fn addresses(field: &str, list: &[Mailbox], losses: &mut Vec<Loss>) -> Vec<MailAddress> {
    let unread = list
        .iter()
        .filter(|m| m.address.is_none() && m.name.is_some())
        .count();
    if unread > 0 {
        losses.push(loss(
            &format!("header/{field}"),
            format!("{field}: {unread} items are not read as addresses, kept as written"),
            LossReason::Damaged,
            Severity::Info,
        ));
    }
    list.iter()
        .map(|m| MailAddress {
            name: m.name.clone(),
            address: m.address.clone(),
            group: m.group.clone(),
        })
        .collect()
}

/// The mails an id field names. The key comes only from the [`normalize_id`] form; an id
/// without one is kept without a key (and without a link), and one loss per field counts
/// such ids.
fn refs(field: &str, ids: &[String], losses: &mut Vec<Loss>) -> Vec<MailRef> {
    let refs: Vec<MailRef> = ids
        .iter()
        .map(|id| MailRef {
            id: id.clone(),
            key: normalize_id(id)
                .map(|n| id_key(&n).as_str().to_string())
                .unwrap_or_default(),
        })
        .collect();
    let keyless = refs.iter().filter(|r| r.key.is_empty()).count();
    if keyless > 0 {
        losses.push(loss(
            &format!("header/{field}"),
            format!("{field}: {keyless} ids give no key, kept without a link"),
            LossReason::Damaged,
            Severity::Info,
        ));
    }
    refs
}

/// Where the mail is, from the mail and its mailbox only (never a file name or a position):
/// `<mailbox path>#mid:<id>` (RFC 2392, the id percent-encoded), `mid:<id>` without a known
/// mailbox, `#content:<key>` in place of the id for a mail without one. The mailbox is the
/// first of the sorted folders, so the walk order never changes it.
fn resource(folder: Option<&str>, normalized: Option<&str>, key: &MailKey) -> String {
    let fragment = match normalized {
        Some(id) => format!("mid:{}", utf8_percent_encode(id, MID_ESCAPED)),
        None => format!("content:{}", key.as_str()),
    };
    match folder {
        Some(folder) => format!("{folder}#{fragment}"),
        None => fragment,
    }
}

/// `sent` or `received`, or none: the direction an earlier read fixed; else `sent` in a Sent
/// mailbox or with a Gmail `Sent` label; else `received` when no From address is one of the
/// account's and the mailbox is a known one that is not Sent or the account's addresses are
/// given; else none.
fn direction(mail: &MailFacts, env: &Envelope, ctx: &MessageContext<'_>) -> Option<String> {
    if let Some(known) = &ctx.known_direction {
        return known.clone();
    }
    let sent_label = env.gmail_labels.as_deref().is_some_and(|raw| {
        parse_gmail_labels(raw)
            .iter()
            .any(|label| gmail_label(label) == GmailLabel::Sent)
    });
    if ctx.role == MailboxRole::Sent || sent_label {
        return Some("sent".to_string());
    }
    let own = mail
        .from
        .iter()
        .filter_map(|m| m.address.as_deref())
        .any(|address| {
            let address = address.to_lowercase();
            ctx.account_addresses.contains(&address)
        });
    let known = ctx.role == MailboxRole::Other || !ctx.account_addresses.is_empty();
    (!own && known).then(|| "received".to_string())
}

/// `Mail from <first From> to <n> recipients, <date>`: the first From item (its address, or
/// the item as written when it is no address), the count of To, Cc and Bcc items (an empty
/// group is none), the date (RFC 3339, else as written). `from <x> ` is left out without a
/// From item, `, <date>` without a date.
fn description(mail: &MailFacts) -> String {
    let mut out = "Mail".to_string();
    let first = mail
        .from
        .iter()
        .find_map(|m| m.address.as_deref().or(m.name.as_deref()));
    if let Some(first) = first {
        out.push_str(&format!(" from {first}"));
    }
    let recipients = [&mail.to, &mail.cc, &mail.bcc]
        .into_iter()
        .flatten()
        .filter(|m| m.address.is_some() || m.name.is_some())
        .count();
    out.push_str(&format!(" to {recipients} recipients"));
    if let Some(date) = mail.date.as_deref().or(mail.date_written.as_deref()) {
        out.push_str(&format!(", {date}"));
    }
    out
}

/// The links a mail states: `replies_to` the first In-Reply-To mail, `references` each
/// References mail, each only with a key.
fn links(mail: &MailFacts) -> Vec<DocLink> {
    let link = |kind: &str, r: &MailRef| {
        (!r.key.is_empty()).then(|| DocLink {
            kind: kind.to_string(),
            target: format!("mail/{}", r.key),
        })
    };
    mail.in_reply_to
        .first()
        .and_then(|r| link("replies_to", r))
        .into_iter()
        .chain(mail.references.iter().filter_map(|r| link("references", r)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(problem: Problem) -> Option<Loss> {
        let mut losses = header_losses(&[problem], &caps());
        assert!(losses.len() <= 1);
        losses.pop()
    }

    #[test]
    fn each_header_problem_is_a_named_loss() {
        let cut = one(Problem::ListCut {
            field: "In-Reply-To".into(),
            more: 3,
        })
        .expect("a loss");
        assert_eq!(cut.location, "header/In-Reply-To");
        assert_eq!(cut.what, "In-Reply-To cut at 1000 ids, 3 more not written");
        assert_eq!((cut.why, cut.severity), (LossReason::Limit, Severity::Info));

        let cut = one(Problem::ListCut {
            field: "Cc".into(),
            more: 1,
        })
        .expect("a loss");
        assert_eq!(cut.what, "Cc cut at 1000 addresses, 1 more not written");

        let charset = one(Problem::UnknownCharset {
            part: "0".into(),
            field: "From".into(),
            label: "x-unknown".into(),
        })
        .expect("a loss");
        assert_eq!(charset.location, "header/From");
        assert!(charset.what.contains("x-unknown"));
        assert_eq!(
            (charset.why, charset.severity),
            (LossReason::Damaged, Severity::Info)
        );

        let large = one(Problem::HeaderTooLarge {
            part: "0".into(),
            size: 300_000,
        })
        .expect("a loss");
        assert_eq!(large.location, "header");
        assert!(large.what.contains("300000") && large.what.contains("262144"));
        assert_eq!(
            (large.why, large.severity),
            (LossReason::Limit, Severity::Warning)
        );

        let total = one(Problem::HeadersTotalCut {
            part: "0".into(),
            offset: 0,
            parts: 7,
            ids: vec!["0".into()],
        })
        .expect("a loss");
        assert_eq!(total.location, "header");
        assert!(total.what.contains("7 header blocks"));
        assert_eq!(
            (total.why, total.severity),
            (LossReason::Limit, Severity::Warning)
        );

        let malformed = one(Problem::Malformed {
            part: "0".into(),
            what: "no_blank_line",
        })
        .expect("a loss");
        assert_eq!(malformed.location, "header");
        assert!(malformed.what.contains("no_blank_line"));
        assert_eq!(
            (malformed.why, malformed.severity),
            (LossReason::Damaged, Severity::Info)
        );
    }

    #[test]
    fn problems_of_parts_are_not_header_losses() {
        for problem in [
            Problem::UnknownCharset {
                part: "2".into(),
                field: "Content-Type".into(),
                label: "x-unknown".into(),
            },
            Problem::HeaderTooLarge {
                part: "1.2".into(),
                size: 300_000,
            },
            Problem::HeadersTotalCut {
                part: "3".into(),
                offset: 10,
                parts: 2,
                ids: vec!["3".into()],
            },
            Problem::Malformed {
                part: "1".into(),
                what: "missing_delimiter",
            },
            Problem::DepthCut { part: "2".into() },
            Problem::PartsCut { more: 1 },
            Problem::PartTooLarge {
                part: "2".into(),
                size: 1,
            },
            Problem::BadTransferEncoding { part: "2".into() },
            Problem::Unterminated,
            Problem::SearchCut {
                part: "2".into(),
                offset: 0,
            },
        ] {
            assert_eq!(one(problem.clone()), None, "{problem:?}");
        }
    }
}
