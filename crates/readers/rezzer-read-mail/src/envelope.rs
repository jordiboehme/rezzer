// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The envelope of a mail into [`MailFacts`]: keys, thread, dates, addresses, references,
//! direction, resource, the title and description, the links to other mails, and the losses
//! of the header block.

use mailstore::{
    ContentKeyInput, GmailLabel, MailKey, MailboxRole, content_key, gmail_label, id_key,
    normalize_id, parse_gmail_labels, raw_content_key, thread_key,
};
use mimeparts::{Caps, Envelope, Mailbox, Message, MimeError, Problem};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use rezzer_limits::Budget;
use rezzer_model::{
    Completeness, DocLink, Document, Loss, LossReason, MailAddress, MailFacts, MailRef,
    ReadOptions, ReadOutcome, ReaderInfo, Severity, Source, source_info,
};

use crate::{MailRead, MessageContext, READER_ID, body, parts};

/// The loss of a mail without a Message-ID field.
const NO_MESSAGE_ID: &str = "no Message-ID: replies cannot point to this mail";

/// The most characters of a written Message-ID a loss shows; past it the value is cut and
/// ends in `...`. 998: the longest line RFC 5322 section 2.1.1 allows, so the value of a
/// well-formed field is always shown whole, while a hostile field of 256 KiB stays out of the
/// loss.
const SHOWN_VALUE_CHARS: usize = 998;

/// The loss of a mail whose content key is made from the whole message as written.
const RAW_CONTENT_KEY: &str = "content key made from the whole mail as written: its first \
     part has no decoded bytes (cut by a limit, or in a transfer encoding that is not known)";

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

/// The caps of the parse a content key is made from. Fixed here, never taken from the read's
/// caps or from the `mimeparts` defaults: a key must not change when a cap does, or one mail
/// read under two settings would get two documents. The values are the `mimeparts` defaults
/// of 2026-12 (their reasons are on [`Caps`]). The read's caps ([`crate::parts::caps`]) differ
/// from these (a larger part limit, a deeper nesting), so a mail without a usable Message-ID
/// is parsed once more with these: one more bounded parse of the same bytes, under these caps,
/// and only for such mails (a mail with a Message-ID takes its key from the id).
pub(crate) fn key_caps() -> Caps {
    Caps {
        max_parts: 10_000,
        max_depth: 4,
        max_part_bytes: 64 << 20,
        max_header_bytes: 256 << 10,
        min_search_bytes: 4 << 20,
        max_total_header_bytes: 4 << 20,
        max_list_items: 1_000,
    }
}

pub(crate) fn read(
    src: &Source,
    ctx: &MessageContext<'_>,
    opts: &ReadOptions,
    budget: &Budget,
) -> MailRead {
    let mut info = source_info(src);
    info.reader = Some(ReaderInfo {
        id: READER_ID.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    });
    let mut doc = Document::new(info);
    let caps = parts::caps(budget.limits());
    let mut losses: Vec<Loss> = Vec::new();
    let Ok(bytes) = framed(src, ctx, &mut losses) else {
        doc.losses = losses;
        doc.losses.extend(ctx.notes.iter().cloned());
        return outcome(doc, Completeness::Failed);
    };
    let mut message = match mimeparts::parse(bytes, &caps) {
        Ok(message) => message,
        Err(error) => {
            let what = match error {
                MimeError::NotMime => "not a mail: no header field before the body".to_string(),
                MimeError::Damaged(why) => why,
            };
            doc.losses = losses;
            doc.losses
                .push(loss("document", what, LossReason::Damaged, Severity::Error));
            doc.losses.extend(ctx.notes.iter().cloned());
            return outcome(doc, Completeness::Failed);
        }
    };
    losses.extend(parts::problem_losses(&message, &caps));
    // The facts (the content key among them) are made from the message as framed, before the
    // bytes of a partial `.emlx` are filled in: a key never depends on whether those files
    // were found.
    let mut mail = facts(&message, bytes, &caps, ctx, &mut losses);
    parts::fill_partial(&mut message, ctx, &caps, budget, &mut losses);
    body::header_losses(&message, &mut losses);
    let sender = addresses("Sender", &message.envelope.sender, &mut losses);
    doc.body = body::head(&mail, &sender, ctx, budget, &mut losses);
    // The body choice, then the HTML parts (the parts table leaves out the parts they used),
    // then the table, then the body in part order.
    let mut shown = parts::Shown::of(&message);
    let mut html = body::read_html(&message, &shown, opts.extract_assets, budget);
    body::fall_back_cut_html(&message, &mut shown, &mut html, &mut losses);
    let parts = parts::read_parts(&message, ctx, &shown, &html.used, budget, &mut losses);
    // The quotes name the mail the `replies_to` link names: the first In-Reply-To id.
    let cite = mail
        .in_reply_to
        .first()
        .filter(|r| !r.key.is_empty())
        .map(|r| format!("mail/{}", r.key));
    let body = body::read(
        &message,
        &shown,
        html,
        cite.as_deref(),
        opts.extract_assets,
        budget,
        &mut losses,
    );
    doc.body.extend(body.blocks);
    doc.assets = body.assets;
    doc.facets.embedded = body.embedded;
    doc.facets.fields = body.fields;
    doc.facets.graphs = body.graphs;
    doc.facets.page = body.page;
    mail.attachments = parts.attachments;
    mail.forwards = parts.forwards;
    doc.facets.links = links(&mail);
    doc.facets.links.extend(parts.links);
    doc.body.extend(parts.table);
    doc.properties.title = mail
        .subject
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or(body.title);
    doc.properties.description = Some(description(&mail));
    // The language the mail gives (its own Content-Language), else the first HTML part's
    // (whole-branch review M-6).
    doc.properties.language = mail_language(&message).or(body.language);
    doc.facets.mail = Some(mail);
    doc.losses = losses;
    doc.losses.extend(ctx.notes.iter().cloned());
    let cut = body.cut
        || doc
            .losses
            .iter()
            .any(|l| l.why == LossReason::Limit || l.severity >= Severity::Warning);
    let completeness = if cut {
        Completeness::Partial
    } else {
        Completeness::Complete
    };
    let mut read = outcome(doc, completeness);
    read.outcome.blobs = body.blobs;
    read.derived = parts.derived;
    read
}

/// The first language tag of the mail's own top `Content-Language` field (RFC 3282: a list
/// of tags), trimmed; `None` without one. The field is within the header cap of the parse.
fn mail_language(message: &mimeparts::Message) -> Option<String> {
    let first = message
        .header("Content-Language")?
        .split(',')
        .next()?
        .trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// The bytes of the message: for an `.emlx` the range its count line frames (the plist after
/// it is never interpreted), for every other format the whole file.
///
/// A bad count line is a Damaged Warning, and the file is read as it is when it starts with a
/// header block. When it does not, the loss is an Error and there is no message (`Err`). A
/// cut message is never read: a count past the end of the file frames nothing. A count that
/// is too short leaves bytes after the message that are no property list: the message is read
/// as counted, with a Damaged Warning that it may be cut (a sniff of the first bytes, not an
/// interpretation of the plist).
fn framed<'a>(
    src: &'a Source,
    ctx: &MessageContext<'_>,
    losses: &mut Vec<Loss>,
) -> Result<&'a [u8], ()> {
    frame(src.bytes(), &src.name, ctx.source_format, losses)
}

/// [`framed`] on the bytes and name of a file: also what [`message_key`] frames, so the key
/// it gives is made from the same bytes as the read's.
fn frame<'a>(
    bytes: &'a [u8],
    name: &str,
    source_format: crate::SourceFormat,
    losses: &mut Vec<Loss>,
) -> Result<&'a [u8], ()> {
    if source_format != crate::SourceFormat::Emlx {
        return Ok(bytes);
    }
    let (what, cut) = match mailstore::parse_emlx(bytes, name) {
        Ok(emlx) if emlx.message.is_empty() => {
            ("emlx: the byte count line says 0 bytes".to_string(), false)
        }
        Ok(emlx) => {
            if let Some(after) = emlx.plist.as_ref().map(|r| &bytes[r.clone()])
                && !is_plist_start(after)
            {
                losses.push(loss(
                    "document",
                    "emlx: the bytes after the counted message are no property list: the \
                     count may be wrong, the message may be cut"
                        .to_string(),
                    LossReason::Damaged,
                    Severity::Warning,
                ));
            }
            return Ok(&bytes[emlx.message]);
        }
        Err(mailstore::EmlxError::NoCountLine) => {
            ("emlx: the first line is no byte count".to_string(), false)
        }
        Err(mailstore::EmlxError::CountPastEnd {
            declared,
            available,
        }) => (
            format!("emlx: the byte count line says {declared} bytes, but {available} follow it"),
            true,
        ),
    };
    if !cut && starts_with_header_block(bytes) {
        losses.push(loss(
            "document",
            format!("{what}: the file is read as a message as it is"),
            LossReason::Damaged,
            Severity::Warning,
        ));
        Ok(bytes)
    } else {
        let why = if cut {
            "the message is cut: not read"
        } else {
            "the file does not start with a header block: not read"
        };
        losses.push(loss(
            "document",
            format!("{what}; {why}"),
            LossReason::Damaged,
            Severity::Error,
        ));
        Err(())
    }
}

/// True when `after` (what follows a counted message) starts like Apple Mail's property list:
/// XML (`<?xml`, `<!DOCTYPE plist`, `<plist`) or `bplist00`, after any white space. Only
/// white space is no cut either: a line end after the message.
fn is_plist_start(after: &[u8]) -> bool {
    mailstore::plist_follows(after)
}

/// True when the file starts with a header block as the detection of `.eml` asks for: field
/// lines (a name of printable ASCII, a colon) and their continuations up to the first blank
/// line, with `From` and one of `Date`, `Subject`, `To`, `Message-ID`, `MIME-Version` or
/// `Received`.
fn starts_with_header_block(bytes: &[u8]) -> bool {
    let (mut from, mut other) = (false, false);
    for raw in bytes.split(|&b| b == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.is_empty() {
            break;
        }
        if line[0] == b' ' || line[0] == b'\t' {
            continue;
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return false;
        };
        let name = &line[..colon];
        if name.is_empty() || !name.iter().all(|b| b.is_ascii_graphic()) {
            return false;
        }
        if name.eq_ignore_ascii_case(b"From") {
            from = true;
        } else if [
            &b"Date"[..],
            b"Subject",
            b"To",
            b"Message-ID",
            b"MIME-Version",
            b"Received",
        ]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
        {
            other = true;
        }
    }
    from && other
}

fn outcome(document: Document, completeness: Completeness) -> MailRead {
    MailRead {
        outcome: ReadOutcome {
            document,
            completeness,
            blobs: Vec::new(),
            targets: Vec::new(),
        },
        derived: Vec::new(),
    }
}

pub(crate) fn loss(location: &str, what: String, why: LossReason, severity: Severity) -> Loss {
    Loss {
        location: location.to_string(),
        what,
        why,
        severity,
    }
}

/// The loss of a problem of the mail's own header block (part `0`) or of its lists; `None`
/// for a problem of a part ([`crate::parts::problem_losses`] maps every problem, once).
pub(crate) fn header_loss(problem: &Problem, caps: &Caps) -> Option<Loss> {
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
fn facts(
    message: &Message,
    raw: &[u8],
    caps: &Caps,
    ctx: &MessageContext<'_>,
    losses: &mut Vec<Loss>,
) -> MailFacts {
    let env = &message.envelope;
    let normalized = env.message_id.as_deref().and_then(normalize_id);
    let key = match &normalized {
        Some(id) => id_key(id),
        None => {
            let written = message.header("Message-ID").filter(|v| !v.is_empty());
            losses.push(match written {
                Some(value) => loss(
                    "header/Message-ID",
                    format!(
                        "the Message-ID field \"{}\" holds no usable id: replies cannot point \
                         to this mail",
                        shown(value)
                    ),
                    LossReason::Damaged,
                    Severity::Info,
                ),
                None => loss(
                    "header/Message-ID",
                    NO_MESSAGE_ID.to_string(),
                    LossReason::Unsupported,
                    Severity::Info,
                ),
            });
            own_content_key(message, raw, caps, losses)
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
    // The mailbox of the copy that was read; without one, the first of the sorted folders.
    let mailbox = ctx
        .mailbox
        .as_ref()
        .filter(|p| !p.0.is_empty())
        .map(|p| p.0.join("/"));
    let resource = resource(
        mailbox.as_deref().or(folders.first().map(String::as_str)),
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
        account: ctx.account.clone(),
        direction: None,
        labels: labels(env, ctx),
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

/// `value` cut to [`SHOWN_VALUE_CHARS`] characters, with `...` when cut.
fn shown(value: &str) -> String {
    match value.char_indices().nth(SHOWN_VALUE_CHARS) {
        Some((end, _)) => format!("{}...", &value[..end]),
        None => value.to_string(),
    }
}

/// The content key of a mail without a usable Message-ID, from the parse with [`key_caps`]
/// (`message` itself when `caps` are those): Date, From, To and Subject as the header block
/// holds them (unfolded), and the transfer-decoded bytes of the first part of the mail's own
/// (a `message/rfc822` part is the mail's own; the parts inside it are not).
///
/// Empty bytes are never hashed in place of missing ones: when that part has no decoded bytes
/// (cut by a cap, or in an unknown transfer encoding), or the parse fails, the key is
/// [`raw_content_key`] over the whole message as written, with an Info loss. Two mails with the
/// same four fields and different bodies must never share a key: one of them would be lost.
/// Two copies of one mail that differ in their bytes then get two documents, which only keeps
/// a copy.
pub(crate) fn own_content_key(
    message: &Message,
    raw: &[u8],
    caps: &Caps,
    losses: &mut Vec<Loss>,
) -> MailKey {
    let fixed = key_caps();
    let reparsed;
    let message = if *caps == fixed {
        message
    } else {
        match mimeparts::parse(raw, &fixed) {
            Ok(m) => {
                reparsed = m;
                &reparsed
            }
            Err(_) => return raw_key(message, raw, losses),
        }
    };
    let first_part = message
        .parts
        .iter()
        .find(|p| p.in_message.is_none())
        .and_then(|p| p.bytes());
    match first_part {
        Some(first_part) => content_key(&key_input(message, first_part)),
        None => raw_key(message, raw, losses),
    }
}

/// The Message-ID (as written, when it gives a key) and the key of a forwarded mail, as its
/// own read gives them: the id key of its normalized Message-ID, else its content key. The
/// bytes are parsed once with [`key_caps`], so a content key needs no second parse; `None`
/// when they hold no mail. Cost: one bounded parse per forward of the mail itself, whose bytes
/// are part of the mail (the forwards inside a forward are its own read's).
pub(crate) fn forward_key(bytes: &[u8]) -> Option<(Option<String>, MailKey)> {
    let fixed = key_caps();
    let message = mimeparts::parse(bytes, &fixed).ok()?;
    let env = &message.envelope;
    let normalized = env.message_id.as_deref().and_then(normalize_id);
    let key = match &normalized {
        Some(id) => id_key(id),
        None => own_content_key(&message, bytes, &fixed, &mut Vec::new()),
    };
    Some((normalized.and(env.message_id.clone()), key))
}

/// The key [`read`] gives the message in `bytes` (a file named `name` in `source_format`) in
/// `MailFacts::key`, without reading it, with the hash and size of the message bytes: the bytes
/// are framed as the read frames them and the key is made as for a forward ([`forward_key`]:
/// the id key of the normalized Message-ID, else the content key). `None` when the bytes frame
/// no message or hold no mail: the read gives no key then either.
pub(crate) fn message_key(
    bytes: &[u8],
    name: &str,
    source_format: crate::SourceFormat,
) -> Option<crate::MessageKey> {
    let framed = frame(bytes, name, source_format, &mut Vec::new()).ok()?;
    let (_, key) = forward_key(framed)?;
    Some(crate::MessageKey {
        key: key.as_str().to_string(),
        sha256: crate::parts::sha256_hex(framed),
        size: framed.len() as u64,
    })
}

/// The four header fields of a content key and the bytes after them.
fn key_input<'a>(message: &'a Message, bytes: &'a [u8]) -> ContentKeyInput<'a> {
    let field = |name: &str| message.header(name).unwrap_or_default();
    ContentKeyInput {
        date: field("Date"),
        from: field("From"),
        to: field("To"),
        subject: field("Subject"),
        first_part: bytes,
    }
}

/// [`raw_content_key`] over the whole message as written, with its loss.
fn raw_key(message: &Message, raw: &[u8], losses: &mut Vec<Loss>) -> MailKey {
    losses.push(loss(
        "header/Message-ID",
        RAW_CONTENT_KEY.to_string(),
        LossReason::Unsupported,
        Severity::Info,
    ));
    raw_content_key(&key_input(message, raw))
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
/// mailbox, `#content:<key>` in place of the id for a mail without one. The mailbox is the one
/// of the copy that was read (a choice that does not depend on the walk order), else the first
/// of the sorted folders, so the walk order never changes it. The mailbox path is kept
/// as written and may hold `#`; the id half never does (it is escaped), so the resource splits
/// at its last `#`.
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

/// The labels of the read message's own `X-Gmail-Labels`, as written, when they are Gmail's
/// filing: a message of a Takeout export ([`MessageContext::takeout`], spec line 108) at
/// depth 0. Anywhere else the field is a header any sender can write, and a forwarded mail
/// (depth above 0) was filed in a mailbox the run never saw: no labels.
fn own_gmail_labels(env: &Envelope, ctx: &MessageContext<'_>) -> Vec<String> {
    env.gmail_labels
        .as_deref()
        .filter(|_| ctx.takeout && ctx.depth == 0)
        .map(parse_gmail_labels)
        .unwrap_or_default()
}

/// The labels of the mail, folded, sorted, each once (plan's call 4, [`gmail_label`]): the
/// read message's own labels ([`own_gmail_labels`]) and the labels of the copies in `ctx`
/// (the walk takes them from Takeout mbox messages only). `Sent` gives `sent`, a label of the
/// user `label-<x>` gives `<x>` (the renderer writes the `label-`); labels that change after
/// the read, Gmail's own guesses and sync markers give none.
fn labels(env: &Envelope, ctx: &MessageContext<'_>) -> Vec<String> {
    let own = own_gmail_labels(env, ctx);
    let mut out: Vec<String> = own
        .iter()
        .chain(&ctx.labels)
        .filter_map(|label| match gmail_label(label) {
            GmailLabel::Sent => Some("sent".to_string()),
            GmailLabel::Tag(tag) => tag.strip_prefix("label-").map(str::to_string),
            GmailLabel::Skip => None,
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `sent` or `received`, or none: the direction an earlier read fixed; else `sent` in a Sent
/// mailbox, with a copy in one ([`MessageContext::sent_copy`]) or with a Gmail `Sent` label of
/// its own ([`own_gmail_labels`]); else `received` when the From field has at least one
/// address, none of them is one of the account's, and the mailbox is a known one that is not
/// Sent or the account's addresses are given; else none. Without a From address `received` is
/// never written: it would be a guess.
fn direction(mail: &MailFacts, env: &Envelope, ctx: &MessageContext<'_>) -> Option<String> {
    if let Some(known) = &ctx.known_direction {
        return known.clone();
    }
    let sent_label = own_gmail_labels(env, ctx)
        .iter()
        .any(|label| gmail_label(label) == GmailLabel::Sent);
    let readable: Vec<&str> = mail
        .from
        .iter()
        .filter_map(|m| m.address.as_deref())
        .collect();
    let own = readable.iter().any(|address| {
        let address = address.to_lowercase();
        ctx.account_addresses.contains(&address)
    });
    // Ruling N-1: with the user's own addresses, the read copy lying in Sent makes the mail
    // sent only when its From is one of them (a mail of someone else filed into Sent is not
    // sent). The engine applies the same check to the other copies (`sent_copy`).
    let sent_role = ctx.role == MailboxRole::Sent && (!ctx.accounts_given || own);
    if sent_role || ctx.sent_copy || sent_label {
        return Some("sent".to_string());
    }
    // `received` says the From is not the account's: without a From address to compare,
    // that would be a guess.
    if readable.is_empty() {
        return None;
    }
    let known = ctx.role == MailboxRole::Other || !ctx.account_addresses.is_empty();
    (!own && known).then(|| "received".to_string())
}

/// `Mail from <first From> to <n> recipients, <date>` (`recipient` when n is 1): the first From
/// item (its address, or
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
    let noun = if recipients == 1 {
        "recipient"
    } else {
        "recipients"
    };
    out.push_str(&format!(" to {recipients} {noun}"));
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
    use rezzer_limits::Limits;

    fn caps() -> Caps {
        crate::parts::caps(&Limits::default())
    }

    /// A mail without a Message-ID whose first part is nested two containers deep and is 40
    /// bytes of base64 text.
    const NESTED: &str = "From: a@example.com\r\nTo: b@example.net\r\nSubject: s\r\n\
        Date: Sat, 1 Jan 2022 10:00:00 +0000\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"o\"\r\n\r\n--o\r\n\
        Content-Type: multipart/alternative; boundary=\"i\"\r\n\r\n--i\r\n\
        Content-Type: text/plain\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        VGhlIGZpcnN0IHBhcnQgb2YgdGhlIG1haWwsIGZvcnR5IGJ5dGVzLg==\r\n--i--\r\n--o--\r\n";

    fn key_under(caps: &Caps) -> (MailKey, usize) {
        let message = mimeparts::parse(NESTED.as_bytes(), caps).expect("a mail");
        let mut losses = Vec::new();
        let key = own_content_key(&message, NESTED.as_bytes(), caps, &mut losses);
        (key, losses.len())
    }

    /// `message_key` parses with `key_caps` and the read with `parts::caps`: the Message-ID
    /// (and so the key) is the same on both sides only while the header caps agree. A change of
    /// the `mimeparts` defaults (which `parts::caps` takes) must show here, for any limits.
    #[test]
    fn the_read_and_the_key_parse_headers_alike() {
        let small = Limits {
            max_file_bytes: 1 << 10,
            ..Limits::default()
        };
        for limits in [Limits::default(), small] {
            let read = crate::parts::caps(&limits);
            let key = key_caps();
            assert_eq!(read.max_header_bytes, key.max_header_bytes);
            assert_eq!(read.max_total_header_bytes, key.max_total_header_bytes);
            assert_eq!(read.max_list_items, key.max_list_items);
            assert_eq!(read.min_search_bytes, key.min_search_bytes);
        }
    }

    #[test]
    fn content_key_does_not_change_with_the_caps_of_the_read() {
        let (key, losses) = key_under(&caps());
        assert_eq!(losses, 0, "the first part has its bytes");
        let first_part = b"The first part of the mail, forty bytes.";
        let expected = content_key(&ContentKeyInput {
            date: "Sat, 1 Jan 2022 10:00:00 +0000",
            from: "a@example.com",
            to: "b@example.net",
            subject: "s",
            first_part,
        });
        assert_eq!(key, expected);
        // Caps of the read that cut the first part, by size or by depth.
        let small = Caps {
            max_part_bytes: 10,
            ..caps()
        };
        let shallow = Caps {
            max_depth: 0,
            ..caps()
        };
        for cut in [small, shallow] {
            let message = mimeparts::parse(NESTED.as_bytes(), &cut).expect("a mail");
            assert!(
                message
                    .parts
                    .first()
                    .and_then(|p| p.bytes())
                    .is_none_or(|b| b != first_part),
                "the read's caps cut the first part"
            );
            assert_eq!(key_under(&cut), (key.clone(), 0), "{cut:?}");
        }
    }

    #[test]
    fn a_first_part_cut_under_the_key_caps_gives_a_raw_key() {
        // A first part over the key caps' part limit has no bytes there: the whole mail as
        // written is hashed, with a loss, and the read's caps do not change that.
        let body = "A".repeat((64 << 20) + 4);
        let mail = format!("From: a@example.com\r\nSubject: s\r\n\r\n{body}");
        let message = mimeparts::parse(mail.as_bytes(), &key_caps()).expect("a mail");
        let mut losses = Vec::new();
        let key = own_content_key(&message, mail.as_bytes(), &key_caps(), &mut losses);
        assert_eq!(key, raw_content_key(&key_input(&message, mail.as_bytes())));
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].what, RAW_CONTENT_KEY);
        let roomy = Caps {
            max_part_bytes: 128 << 20,
            ..key_caps()
        };
        let message = mimeparts::parse(mail.as_bytes(), &roomy).expect("a mail");
        let mut losses = Vec::new();
        assert_eq!(
            own_content_key(&message, mail.as_bytes(), &roomy, &mut losses),
            key
        );
    }

    #[test]
    fn key_caps_are_fixed() {
        assert_eq!(
            key_caps(),
            Caps {
                max_parts: 10_000,
                max_depth: 4,
                max_part_bytes: 64 << 20,
                max_header_bytes: 256 << 10,
                min_search_bytes: 4 << 20,
                max_total_header_bytes: 4 << 20,
                max_list_items: 1_000,
            }
        );
    }

    fn one(problem: Problem) -> Option<Loss> {
        header_loss(&problem, &caps())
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
