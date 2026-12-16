// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The envelope of a mail: keys, thread, links, dates, addresses, direction, resource and
//! the losses of its header block. Every mail is built in code (RFC 5322 Appendix A shapes).

use std::sync::Arc;

use mailstore::{ContentKeyInput, MailboxPath, MailboxRole, content_key, id_key};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Bytes, Completeness, Confidence, Detection, DocLink, FormatId, Loss, LossReason, MailAddress,
    MailCopies, MailFacts, ReadOptions, Reader, Severity, Source,
};
use rezzer_read_mail::{MailRead, MailReader, MessageContext, SourceFormat, read_message};

fn source(bytes: &[u8], format: FormatId) -> Source {
    Source {
        path: None,
        name: "a.eml".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "mail".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

/// Lines joined with CRLF, as a mail is sent.
fn crlf(text: &str) -> Vec<u8> {
    text.lines().collect::<Vec<_>>().join("\r\n").into_bytes()
}

fn read_with(bytes: &[u8], ctx: &MessageContext<'_>) -> MailRead {
    read_message(
        &source(bytes, FormatId::Eml),
        ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(bytes: &[u8]) -> MailRead {
    read_with(bytes, &MessageContext::alone(SourceFormat::Eml))
}

fn facts(read: &MailRead) -> &MailFacts {
    read.outcome
        .document
        .facets
        .mail
        .as_ref()
        .expect("the read has mail facts")
}

fn key_of(id: &str) -> String {
    id_key(id).as_str().to_string()
}

fn link(kind: &str, key: &str) -> DocLink {
    DocLink {
        kind: kind.to_string(),
        target: format!("mail/{key}"),
    }
}

/// The losses at `location`.
fn losses_at<'a>(read: &'a MailRead, location: &str) -> Vec<&'a Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.location == location)
        .collect()
}

/// RFC 5322 Appendix A.1.1, the first message of the thread.
const A11: &str = "From: John Doe <jdoe@machine.example>
To: Mary Smith <mary@example.net>
Subject: Saying Hello
Date: Fri, 21 Nov 1997 09:55:06 -0600
Message-ID: <1234@local.machine.example>

This is a message just to say hello.
So, \"Hello\".
";

/// RFC 5322 Appendix A.2, the reply to A.1.1.
const A2: &str = "From: Mary Smith <mary@example.net>
To: John Doe <jdoe@machine.example>
Reply-To: \"Mary Smith: Personal Account\" <smith@home.example>
Subject: Re: Saying Hello
Date: Fri, 21 Nov 1997 10:01:10 -0600
Message-ID: <3456@example.net>
In-Reply-To: <1234@local.machine.example>
References: <1234@local.machine.example>

This is a reply to your hello.
";

/// RFC 5322 Appendix A.2, the reply to the reply.
const A2_THIRD: &str = "To: \"Mary Smith: Personal Account\" <smith@home.example>
From: John Doe <jdoe@machine.example>
Subject: Re: Saying Hello
Date: Fri, 21 Nov 1997 11:00:00 -0600
Message-ID: <abcd.1234@local.machine.example>
In-Reply-To: <3456@example.net>
References: <1234@local.machine.example> <3456@example.net>

This is a reply to your reply.
";

#[test]
fn rfc5322_a2_reply_has_keys_and_links() {
    let first = read(&crlf(A11));
    let reply = read(&crlf(A2));
    let third = read(&crlf(A2_THIRD));
    let first_key = key_of("1234@local.machine.example");
    let reply_key = key_of("3456@example.net");

    assert_eq!(facts(&first).key, first_key);
    assert_eq!(
        facts(&first).thread,
        first_key,
        "a first message is its own thread"
    );
    assert!(first.outcome.document.facets.links.is_empty());

    let m = facts(&reply);
    assert_eq!(m.id.as_deref(), Some("3456@example.net"));
    assert_eq!(m.key, reply_key);
    assert_eq!(m.id_from, None);
    assert_eq!(
        m.thread, first_key,
        "the thread key is the first message's key"
    );
    assert_eq!(m.date.as_deref(), Some("1997-11-21T10:01:10-06:00"));
    assert_eq!(m.date_written, None);
    assert_eq!(m.subject.as_deref(), Some("Re: Saying Hello"));
    assert_eq!(
        m.from,
        vec![MailAddress {
            name: Some("Mary Smith".into()),
            address: Some("mary@example.net".into()),
            group: None,
        }]
    );
    assert_eq!(
        m.reply_to,
        vec![MailAddress {
            name: Some("Mary Smith: Personal Account".into()),
            address: Some("smith@home.example".into()),
            group: None,
        }]
    );
    assert_eq!(m.in_reply_to.len(), 1);
    assert_eq!(m.in_reply_to[0].id, "1234@local.machine.example");
    assert_eq!(m.in_reply_to[0].key, first_key);
    assert_eq!(m.references.len(), 1);
    assert_eq!(m.references[0].key, first_key);
    assert_eq!(m.source_format, "eml");
    assert_eq!(
        reply.outcome.document.facets.links,
        vec![
            link("replies_to", &first_key),
            link("references", &first_key)
        ]
    );
    assert_eq!(
        reply.outcome.document.properties.title.as_deref(),
        Some("Re: Saying Hello")
    );
    assert_eq!(reply.outcome.completeness, Completeness::Complete);
    assert!(reply.outcome.document.losses.is_empty());
    assert!(reply.derived.is_empty());

    let t = facts(&third);
    assert_eq!(t.thread, first_key);
    assert_eq!(
        third.outcome.document.facets.links,
        vec![
            link("replies_to", &reply_key),
            link("references", &first_key),
            link("references", &reply_key),
        ]
    );
    let reader = third
        .outcome
        .document
        .source
        .reader
        .as_ref()
        .expect("reader info");
    assert_eq!(reader.id, "mail");
}

/// A.1.1 without its Message-ID.
fn without_id() -> String {
    A11.replace("Message-ID: <1234@local.machine.example>\n", "")
}

#[test]
fn mail_without_message_id_gets_a_content_key_and_a_loss() {
    let r = read(&crlf(&without_id()));
    let m = facts(&r);
    let expected = content_key(&ContentKeyInput {
        date: "Fri, 21 Nov 1997 09:55:06 -0600",
        from: "John Doe <jdoe@machine.example>",
        to: "Mary Smith <mary@example.net>",
        subject: "Saying Hello",
        first_part: b"This is a message just to say hello.\r\nSo, \"Hello\".",
    });
    assert_eq!(m.id, None);
    assert_eq!(m.key, expected.as_str());
    assert_eq!(m.thread, m.key, "a mail without ids is its own thread");
    assert_eq!(m.id_from.as_deref(), Some("content"));
    let losses = losses_at(&r, "header/Message-ID");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(
        losses[0].what,
        "no Message-ID: replies cannot point to this mail"
    );
    assert_eq!(losses[0].severity, Severity::Info);
    assert_eq!(
        m.resource.as_deref(),
        Some(format!("content:{}", m.key).as_str())
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn unusable_message_id_counts_as_none() {
    // `<@>` has no local part and no domain: `normalize_id` gives no id.
    let mail = A11.replace("<1234@local.machine.example>", "<@>");
    let r = read(&crlf(&mail));
    let m = facts(&r);
    assert_eq!(m.id, None, "an id that gives no key is no Message-ID");
    assert_eq!(m.id_from.as_deref(), Some("content"));
    let plain = read(&crlf(&without_id()));
    assert_eq!(
        m.key,
        facts(&plain).key,
        "the Message-ID field is not in the content key"
    );
    let losses = losses_at(&r, "header/Message-ID");
    assert_eq!(
        losses.len(),
        1,
        "one loss that names the written value: {losses:?}"
    );
    assert_eq!(
        losses[0].what,
        "the Message-ID field \"<@>\" holds no usable id: replies cannot point to this mail"
    );
    assert_eq!(losses[0].severity, Severity::Info);
}

#[test]
fn written_message_id_in_the_loss_is_cut_at_the_line_limit() {
    // 998 characters, the most RFC 5322 allows on one line, are shown whole; one more is cut.
    let shown = |value: &str| {
        let mail = A11.replace("<1234@local.machine.example>", value);
        let r = read(&crlf(&mail));
        losses_at(&r, "header/Message-ID")[0].what.clone()
    };
    let whole = format!("<{}>", "@".repeat(996));
    assert!(shown(&whole).contains(&format!("\"{whole}\"")));
    let long = format!("<{}>", "@".repeat(997));
    let what = shown(&long);
    assert!(!what.contains(&long), "{what}");
    assert!(what.contains(&format!("\"{}...\"", &long[..998])), "{what}");
}

#[test]
fn content_key_uses_the_first_leaf_part() {
    // The first leaf is base64; its decoded bytes are written here, not taken from the parser.
    let decoded: &[u8] = b"Outer text, first part.\r\n";
    let encoded = "T3V0ZXIgdGV4dCwgZmlyc3QgcGFydC4NCg==";
    let forward_text: &[u8] = b"Forwarded text.";
    let mail = format!(
        "From: a@example.com
To: b@example.net
Subject: Fwd: x
Date: Sat, 1 Jan 2022 10:00:00 +0000
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"outer\"

--outer
Content-Type: text/plain
Content-Transfer-Encoding: base64

{encoded}
--outer
Content-Type: message/rfc822

From: c@example.net
Subject: Inner

Forwarded text.
--outer--
"
    );
    let r = read(&crlf(&mail));
    let key = |first_part: &[u8]| {
        content_key(&ContentKeyInput {
            date: "Sat, 1 Jan 2022 10:00:00 +0000",
            from: "a@example.com",
            to: "b@example.net",
            subject: "Fwd: x",
            first_part,
        })
        .as_str()
        .to_string()
    };
    let m = facts(&r);
    assert_eq!(
        m.key,
        key(decoded),
        "the decoded bytes of the first leaf part"
    );
    assert_ne!(m.key, key(encoded.as_bytes()), "never the encoded bytes");
    assert_ne!(m.key, key(forward_text), "never a forward's part");

    // A forward first: the outer message's own first part is the forward part itself, never
    // the text inside it.
    let forward_first = format!(
        "From: a@example.com
To: b@example.net
Subject: Fwd: x
Date: Sat, 1 Jan 2022 10:00:00 +0000
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"outer\"

--outer
Content-Type: message/rfc822

From: c@example.net
Subject: Inner

Forwarded text.
--outer
Content-Type: text/plain
Content-Transfer-Encoding: base64

{encoded}
--outer--
"
    );
    let r = read(&crlf(&forward_first));
    let m = facts(&r);
    assert_ne!(m.key, key(forward_text), "never a forward's part");
    assert_ne!(
        m.key,
        key(decoded),
        "the first part, not the first text part"
    );
    let forward_part = crlf("From: c@example.net\nSubject: Inner\n\nForwarded text.");
    assert_eq!(m.key, key(&forward_part), "the forward part's own bytes");
}

/// A.1.1 with a header line added before the blank line.
fn with_header(line: &str) -> String {
    A11.replacen("\n\n", &format!("\n{line}\n\n"), 1)
}

#[test]
fn direction_rules() {
    let account = vec!["jdoe@machine.example".to_string()];
    let none: Vec<String> = Vec::new();
    let direction =
        |mail: &str, role: MailboxRole, addresses: &[String], known: Option<Option<String>>| {
            let mut ctx = MessageContext::alone(SourceFormat::Eml);
            ctx.role = role;
            ctx.account_addresses = addresses;
            ctx.known_direction = known;
            facts(&read_with(&crlf(mail), &ctx)).direction.clone()
        };
    // A.1.1 is from jdoe@machine.example; A.2 from mary@example.net.
    assert_eq!(
        direction(A11, MailboxRole::Sent, &none, None).as_deref(),
        Some("sent")
    );
    assert_eq!(
        direction(A2, MailboxRole::Sent, &account, None).as_deref(),
        Some("sent")
    );
    assert_eq!(
        direction(A11, MailboxRole::Other, &account, None),
        None,
        "own From"
    );
    assert_eq!(
        direction(A2, MailboxRole::Other, &account, None).as_deref(),
        Some("received"),
        "foreign From"
    );
    assert_eq!(
        direction(A2, MailboxRole::Other, &none, None).as_deref(),
        Some("received"),
        "a recognized mailbox that is not Sent"
    );
    assert_eq!(
        direction(A2, MailboxRole::Unknown, &none, None),
        None,
        "nothing known"
    );
    assert_eq!(
        direction(A2, MailboxRole::Unknown, &account, None).as_deref(),
        Some("received"),
        "addresses given and a foreign From"
    );
    assert_eq!(direction(A11, MailboxRole::Unknown, &account, None), None);
    // `received` needs a From address to compare: without one, no direction is guessed.
    let no_from = A2.replace("From: Mary Smith <mary@example.net>\n", "");
    assert_eq!(
        direction(&no_from, MailboxRole::Other, &none, None),
        None,
        "no From"
    );
    assert_eq!(
        direction(&no_from, MailboxRole::Other, &account, None),
        None
    );
    assert_eq!(
        direction(&no_from, MailboxRole::Unknown, &account, None),
        None
    );
    let unread_from = A2.replace("Mary Smith <mary@example.net>", "me at example dot org");
    assert_eq!(
        direction(&unread_from, MailboxRole::Other, &none, None),
        None,
        "only an unread From item"
    );
    assert_eq!(
        direction(&unread_from, MailboxRole::Unknown, &account, None),
        None
    );
    // One readable foreign address is enough, an unread item beside it does not count.
    let mixed = A2.replace(
        "From: Mary Smith <mary@example.net>",
        "From: just words, Mary Smith <mary@example.net>",
    );
    assert_eq!(
        direction(&mixed, MailboxRole::Other, &none, None).as_deref(),
        Some("received")
    );
    // Still `sent` without a From in a Sent mailbox.
    assert_eq!(
        direction(&no_from, MailboxRole::Sent, &none, None).as_deref(),
        Some("sent")
    );
    // The From address is compared lowercased.
    let shouting = A11.replace("jdoe@machine.example", "JDoe@Machine.Example");
    assert_eq!(
        direction(&shouting, MailboxRole::Other, &account, None),
        None
    );
    // A Gmail `Sent` label gives `sent` in a message of a Takeout export (`takeout`, which the
    // caller sets by the support of the file), at depth 0 only; elsewhere the header is any
    // sender's (spec line 108), whatever the format.
    let labelled = with_header("X-Gmail-Labels: Inbox,Sent,\"Work, 2020\"");
    let labelled_in = |format: SourceFormat, takeout: bool, depth: u32| {
        let mut ctx = MessageContext::alone(format);
        ctx.role = MailboxRole::Other;
        ctx.takeout = takeout;
        ctx.depth = depth;
        facts(&read_with(&crlf(&labelled), &ctx)).direction.clone()
    };
    assert_eq!(
        labelled_in(SourceFormat::Mbox, true, 0).as_deref(),
        Some("sent")
    );
    assert_eq!(
        labelled_in(SourceFormat::Mbox, true, 1).as_deref(),
        Some("received")
    );
    for format in [
        SourceFormat::Mbox,
        SourceFormat::Eml,
        SourceFormat::Emlx,
        SourceFormat::Maildir,
    ] {
        assert_eq!(
            labelled_in(format, false, 0).as_deref(),
            Some("received"),
            "{format:?}"
        );
    }
    assert_eq!(
        direction(&labelled, MailboxRole::Unknown, &none, None),
        None
    );
    let other_labels = with_header("X-Gmail-Labels: Inbox,\"Sent, old\"");
    let mut ctx = MessageContext::alone(SourceFormat::Mbox);
    ctx.role = MailboxRole::Other;
    ctx.takeout = true;
    assert_eq!(
        facts(&read_with(&crlf(&other_labels), &ctx))
            .direction
            .as_deref(),
        Some("received")
    );
    // A direction an earlier read fixed wins, `None` included.
    assert_eq!(direction(A2, MailboxRole::Sent, &none, Some(None)), None);
    assert_eq!(
        direction(
            A11,
            MailboxRole::Other,
            &account,
            Some(Some("received".into()))
        )
        .as_deref(),
        Some("received")
    );
}

/// Plan's call 4: the labels of the read message and of the other copies, folded, sorted,
/// each once; `Sent` is `sent`; skipped labels give nothing; a forwarded mail takes no labels
/// from its own header.
#[test]
fn labels_come_from_every_copy() {
    let labelled = with_header("X-Gmail-Labels: Work/2020,Opened,Inbox,\"Category Updates\",Sent");
    let mut takeout = MessageContext::alone(SourceFormat::Mbox);
    takeout.takeout = true;
    let alone = facts(&read_with(&crlf(&labelled), &takeout)).labels.clone();
    assert_eq!(alone, ["inbox", "sent", "work-2020"]);
    // Outside a Takeout export the header is any sender's: no labels of its own.
    for format in [
        SourceFormat::Mbox,
        SourceFormat::Eml,
        SourceFormat::Emlx,
        SourceFormat::Maildir,
    ] {
        let ctx = MessageContext::alone(format);
        let own = facts(&read_with(&crlf(&labelled), &ctx)).labels.clone();
        assert!(own.is_empty(), "{format:?}: {own:?}");
    }
    let mut ctx = MessageContext::alone(SourceFormat::Mbox);
    ctx.takeout = true;
    ctx.labels = vec!["Later".into(), "Important".into(), "Inbox".into()];
    let joined = facts(&read_with(&crlf(&labelled), &ctx)).labels.clone();
    assert_eq!(joined, ["inbox", "later", "sent", "work-2020"]);
    // Without a label of its own, the other copies' labels still count.
    let plain = facts(&read_with(&crlf(A11), &ctx)).labels.clone();
    assert_eq!(plain, ["inbox", "later"]);
    // A forwarded mail: its own header's labels file it in a mailbox the run never saw.
    let mut inner = MessageContext::alone(SourceFormat::Mbox);
    inner.takeout = true;
    inner.depth = 1;
    assert!(
        facts(&read_with(&crlf(&labelled), &inner))
            .labels
            .is_empty()
    );
}

/// One message's share of the Takeout support: an `X-Gmail-Labels` field with a value.
#[test]
fn a_head_with_gmail_labels_is_seen() {
    let head = |extra: &str| {
        format!("From: a@example.org\r\nMessage-ID: <h@example.org>\r\n{extra}\r\n").into_bytes()
    };
    assert!(rezzer_read_mail::head_has_gmail_labels(&head(
        "X-Gmail-Labels: Inbox\r\n"
    )));
    assert!(!rezzer_read_mail::head_has_gmail_labels(&head("")));
    assert!(!rezzer_read_mail::head_has_gmail_labels(&head(
        "X-Gmail-Labels:\r\n"
    )));
}

#[test]
fn description_is_a_fixed_template() {
    let description = |mail: &str| {
        read(&crlf(mail))
            .outcome
            .document
            .properties
            .description
            .clone()
    };
    assert_eq!(
        description(A2).as_deref(),
        Some("Mail from mary@example.net to 1 recipient, 1997-11-21T10:01:10-06:00")
    );
    let many = A2.replace(
        "To: John Doe <jdoe@machine.example>",
        "To: John Doe <jdoe@machine.example>, b@example.com\nCc: Team: c@example.com, d@example.com;\nBcc: Undisclosed recipients:;",
    );
    assert_eq!(
        description(&many).as_deref(),
        Some("Mail from mary@example.net to 4 recipients, 1997-11-21T10:01:10-06:00"),
        "To, Cc and Bcc items; an empty group is no recipient"
    );
    let cet = A2.replace("-0600", "CET");
    assert_eq!(
        description(&cet).as_deref(),
        Some("Mail from mary@example.net to 1 recipient, Fri, 21 Nov 1997 10:01:10 CET"),
        "a date that does not parse as written"
    );
    let undated = A2.replace("Date: Fri, 21 Nov 1997 10:01:10 -0600\n", "");
    assert_eq!(
        description(&undated).as_deref(),
        Some("Mail from mary@example.net to 1 recipient")
    );
    let unread_from = A2.replace("Mary Smith <mary@example.net>", "just words");
    assert_eq!(
        description(&unread_from).as_deref(),
        Some("Mail from just words to 1 recipient, 1997-11-21T10:01:10-06:00"),
        "an unread From item as written"
    );
    let no_from = A2.replace("From: Mary Smith <mary@example.net>\n", "");
    assert_eq!(
        description(&no_from).as_deref(),
        Some("Mail to 1 recipient, 1997-11-21T10:01:10-06:00")
    );
    let no_to = A2.replace("To: John Doe <jdoe@machine.example>\n", "");
    assert_eq!(
        description(&no_to).as_deref(),
        Some("Mail from mary@example.net to 0 recipients, 1997-11-21T10:01:10-06:00")
    );
}

#[test]
fn date_that_does_not_parse_is_kept_as_written_with_a_loss() {
    let r = read(&crlf(&A2.replace("-0600", "CET")));
    let m = facts(&r);
    assert_eq!(m.date, None);
    assert_eq!(
        m.date_written.as_deref(),
        Some("Fri, 21 Nov 1997 10:01:10 CET")
    );
    let losses = losses_at(&r, "header/Date");
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].severity, Severity::Info);
    assert!(losses[0].what.contains("kept as written"), "{losses:?}");
    // `-0000` has an instant: no loss, the offset as the mail says it.
    let r = read(&crlf(&A2.replace("-0600", "-0000")));
    assert_eq!(facts(&r).date.as_deref(), Some("1997-11-21T10:01:10-00:00"));
    assert!(losses_at(&r, "header/Date").is_empty());
}

#[test]
fn unread_address_items_are_kept_as_text_with_one_loss_per_field() {
    let mail = A2.replace(
        "To: John Doe <jdoe@machine.example>",
        "To: just words, <Saved by Blink>, b@example.com",
    );
    let r = read(&crlf(&mail));
    let m = facts(&r);
    assert_eq!(
        m.to,
        vec![
            MailAddress {
                name: Some("just words".into()),
                address: None,
                group: None,
            },
            MailAddress {
                name: Some("<Saved by Blink>".into()),
                address: None,
                group: None,
            },
            MailAddress {
                name: None,
                address: Some("b@example.com".into()),
                group: None,
            },
        ]
    );
    let losses = losses_at(&r, "header/To");
    assert_eq!(losses.len(), 1, "one loss for the field: {losses:?}");
    assert_eq!(losses[0].severity, Severity::Info);
    assert!(
        losses[0].what.contains('2'),
        "the count of unread items: {losses:?}"
    );
    assert!(losses_at(&r, "header/From").is_empty());
}

/// RFC 2049 Appendix A: `From: (mailbox in US-ASCII)` holds only a comment. The field is
/// kept as written with the loss of an unread item, never dropped.
#[test]
fn comment_only_address_fields_are_kept_as_written() {
    let mail = A2
        .replace(
            "From: Mary Smith <mary@example.net>",
            "From: (mailbox in US-ASCII)",
        )
        .replace(
            "To: John Doe <jdoe@machine.example>",
            "To: (address in US-ASCII)",
        );
    let r = read(&crlf(&mail));
    let m = facts(&r);
    let unread = |text: &str| MailAddress {
        name: Some(text.into()),
        address: None,
        group: None,
    };
    assert_eq!(m.from, vec![unread("(mailbox in US-ASCII)")]);
    assert_eq!(m.to, vec![unread("(address in US-ASCII)")]);
    for field in ["header/From", "header/To"] {
        let losses = losses_at(&r, field);
        assert_eq!(losses.len(), 1, "{field}: {losses:?}");
        assert!(losses[0].what.contains("kept as written"), "{losses:?}");
    }
}

#[test]
fn reference_that_gives_no_key_is_kept_without_a_link() {
    let mail = A2_THIRD.replace(
        "References: <1234@local.machine.example> <3456@example.net>",
        "References: <@> <3456@example.net>",
    );
    let r = read(&crlf(&mail));
    let m = facts(&r);
    assert_eq!(m.references.len(), 2);
    assert_eq!(m.references[0].id, "@");
    assert_eq!(
        m.references[0].key, "",
        "no key from an id that does not normalize"
    );
    let reply_key = key_of("3456@example.net");
    assert_eq!(
        m.thread, reply_key,
        "the first References id that normalizes"
    );
    assert_eq!(
        r.outcome.document.facets.links,
        vec![
            link("replies_to", &reply_key),
            link("references", &reply_key)
        ]
    );
    let losses = losses_at(&r, "header/References");
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].severity, Severity::Info);
}

#[test]
fn list_cut_is_a_named_loss() {
    let ids: Vec<String> = (0..1_005).map(|i| format!("<{i}@example.com>")).collect();
    let mail = A2.replace(
        "References: <1234@local.machine.example>",
        &format!("References: {}", ids.join(" ")),
    );
    let r = read(&crlf(&mail));
    assert_eq!(facts(&r).references.len(), 1_000);
    let losses = losses_at(&r, "header/References");
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(
        losses[0].what,
        "References cut at 1000 ids, 5 more not written"
    );
    assert_eq!(losses[0].why, LossReason::Limit);
    assert_eq!(losses[0].severity, Severity::Info);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
    // Addresses are counted as addresses.
    let to: Vec<String> = (0..1_002).map(|i| format!("u{i}@example.com")).collect();
    let mail = A2.replace(
        "To: John Doe <jdoe@machine.example>",
        &format!("To: {}", to.join(", ")),
    );
    let r = read(&crlf(&mail));
    let losses = losses_at(&r, "header/To");
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(
        losses[0].what,
        "To cut at 1000 addresses, 2 more not written"
    );
}

#[test]
fn unknown_charset_in_a_header_is_a_named_loss() {
    let mail = A2.replace(
        "Subject: Re: Saying Hello",
        "Subject: =?x-no-such-charset?Q?Hello?=",
    );
    let r = read(&crlf(&mail));
    let losses = losses_at(&r, "header/Subject");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(losses[0].what.contains("x-no-such-charset"), "{losses:?}");
    assert_eq!(losses[0].why, LossReason::Damaged);
    assert_eq!(losses[0].severity, Severity::Info);
}

#[test]
fn header_block_over_the_cap_is_a_named_loss() {
    // 300 KiB of one field, past the 256 KiB header cap.
    let long = format!("X-Padding: {}", "a".repeat(300 << 10));
    let mail = A2.replacen("Message-ID:", &format!("{long}\nMessage-ID:"), 1);
    let r = read(&crlf(&mail));
    let losses = losses_at(&r, "header");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].why, LossReason::Limit);
    assert_eq!(losses[0].severity, Severity::Warning);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
}

#[test]
fn folders_resource_copies_and_notes_come_from_the_context() {
    let note = Loss {
        location: "mbox".into(),
        what: "separator line without a date".into(),
        why: LossReason::Damaged,
        severity: Severity::Info,
    };
    let mut ctx = MessageContext::alone(SourceFormat::Maildir);
    ctx.folders = vec![
        MailboxPath(vec!["Archive".into(), "2019".into()]),
        MailboxPath(vec!["INBOX".into()]),
    ];
    ctx.role = MailboxRole::Other;
    ctx.copies = Some(MailCopies {
        count: 2,
        differ: true,
    });
    ctx.notes = vec![note.clone()];
    let r = read_with(&crlf(A2), &ctx);
    let m = facts(&r);
    assert_eq!(
        m.folders,
        vec!["Archive/2019".to_string(), "INBOX".to_string()]
    );
    assert_eq!(m.source_format, "maildir");
    assert_eq!(
        m.resource.as_deref(),
        Some("Archive/2019#mid:3456@example.net")
    );
    assert_eq!(
        m.copies,
        Some(MailCopies {
            count: 2,
            differ: true,
        })
    );
    assert_eq!(
        r.outcome.document.losses.last(),
        Some(&note),
        "notes come last"
    );

    // Alone: no folder.
    assert_eq!(
        facts(&read(&crlf(A2))).resource.as_deref(),
        Some("mid:3456@example.net")
    );
    // The id is percent-encoded (RFC 2392): `#`, `/`, `%`, `?` and space never stand bare.
    let odd = A2.replace("<3456@example.net>", "<a#b/c%d?e\"f g\"@Example.NET>");
    let r = read(&crlf(&odd));
    let resource = facts(&r).resource.clone().unwrap_or_default();
    assert!(resource.starts_with("mid:a%23b%2Fc%25d%3Fe"), "{resource}");
    assert!(
        resource.ends_with("@example.net"),
        "the domain normalized: {resource}"
    );
    assert!(!resource.contains(' '), "{resource}");
}

#[test]
fn mail_reader_reads_a_mail_file_alone() {
    let reader = MailReader;
    assert_eq!(reader.id(), "mail");
    assert_eq!(reader.formats(), &[FormatId::Eml, FormatId::Emlx]);
    let out = reader.read(
        &source(&crlf(A2), FormatId::Eml),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    let m = out.document.facets.mail.as_ref().expect("mail facts");
    assert_eq!(m.key, key_of("3456@example.net"));
    assert_eq!(m.folders, Vec::<String>::new());
    assert_eq!(m.direction, None);
    assert_eq!(m.source_format, "eml");
}

#[test]
fn bytes_that_are_no_mail_fail_with_a_loss() {
    let r = read(b"\r\njust a body, no header block");
    assert_eq!(r.outcome.completeness, Completeness::Failed);
    assert!(r.outcome.document.facets.mail.is_none());
    let losses = &r.outcome.document.losses;
    assert_eq!(losses.len(), 1, "{losses:?}");
    assert_eq!(losses[0].severity, Severity::Error);
    assert_eq!(losses[0].why, LossReason::Damaged);
}

/// A.1.1 without its Message-ID, its body under a transfer encoding no reader knows.
fn unknown_encoding(body: &str) -> String {
    without_id().replace(
        "\n\nThis is a message just to say hello.\nSo, \"Hello\".\n",
        &format!("\nMIME-Version: 1.0\nContent-Transfer-Encoding: x-weird\n\n{body}\n"),
    )
}

#[test]
fn content_key_never_hashes_missing_bytes() {
    let a = read(&crlf(&unknown_encoding("AAA")));
    let b = read(&crlf(&unknown_encoding("BBB")));
    assert_ne!(
        facts(&a).key,
        facts(&b).key,
        "different bodies, different keys"
    );
    let decoded = content_key(&ContentKeyInput {
        date: "Fri, 21 Nov 1997 09:55:06 -0600",
        from: "John Doe <jdoe@machine.example>",
        to: "Mary Smith <mary@example.net>",
        subject: "Saying Hello",
        first_part: b"",
    });
    assert_ne!(
        facts(&a).key,
        decoded.as_str(),
        "never a key over empty bytes"
    );
    let losses = losses_at(&a, "header/Message-ID");
    assert_eq!(losses.len(), 2, "{losses:?}");
    assert!(
        losses[1]
            .what
            .contains("made from the whole mail as written"),
        "{losses:?}"
    );
    assert_eq!(losses[1].severity, Severity::Info);
    // The same mail read twice gets the same key.
    assert_eq!(
        facts(&a).key,
        facts(&read(&crlf(&unknown_encoding("AAA")))).key
    );
}
