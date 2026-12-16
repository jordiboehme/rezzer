// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of a mail: the choice of the text parts, their charsets, `format=flowed`, the
//! header table and the copies note. Every mail is built in code (CPython `msg_15` and RFC
//! 3676 shapes, rewritten with example.com names).

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, FormatId, Inline, Loss, LossReason,
    MailCopies, ReadOptions, Severity, Source, plain_text,
};
use rezzer_read_mail::{MailRead, MessageContext, SourceFormat, read_message};
use rezzer_render::{RenderOptions, render};

fn source(bytes: &[u8]) -> Source {
    Source {
        path: None,
        name: "a.eml".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Eml,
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

/// Lines joined with CRLF, as a mail is sent. Trailing spaces stay (flowed text needs them).
fn crlf(text: &str) -> Vec<u8> {
    text.split('\n')
        .collect::<Vec<_>>()
        .join("\r\n")
        .into_bytes()
}

fn read_under(bytes: &[u8], ctx: &MessageContext<'_>, limits: Limits) -> MailRead {
    read_message(
        &source(bytes),
        ctx,
        &ReadOptions::default(),
        &Budget::new(limits),
    )
}

fn read_with(bytes: &[u8], ctx: &MessageContext<'_>) -> MailRead {
    read_under(bytes, ctx, Limits::default())
}

fn read(bytes: &[u8]) -> MailRead {
    read_with(bytes, &MessageContext::alone(SourceFormat::Eml))
}

fn body(read: &MailRead) -> &[Block] {
    &read.outcome.document.body
}

/// The rows of the table with role `role` as text, the header row first.
fn table(read: &MailRead, role: &str) -> Vec<Vec<String>> {
    body(read)
        .iter()
        .find_map(|b| match b {
            Block::Table {
                role: Some(r),
                rows,
                ..
            } if r == role => Some(
                rows.iter()
                    .map(|row| row.iter().map(|c| plain_text(&c.inlines)).collect())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

/// The paragraphs of the body, each as its lines (hard line breaks split them).
fn paragraphs(read: &MailRead) -> Vec<Vec<String>> {
    body(read)
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => {
                let mut lines = vec![String::new()];
                for inline in inlines {
                    match inline {
                        Inline::LineBreak => lines.push(String::new()),
                        other => lines
                            .last_mut()
                            .expect("a line")
                            .push_str(&plain_text(std::slice::from_ref(other))),
                    }
                }
                Some(lines)
            }
            _ => None,
        })
        .collect()
}

/// The body text: paragraphs joined by a blank line, lines by a line break.
fn text(read: &MailRead) -> String {
    paragraphs(read)
        .iter()
        .map(|p| p.join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn losses_at<'a>(read: &'a MailRead, location: &str) -> Vec<&'a Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.location == location)
        .collect()
}

/// The ids and roles of the parts table, without the header row.
fn listed(read: &MailRead) -> Vec<(String, String)> {
    table(read, "parts")
        .into_iter()
        .skip(1)
        .map(|row| (row[0].clone(), row[4].clone()))
        .collect()
}

const HTML_VERSION: &str = "HTML version not read: the HTML reader is not in this build";
const HTML_BODY: &str = "HTML body not read: the HTML reader is not in this build";

/// The shape of CPython's `msg_15.txt`: a `multipart/alternative` whose text part is
/// Latin-1 in quoted-printable, with an HTML version.
fn msg_15() -> Vec<u8> {
    crlf(
        "MIME-Version: 1.0
From: Ann Example <ann@example.com>
To: Bo Example <bo@example.net>
Subject: Gruss aus Koeln
Date: Mon, 2 Jul 2001 10:00:00 +0200
Message-ID: <msg15@example.com>
Content-Type: multipart/alternative; boundary=\"ALT\"

--ALT
Content-Type: text/plain; charset=\"iso-8859-1\"
Content-Transfer-Encoding: quoted-printable

Gr=FC=DFe aus K=F6ln,
die Stra=DFe ist sch=F6n.

Bis bald
--ALT
Content-Type: text/html; charset=\"iso-8859-1\"
Content-Transfer-Encoding: quoted-printable

<p>Gr=FC=DFe aus K=F6ln</p>
--ALT--
",
    )
}

#[test]
fn latin1_quoted_printable_text_decodes() {
    let r = read(&msg_15());
    assert_eq!(
        paragraphs(&r),
        vec![
            vec![
                "Grüße aus Köln,".to_string(),
                "die Straße ist schön.".to_string()
            ],
            vec!["Bis bald".to_string()],
        ]
    );
    let html = losses_at(&r, "body/html");
    assert_eq!(html.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(html[0].what, HTML_VERSION);
    assert_eq!(
        (html[0].why, html[0].severity),
        (LossReason::NotImplemented, Severity::Info)
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    // The HTML version is not shown, so it is listed; never read as an attachment.
    assert_eq!(listed(&r), vec![("2".to_string(), "html body".to_string())]);
    assert!(r.derived.is_empty());
}

#[test]
fn html_only_mail_is_a_named_loss() {
    let mail = crlf(
        "From: a@example.com
Subject: Only HTML
Content-Type: text/html; charset=utf-8

<p>Hello</p>
",
    );
    let r = read(&mail);
    assert!(paragraphs(&r).is_empty(), "{:?}", body(&r));
    let html = losses_at(&r, "body/html");
    assert_eq!(html.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(html[0].what, HTML_BODY);
    assert_eq!(
        (html[0].why, html[0].severity),
        (LossReason::NotImplemented, Severity::Warning)
    );
    assert_eq!(r.outcome.completeness, Completeness::Partial);
    assert_eq!(listed(&r), vec![("1".to_string(), "html body".to_string())]);
    // Even with a reader for every part, the HTML body is not derived.
    let ctx = MessageContext {
        reads: &|_: &[u8], _: &str| true,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    assert!(read_with(&mail, &ctx).derived.is_empty());
}

#[test]
fn html_beside_text_outside_an_alternative_is_a_warning() {
    // A mixed with a text part and an HTML part: the HTML is content of its own, not a
    // version of the text.
    let mail = crlf(
        "From: a@example.com
Subject: Two parts
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/plain

See the table below.
--M
Content-Type: text/html

<table><tr><td>1</td></tr></table>
--M--
",
    );
    let r = read(&mail);
    assert_eq!(text(&r), "See the table below.");
    let html = losses_at(&r, "body/html");
    assert_eq!(html.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(html[0].severity, Severity::Warning);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
}

#[test]
fn alternative_with_related_html_is_a_version() {
    // alternative(text, related(html, picture)): the HTML is still a version of the text.
    let mail = crlf(
        "From: a@example.com
Subject: Related
Content-Type: multipart/alternative; boundary=\"A\"

--A
Content-Type: text/plain

Plain words.
--A
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html

<p>Plain words.</p><img src=\"cid:pic@example.com\">
--R
Content-Type: image/png
Content-ID: <pic@example.com>

PNG
--R--
--A--
",
    );
    let r = read(&mail);
    assert_eq!(text(&r), "Plain words.");
    let html = losses_at(&r, "body/html");
    assert_eq!(html.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(html[0].what, HTML_VERSION);
    assert_eq!(html[0].severity, Severity::Info);
}

#[test]
fn text_parts_are_read_in_order() {
    let mail = crlf(
        "From: a@example.com
Subject: Two texts
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/plain

First.
--M
Content-Type: application/octet-stream
Content-Disposition: attachment; filename=\"a.bin\"

xyz
--M
Content-Type: text/plain
Content-Disposition: inline

Second.
--M--
",
    );
    let r = read(&mail);
    assert_eq!(text(&r), "First.\n\nSecond.");
    assert_eq!(
        listed(&r),
        vec![("2".to_string(), "attachment".to_string())]
    );
}

#[test]
fn unknown_charset_reads_with_replacement_and_a_loss() {
    let mut mail = crlf(
        "From: a@example.com
Subject: Odd charset
Content-Type: text/plain; charset=x-unknown-9

caf",
    );
    mail.extend_from_slice(b"\xe9 ok\r\n");
    let r = read(&mail);
    assert_eq!(text(&r), "caf\u{FFFD} ok");
    let charset: Vec<&Loss> = r
        .outcome
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("x-unknown-9"))
        .collect();
    assert_eq!(charset.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(charset[0].location, "part/1");
    assert!(charset[0].what.contains("part 1"), "{}", charset[0].what);
    assert_eq!(
        (charset[0].why, charset[0].severity),
        (LossReason::Damaged, Severity::Info)
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn bytes_not_valid_in_the_named_charset_are_a_loss() {
    let mut mail = crlf(
        "From: a@example.com
Subject: Broken UTF-8
Content-Type: text/plain; charset=utf-8

ab",
    );
    mail.extend_from_slice(b"\xff cd\r\n");
    let r = read(&mail);
    assert_eq!(text(&r), "ab\u{FFFD} cd");
    let damaged = losses_at(&r, "part/1");
    assert_eq!(damaged.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(damaged[0].why, LossReason::Damaged);
    assert!(damaged[0].what.contains("utf-8"), "{}", damaged[0].what);
}

#[test]
fn no_charset_reads_utf8_or_windows_1252() {
    let utf8 = crlf(
        "From: a@example.com
Subject: No charset

Grüße
",
    );
    let r = read(&utf8);
    assert_eq!(text(&r), "Grüße");
    assert!(losses_at(&r, "part/1").is_empty());

    for header in ["", "Content-Type: text/plain; charset=us-ascii\n"] {
        let mut mail = crlf(&format!(
            "From: a@example.com
Subject: Eight bit
{header}
Gr"
        ));
        mail.extend_from_slice(b"\xfc\xdfe \x93q\x94\r\n");
        let r = read(&mail);
        assert_eq!(text(&r), "Grüße \u{201C}q\u{201D}", "{header}");
        let guessed = losses_at(&r, "part/1");
        assert_eq!(guessed.len(), 1, "{:?}", r.outcome.document.losses);
        assert!(
            guessed[0].what.contains("Windows-1252"),
            "{}",
            guessed[0].what
        );
        assert_eq!(
            (guessed[0].why, guessed[0].severity),
            (LossReason::Uncertain, Severity::Info)
        );
    }
}

#[test]
fn flowed_text_joins_lines() {
    let mail = crlf(
        "From: a@example.com
Subject: Flowed
Content-Type: text/plain; charset=utf-8; format=flowed

This is one long line that the sender wrapped\x20
at a soft break,\x20
and ends here.
 From a stuffed line.

>> quoted text that is\x20
>> flowed too.
> one level\x20
>> two levels.
Fixed line.
--\x20
Ann
",
    );
    let r = read(&mail);
    // The quoted lines keep their depth through the unflow and become quote blocks; a line
    // whose depth changes is not joined (RFC 3676 section 4.5).
    assert_eq!(
        outline(&r),
        vec![
            "T headers",
            "P This is one long line that the sender wrapped at a soft break, and ends here. \
             / From a stuffed line.",
            "Q",
            "  Q",
            "    P quoted text that is flowed too.",
            "  P one level\x20",
            "  Q",
            "    P two levels.",
            "P Fixed line. / --\x20 / Ann",
        ]
    );
}

#[test]
fn flowed_delsp_drops_the_soft_space() {
    let mail = crlf(
        "From: a@example.com
Subject: Delsp
Content-Type: text/plain; charset=utf-8; format=flowed; delsp=yes

Zusammen\x20
geschrieben.
",
    );
    assert_eq!(text(&read(&mail)), "Zusammengeschrieben.");
}

#[test]
fn text_that_is_not_flowed_keeps_its_lines() {
    let mail = crlf(
        "From: a@example.com
Subject: Fixed

line one\x20
line two
",
    );
    assert_eq!(
        paragraphs(&read(&mail)),
        vec![vec!["line one ".to_string(), "line two".to_string()]]
    );
}

/// A mail with every field of the header table, a pipe in the subject and an item of To
/// that is not an address.
fn headed() -> Vec<u8> {
    crlf(
        "From: Ann Example <ann@example.com>
To: bo@example.net, \"Doe, Cy\" <cy@example.org>, just words
Cc: Team: dee@example.com;
Date: Mon, 2 Jul 2001 10:00:00 +0200
Subject: Plan A | Plan B
Message-ID: <headed@example.com>

Hello.
",
    )
}

#[test]
fn header_table_has_a_role() {
    let r = read(&headed());
    match body(&r).first() {
        Some(Block::Table {
            role: Some(role), ..
        }) => assert_eq!(role, "headers"),
        other => panic!("the first block is the header table: {other:?}"),
    }
    assert_eq!(
        table(&r, "headers"),
        vec![
            vec!["Field".to_string(), "Value".to_string()],
            vec![
                "From".to_string(),
                "Ann Example <ann@example.com>".to_string()
            ],
            vec![
                "To".to_string(),
                "bo@example.net, \"Doe, Cy\" <cy@example.org>, just words".to_string()
            ],
            vec!["Cc".to_string(), "Team: dee@example.com;".to_string()],
            vec!["Date".to_string(), "2001-07-02T10:00:00+02:00".to_string()],
            vec!["Subject".to_string(), "Plan A | Plan B".to_string()],
        ]
    );
    // The renderer escapes the cell: the row stays one table row.
    let markdown = render(
        &r.outcome.document,
        r.outcome.completeness,
        &RenderOptions::default(),
    );
    assert!(
        markdown.contains("| Subject | Plan A \\| Plan B |"),
        "{markdown}"
    );
}

#[test]
fn header_table_leaves_out_missing_fields() {
    let mail = crlf(
        "From: a@example.com
Subject: Short

Hi.
",
    );
    assert_eq!(
        table(&read(&mail), "headers"),
        vec![
            vec!["Field".to_string(), "Value".to_string()],
            vec!["From".to_string(), "a@example.com".to_string()],
            vec!["Subject".to_string(), "Short".to_string()],
        ]
    );
}

#[test]
fn header_with_undecodable_bytes_is_a_named_loss() {
    let mut mail = b"From: a@example.com\r\nSubject: Caf".to_vec();
    mail.extend_from_slice(b"\xe9 au lait\r\n\r\nHi.\r\n");
    let r = read(&mail);
    let subject = losses_at(&r, "header/Subject");
    assert_eq!(subject.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(
        (subject[0].why, subject[0].severity),
        (LossReason::Damaged, Severity::Info)
    );
    assert!(subject[0].what.contains("Subject"), "{}", subject[0].what);
    // A field in a charset that is named and cannot be decoded keeps its one loss.
    let named = crlf(
        "From: a@example.com
Subject: =?x-unknown-9?Q?caf=E9?=

Hi.
",
    );
    let r = read(&named);
    assert_eq!(
        losses_at(&r, "header/Subject").len(),
        1,
        "{:?}",
        r.outcome.document.losses
    );
    // Clean fields give no loss.
    assert!(losses_at(&read(&headed()), "header/Subject").is_empty());
}

#[test]
fn copies_note_after_the_header_table() {
    let ctx = |count: u32, differ: bool| MessageContext {
        copies: Some(MailCopies { count, differ }),
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let note = |r: &MailRead| match body(r).get(1) {
        Some(Block::Paragraph { inlines, .. }) => Some(plain_text(inlines)),
        _ => None,
    };
    let r = read_with(&headed(), &ctx(3, true));
    assert!(matches!(body(&r).first(), Some(Block::Table { .. })));
    assert_eq!(
        note(&r).as_deref(),
        Some("This mail was met 3 times in this run; the copies differ.")
    );
    let r = read_with(&headed(), &ctx(2, false));
    assert_eq!(
        note(&r).as_deref(),
        Some("This mail was met 2 times in this run; the copies are the same.")
    );
    // One copy, or no copies known: no note; the body follows the header table.
    for r in [read_with(&headed(), &ctx(1, false)), read(&headed())] {
        assert_eq!(note(&r).as_deref(), Some("Hello."));
    }
}

#[test]
fn body_parts_without_bytes_leave_no_readable_body() {
    let mail = crlf(
        "From: a@example.com
Subject: Unknown encoding
Content-Type: text/plain
Content-Transfer-Encoding: x-unknown

Text in a transfer encoding nobody knows.
",
    );
    let r = read(&mail);
    assert!(paragraphs(&r).is_empty(), "{:?}", body(&r));
    let none = losses_at(&r, "body");
    assert_eq!(none.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(none[0].severity, Severity::Warning);
    assert!(none[0].what.contains("part 1"), "{}", none[0].what);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
    // The part is listed with its loss.
    assert_eq!(listed(&r).len(), 1);
}

#[test]
fn encrypted_body_has_its_one_loss() {
    let mail = crlf(
        "From: a@example.com
Subject: Secret
Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"E\"

--E
Content-Type: application/pgp-encrypted

Version: 1
--E
Content-Type: application/octet-stream

-----BEGIN PGP MESSAGE-----
abc
-----END PGP MESSAGE-----
--E--
",
    );
    let r = read(&mail);
    assert!(paragraphs(&r).is_empty());
    let at_body = losses_at(&r, "body");
    assert_eq!(at_body.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(at_body[0].why, LossReason::Encrypted);
}

#[test]
fn body_text_is_cut_by_the_element_limit_with_a_loss() {
    let lines: String = (0..50).map(|i| format!("Line {i}.\n\n")).collect();
    let mail = crlf(&format!("From: a@example.com\nSubject: Long\n\n{lines}"));
    let limits = Limits {
        max_elements: 40,
        ..Limits::default()
    };
    let r = read_under(&mail, &MessageContext::alone(SourceFormat::Eml), limits);
    let kept = paragraphs(&r).len();
    assert!(kept > 0 && kept < 50, "{kept}");
    let cut = losses_at(&r, "body/1");
    assert_eq!(cut.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(
        (cut[0].why, cut[0].severity),
        (LossReason::Limit, Severity::Warning)
    );
    assert_eq!(r.outcome.completeness, Completeness::Partial);
}

// Fix round 1.

#[test]
fn flowed_line_before_the_signature_keeps_the_separator() {
    let mail = crlf(
        "From: a@example.com
Subject: Signature
Content-Type: text/plain; charset=utf-8; format=flowed

Best regards\x20
--\x20
Ann
",
    );
    assert_eq!(
        paragraphs(&read(&mail)),
        vec![vec![
            "Best regards ".to_string(),
            "-- ".to_string(),
            "Ann".to_string()
        ]]
    );
    let quoted = crlf(
        "From: a@example.com
Subject: Quoted signature
Content-Type: text/plain; charset=utf-8; format=flowed; delsp=yes

> soft\x20
> --\x20
> Bo
",
    );
    assert_eq!(
        outline(&read(&quoted)),
        vec!["T headers", "Q", "  P soft / --\x20 / Bo"]
    );
}

/// The text of the loss of a header field with bytes that are not text.
fn not_text(field: &str) -> String {
    format!(
        "{field} holds bytes that are not text in its charset (or UTF-8 when none is named): \
         they are read as replacement characters"
    )
}

#[test]
fn bad_bytes_in_an_encoded_display_name_are_a_loss() {
    for (field, other) in [("From", "To"), ("To", "From")] {
        let mail = crlf(&format!(
            "{other}: b@example.com
{field}: =?utf-8?Q?Ann_=FF?= <a@example.com>
Subject: Name

Hi.
"
        ));
        let r = read(&mail);
        let at = losses_at(&r, &format!("header/{field}"));
        assert_eq!(at.len(), 1, "{field}: {:?}", r.outcome.document.losses);
        assert_eq!(at[0].what, not_text(field));
        assert_eq!(
            (at[0].why, at[0].severity),
            (LossReason::Damaged, Severity::Info)
        );
    }
}

#[test]
fn header_loss_text_fits_raw_bytes_and_encoded_words() {
    let encoded = crlf(
        "From: a@example.com
Subject: =?utf-8?Q?caf=FF?=

Hi.
",
    );
    let mut raw = b"From: a@example.com\r\nSubject: Caf".to_vec();
    raw.extend_from_slice(b"\xe9\r\n\r\nHi.\r\n");
    for mail in [encoded, raw] {
        let r = read(&mail);
        let at = losses_at(&r, "header/Subject");
        assert_eq!(at.len(), 1, "{:?}", r.outcome.document.losses);
        assert_eq!(at[0].what, not_text("Subject"));
    }
}

fn three_fields() -> Vec<u8> {
    crlf(
        "From: a@example.com
To: b@example.net
Subject: Rows

Hi.
",
    )
}

#[test]
fn header_rows_refused_by_the_element_limit_are_a_loss() {
    // Each row costs 3 elements: 8 hold From and To, not Subject.
    let limits = |max_elements| Limits {
        max_elements,
        ..Limits::default()
    };
    let r = read_under(
        &three_fields(),
        &MessageContext::alone(SourceFormat::Eml),
        limits(8),
    );
    assert_eq!(table(&r, "headers").len(), 3, "{:?}", body(&r));
    let lost = losses_at(&r, "headers");
    assert_eq!(lost.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(lost[0].what.contains("Subject"), "{}", lost[0].what);
    assert!(!lost[0].what.contains("To"), "{}", lost[0].what);
    assert_eq!(
        (lost[0].why, lost[0].severity),
        (LossReason::Limit, Severity::Warning)
    );
    assert_eq!(r.outcome.completeness, Completeness::Partial);
    // At the table cost every row is written.
    let r = read_under(
        &three_fields(),
        &MessageContext::alone(SourceFormat::Eml),
        limits(9),
    );
    assert_eq!(table(&r, "headers").len(), 4);
    assert!(losses_at(&r, "headers").is_empty());
}

#[test]
fn one_long_paragraph_is_cut_line_by_line() {
    let lines: String = (0..50).map(|i| format!("Line {i}.\n")).collect();
    let mail = crlf(&format!("From: a@example.com\nSubject: Long\n\n{lines}"));
    let limits = Limits {
        max_elements: 40,
        ..Limits::default()
    };
    let r = read_under(&mail, &MessageContext::alone(SourceFormat::Eml), limits);
    let kept = paragraphs(&r);
    assert_eq!(kept.len(), 1, "{:?}", body(&r));
    assert!(kept[0].len() > 1 && kept[0].len() < 50, "{}", kept[0].len());
    assert_eq!(kept[0][0], "Line 0.");
    assert_eq!(losses_at(&r, "body/1").len(), 1);
}

#[test]
fn utf7_text_is_decoded() {
    let mail = crlf(
        "From: a@example.com
Subject: Seven
Content-Type: text/plain; charset=utf-7

Hi +AOk-
",
    );
    let r = read(&mail);
    assert_eq!(text(&r), "Hi \u{e9}");
    assert!(
        losses_at(&r, "part/1").is_empty(),
        "{:?}",
        r.outcome.document.losses
    );
}

// Fix round 2.

#[test]
fn labelled_charset_wins_over_a_byte_order_mark() {
    for (label, latin) in [("iso-8859-1", true), ("shift_jis", false)] {
        let mut mail = crlf(&format!(
            "From: a@example.com
Subject: Mark
Content-Type: text/plain; charset={label}

"
        ));
        mail.extend_from_slice(b"\xff\xfeA\x00B\x00\r\n");
        let r = read(&mail);
        let body = text(&r);
        assert_ne!(body, "AB", "{label}: never read as UTF-16");
        if latin {
            assert_eq!(body, "\u{ff}\u{fe}A\u{0}B\u{0}");
        } else {
            assert_eq!(losses_at(&r, "part/1").len(), 1, "{label}");
        }
    }
}

#[test]
fn blank_lines_reach_the_time_check() {
    let mut mail = b"From: a@example.com\r\nSubject: Blank\r\n\r\n".to_vec();
    mail.extend(std::iter::repeat_n(b"\r\n".as_slice(), 5000).flatten());
    let cancel = rezzer_limits::CancelToken::default();
    cancel.cancel();
    let budget = Budget::with_cancel(Limits::default(), cancel);
    let r = read_message(
        &source(&mail),
        &MessageContext::alone(SourceFormat::Eml),
        &ReadOptions::default(),
        &budget,
    );
    let cut = losses_at(&r, "body/1");
    assert_eq!(cut.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(cut[0].what.contains("time"), "{}", cut[0].what);
}

// Task 10b-2: quoted history, inline pictures, title.

/// The lines of a paragraph's inlines (hard line breaks split them).
fn lines_of(inlines: &[Inline]) -> Vec<String> {
    let mut lines = vec![String::new()];
    for inline in inlines {
        match inline {
            Inline::LineBreak => lines.push(String::new()),
            other => lines
                .last_mut()
                .expect("a line")
                .push_str(&plain_text(std::slice::from_ref(other))),
        }
    }
    lines
}

fn walk(blocks: &[Block], level: usize, out: &mut Vec<String>) {
    for b in blocks {
        let pad = "  ".repeat(level);
        match b {
            Block::Paragraph { inlines, .. } => {
                out.push(format!("{pad}P {}", lines_of(inlines).join(" / ")));
            }
            Block::Quote { blocks, cite, .. } => {
                out.push(match cite {
                    Some(c) => format!("{pad}Q {c}"),
                    None => format!("{pad}Q"),
                });
                walk(blocks, level + 1, out);
            }
            Block::Media { asset, .. } => out.push(format!("{pad}M {asset}")),
            Block::Table { role, .. } => {
                out.push(format!("{pad}T {}", role.as_deref().unwrap_or_default()));
            }
            _ => out.push(format!("{pad}?")),
        }
    }
}

/// The body as an outline: `P a / b` for a paragraph (its lines joined by ` / `), `Q` or
/// `Q <cite>` for a quote, `M <asset>` for a picture, `T <role>` for a table; two spaces of
/// indent per quote level.
fn outline(read: &MailRead) -> Vec<String> {
    let mut out = Vec::new();
    walk(body(read), 0, &mut out);
    out
}

/// The cite the mail with Message-ID `id` gets: `mail/<key>`.
fn cite_of(id: &str) -> String {
    let normalized = mailstore::normalize_id(id).expect("a usable id");
    format!("mail/{}", mailstore::id_key(&normalized).as_str())
}

/// A reply with In-Reply-To `<p1@example.com>` (when `in_reply_to`) and the body `body`.
fn reply(in_reply_to: bool, body: &str) -> Vec<u8> {
    let parent = if in_reply_to {
        "In-Reply-To: <p1@example.com>\n"
    } else {
        ""
    };
    crlf(&format!(
        "From: Bo Example <bo@example.net>
To: ann@example.com
Subject: Re: Plan
Message-ID: <r1@example.net>
{parent}Content-Type: text/plain; charset=utf-8

{body}"
    ))
}

#[test]
fn inline_answers_keep_their_order() {
    let r = read(&reply(
        true,
        "On Mon, 7 Dec 2026, Ann Example wrote:
> Can you come on Monday?

Yes, Monday works.

> And bring the slides?

I will.
",
    ));
    let cite = cite_of("<p1@example.com>");
    assert_eq!(
        outline(&r),
        vec![
            "T headers".to_string(),
            "P On Mon, 7 Dec 2026, Ann Example wrote:".to_string(),
            format!("Q {cite}"),
            "  P Can you come on Monday?".to_string(),
            "P Yes, Monday works.".to_string(),
            format!("Q {cite}"),
            "  P And bring the slides?".to_string(),
            "P I will.".to_string(),
        ]
    );
}

/// Two depth-1 quotes with an answer between, the first holding a depth-2 quote.
const TWO_QUOTES: &str = "> First point.
>> Older point.
> Still first.

My answer.

> Second point.
";

#[test]
fn every_top_level_quote_names_the_parent() {
    let r = read(&reply(true, TWO_QUOTES));
    let cite = cite_of("<p1@example.com>");
    assert_eq!(
        outline(&r),
        vec![
            "T headers".to_string(),
            format!("Q {cite}"),
            "  P First point.".to_string(),
            "  Q".to_string(),
            "    P Older point.".to_string(),
            "  P Still first.".to_string(),
            "P My answer.".to_string(),
            format!("Q {cite}"),
            "  P Second point.".to_string(),
        ]
    );
}

#[test]
fn no_in_reply_to_gives_no_cite() {
    let r = read(&reply(false, TWO_QUOTES));
    assert_eq!(
        outline(&r),
        vec![
            "T headers",
            "Q",
            "  P First point.",
            "  Q",
            "    P Older point.",
            "  P Still first.",
            "P My answer.",
            "Q",
            "  P Second point.",
        ]
    );
}

/// Text, an inline PNG and text in a `multipart/mixed`.
fn pictured() -> Vec<u8> {
    crlf(
        "From: a@example.com
Subject: Picture
Content-Type: multipart/mixed; boundary=\"MIX\"

--MIX
Content-Type: text/plain; charset=utf-8

Before the picture.
--MIX
Content-Type: image/png; name=\"chart.png\"
Content-Disposition: inline; filename=\"chart.png\"
Content-Transfer-Encoding: base64

iVBORw0KGgo=
--MIX
Content-Type: text/plain; charset=utf-8

After the picture.
--MIX--
",
    )
}

#[test]
fn inline_picture_is_a_vision_asset_in_place() {
    let png = b"\x89PNG\r\n\x1a\n".to_vec();
    let r = read(&pictured());
    let shape = outline(&r);
    assert_eq!(
        shape[..4],
        [
            "T headers",
            "P Before the picture.",
            "M mail-2",
            "P After the picture."
        ],
        "{shape:?}"
    );
    let assets = &r.outcome.document.assets;
    assert_eq!(assets.len(), 1, "{assets:?}");
    let a = &assets[0];
    assert_eq!(a.id, "mail-2");
    assert!(a.needs_vision);
    assert_eq!(a.caption.as_deref(), Some("chart.png"));
    assert_eq!(a.mime, "image/png");
    assert_eq!(
        a.sha256,
        rezzer_model::text::hex(&{
            use sha2::Digest;
            sha2::Sha256::digest(&png)
        })
    );
    // Without `extract_assets` the bytes stay out of the read.
    assert!(r.outcome.blobs.is_empty());
    let extracted = read_message(
        &source(&pictured()),
        &MessageContext::alone(SourceFormat::Eml),
        &ReadOptions {
            extract_assets: true,
            ..ReadOptions::default()
        },
        &Budget::new(Limits::default()),
    );
    let blobs = &extracted.outcome.blobs;
    assert_eq!(blobs.len(), 1);
    assert_eq!((blobs[0].asset.as_str(), &blobs[0].bytes), ("mail-2", &png));
}

/// A mail without a Subject whose body is `body`.
fn subjectless(body: &str) -> Vec<u8> {
    crlf(&format!(
        "From: a@example.com
To: b@example.net

{body}
"
    ))
}

fn title(read: &MailRead) -> Option<&str> {
    read.outcome.document.properties.title.as_deref()
}

#[test]
fn subjectless_mail_titles_from_the_body() {
    let r = read(&subjectless(
        "Hello Bo, the meeting moved
to Tuesday.

See you there.",
    ));
    assert_eq!(title(&r), Some("Hello Bo, the meeting moved to Tuesday."));
    // A subject wins.
    assert_eq!(title(&read(&headed())), Some("Plan A | Plan B"));
}

#[test]
fn title_cut_moves_both_ways() {
    let base = "word ".repeat(15);
    let eighty = format!("{base}words");
    assert_eq!(eighty.chars().count(), 80);
    assert_eq!(title(&read(&subjectless(&eighty))), Some(eighty.as_str()));
    // One character more: the last word no longer fits and is left out.
    let eighty_one = format!("{base}worded");
    assert_eq!(eighty_one.chars().count(), 81);
    assert_eq!(
        title(&read(&subjectless(&eighty_one))),
        Some(base.trim_end())
    );
    // A first block with no word boundary in its first 80 characters is cut at 80.
    let one_word = "x".repeat(100);
    assert_eq!(
        title(&read(&subjectless(&one_word))),
        Some("x".repeat(80).as_str())
    );
}

/// Carry from Task 7: the text under a forward marker is the forwarded mail, not the parent
/// In-Reply-To names, so its quote gets no cite (Gmail's shape, then Apple Mail's).
#[test]
fn quote_after_a_forward_marker_names_no_parent() {
    let gmail = read(&reply(
        true,
        "> Can you send me the offer?

Here it is.

---------- Forwarded message ---------
From: Cy Example <cy@example.org>
Date: Mon, 7 Dec 2026 at 10:00
Subject: Offer
To: Bo Example <bo@example.net>

The offer is attached.
",
    ));
    let cite = cite_of("<p1@example.com>");
    assert_eq!(
        outline(&gmail),
        vec![
            "T headers".to_string(),
            format!("Q {cite}"),
            "  P Can you send me the offer?".to_string(),
            "P Here it is.".to_string(),
            "P ---------- Forwarded message ---------".to_string(),
            "P From: Cy Example <cy@example.org> / Date: Mon, 7 Dec 2026 at 10:00 / \
             Subject: Offer / To: Bo Example <bo@example.net>"
                .to_string(),
            "Q".to_string(),
            "  P The offer is attached.".to_string(),
        ]
    );
    let apple = read(&reply(
        true,
        "See below.

Begin forwarded message:

> From: Cy Example <cy@example.org>
> Subject: Offer
>
> The offer is attached.
",
    ));
    assert_eq!(
        outline(&apple),
        vec![
            "T headers",
            "P See below.",
            "P Begin forwarded message:",
            "Q",
            "  P From: Cy Example <cy@example.org> / Subject: Offer",
            "  P The offer is attached.",
        ]
    );
}

#[test]
fn quote_nesting_is_cut_at_the_depth_limit() {
    let mail = reply(false, ">>>> deep\n");
    let under = |max_depth| {
        read_under(
            &mail,
            &MessageContext::alone(SourceFormat::Eml),
            Limits {
                max_depth,
                ..Limits::default()
            },
        )
    };
    let whole = under(4);
    assert_eq!(
        outline(&whole),
        vec![
            "T headers",
            "Q",
            "  Q",
            "    Q",
            "      Q",
            "        P deep"
        ]
    );
    assert!(losses_at(&whole, "body/1").is_empty());
    // One level less: the text stays, at the deepest level allowed, with a named loss.
    let cut = under(3);
    assert_eq!(
        outline(&cut),
        vec!["T headers", "Q", "  Q", "    Q", "      P deep"]
    );
    let loss = losses_at(&cut, "body/1");
    assert_eq!(loss.len(), 1, "{:?}", cut.outcome.document.losses);
    assert_eq!(loss[0].why, LossReason::Limit);
    // Two quote runs past the limit in one part: still one loss for the part.
    let twice = read_under(
        &reply(false, ">>>> a\n\nanswer\n\n>>>> b\n"),
        &MessageContext::alone(SourceFormat::Eml),
        Limits {
            max_depth: 3,
            ..Limits::default()
        },
    );
    let loss = losses_at(&twice, "body/1");
    assert_eq!(loss.len(), 1, "{:?}", twice.outcome.document.losses);
}

// Fix round 1.

/// Whether `id` is a safe asset file name stem for the pipeline: `^[a-z0-9-]{1,64}$` (the rule
/// of `safe_asset_id` in rezzer-pipeline, which is private there).
fn safe_asset_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Apple Mail's rich text shape: an alternative of a text version and a mixed part that
/// holds HTML, an inline PNG and HTML. The picture is part 2.2.
fn nested_picture() -> Vec<u8> {
    crlf(
        "From: a@example.com
Subject: Nested picture
Content-Type: multipart/alternative; boundary=\"ALT\"

--ALT
Content-Type: text/plain; charset=utf-8

Text version.
--ALT
Content-Type: multipart/mixed; boundary=\"MIX\"

--MIX
Content-Type: text/html; charset=utf-8

<p>Before</p>
--MIX
Content-Type: image/png; name=\"a.png\"
Content-Disposition: inline; filename=\"a.png\"
Content-Transfer-Encoding: base64

iVBORw0KGgo=
--MIX
Content-Type: text/html; charset=utf-8

<p>After</p>
--MIX--
--ALT--
",
    )
}

#[test]
fn nested_picture_gets_a_safe_asset_id() {
    let r = read_message(
        &source(&nested_picture()),
        &MessageContext::alone(SourceFormat::Eml),
        &ReadOptions {
            extract_assets: true,
            ..ReadOptions::default()
        },
        &Budget::new(Limits::default()),
    );
    let assets = &r.outcome.document.assets;
    assert_eq!(assets.len(), 1, "{assets:?}");
    assert_eq!(assets[0].id, "mail-2-2");
    assert!(safe_asset_id(&assets[0].id));
    let blobs = &r.outcome.blobs;
    assert_eq!(blobs.len(), 1);
    assert_eq!(blobs[0].asset, "mail-2-2");
    assert_eq!(blobs[0].bytes, b"\x89PNG\r\n\x1a\n");
}

/// The review's prose probes: forward words inside a sentence are no marker line, so the
/// later quotes keep the cite.
#[test]
fn forward_words_in_prose_keep_the_cite() {
    let cite = cite_of("<p1@example.com>");
    for (prose, header) in [
        (
            "Thanks for the forwarded messages yesterday.",
            "On Mon, 7 Dec 2026, Ann wrote:",
        ),
        (
            "Danke für die weitergeleitete Nachricht.",
            "Am 7.12.2026 schrieb Ann:",
        ),
    ] {
        let r = read(&reply(
            true,
            &format!("{prose}\n\n{header}\n> Did you get them?\n"),
        ));
        assert_eq!(
            outline(&r),
            vec![
                "T headers".to_string(),
                format!("P {prose}"),
                format!("P {header}"),
                format!("Q {cite}"),
                "  P Did you get them?".to_string(),
            ]
        );
    }
}

#[test]
fn title_cut_keeps_grapheme_clusters() {
    let x79 = "x".repeat(79);
    // An e with a combining acute accent (NFD) at characters 80 and 81: the e goes too.
    let accent = format!("{x79}e\u{301}tc");
    assert_eq!(title(&read(&subjectless(&accent))), Some(x79.as_str()));
    // A flag (two regional indicators) at characters 80 and 81: never half a flag.
    let flag = format!("{x79}\u{1F1E9}\u{1F1EA}");
    assert_eq!(title(&read(&subjectless(&flag))), Some(x79.as_str()));
    // The whole flag fits when it ends at character 80.
    let x78 = "x".repeat(78);
    let fits = format!("{x78}\u{1F1E9}\u{1F1EA}y");
    assert_eq!(
        title(&read(&subjectless(&fits))),
        Some(format!("{x78}\u{1F1E9}\u{1F1EA}").as_str())
    );
}

#[test]
fn forward_marker_and_rule_lines_give_no_title() {
    let forward = read(&subjectless(
        "---------- Forwarded message ---------
From: Cy Example <cy@example.org>
Date: Mon, 7 Dec 2026 at 10:00
Subject: Offer
To: Bo Example <bo@example.net>

The offer is attached.",
    ));
    assert_eq!(title(&forward), None);
    let ruled = read(&subjectless("----------\n\nHello there."));
    assert_eq!(title(&ruled), Some("Hello there."));
}

/// The elements a read of `mail` takes under `max_elements`, and the read.
fn read_counted(mail: &[u8], max_elements: u64) -> (u64, MailRead) {
    let budget = Budget::new(Limits {
        max_elements,
        ..Limits::default()
    });
    let r = read_message(
        &source(mail),
        &MessageContext::alone(SourceFormat::Eml),
        &ReadOptions::default(),
        &budget,
    );
    (budget.elements(), r)
}

/// A picture costs two elements: the read fits in exactly its count, and one less cuts the
/// picture, which is the last thing the read charges, with a loss that names the picture.
#[test]
fn picture_costs_two_elements() {
    let (n, whole) = read_counted(&pictured_last(), u64::MAX);
    assert!(outline(&whole).contains(&"M mail-2".to_string()));
    let (_, exact) = read_counted(&pictured_last(), n);
    assert!(outline(&exact).contains(&"M mail-2".to_string()));
    assert!(losses_at(&exact, "body/2").is_empty());
    let (_, short) = read_counted(&pictured_last(), n - 1);
    assert!(!outline(&short).contains(&"M mail-2".to_string()));
    let cut = losses_at(&short, "body/2");
    assert_eq!(cut.len(), 1, "{:?}", short.outcome.document.losses);
    assert!(cut[0].what.contains("picture"), "{}", cut[0].what);
    assert!(!cut[0].what.contains("body text"), "{}", cut[0].what);
    // Two elements less than needed by the picture and its one-line text before.
    let (_, shorter) = read_counted(&pictured_last(), n - 2);
    assert!(!outline(&shorter).contains(&"M mail-2".to_string()));
}

/// Text and then an inline PNG, the picture last.
fn pictured_last() -> Vec<u8> {
    crlf(
        "From: a@example.com
Subject: Picture last
Content-Type: multipart/mixed; boundary=\"MIX\"

--MIX
Content-Type: text/plain; charset=utf-8

Before the picture.
--MIX
Content-Type: image/png; name=\"chart.png\"
Content-Disposition: inline; filename=\"chart.png\"
Content-Transfer-Encoding: base64

iVBORw0KGgo=
--MIX--
",
    )
}

/// A quote level costs one element: a quote and its one line (two elements) fit in three
/// elements past the text before it; in two the quote is not written.
#[test]
fn quote_level_costs_one_element() {
    let mail = reply(false, "Answer.\n\n> q\n\nAfter.\n");
    let (_, plain) = read_counted(&reply(false, "Answer.\n"), u64::MAX);
    let before = {
        let (n, _) = read_counted(&reply(false, "Answer.\n"), u64::MAX);
        n
    };
    assert_eq!(outline(&plain), vec!["T headers", "P Answer."]);
    let (_, fits) = read_counted(&mail, before + 3);
    assert_eq!(outline(&fits), vec!["T headers", "P Answer.", "Q", "  P q"]);
    let (_, short) = read_counted(&mail, before + 2);
    assert_eq!(outline(&short), vec!["T headers", "P Answer."]);
    assert_eq!(losses_at(&short, "body/1").len(), 1);
}

#[test]
fn quotes_past_a_used_depth_say_their_markers_are_gone() {
    let r = read_under(
        &reply(false, "> deep\n"),
        &MessageContext::alone(SourceFormat::Eml),
        Limits {
            max_depth: 0,
            ..Limits::default()
        },
    );
    assert_eq!(outline(&r), vec!["T headers", "P deep"]);
    let loss = losses_at(&r, "body/1");
    assert_eq!(loss.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(loss[0].what.contains("markers removed"), "{}", loss[0].what);
}

// Fix round 2.

/// A hard title cut never splits an extended grapheme cluster (UAX #29): for each cluster and
/// each place inside it the cut at character 80 could fall, the title is the `x` before it.
#[test]
fn title_cut_never_splits_a_grapheme_cluster() {
    let mut split = Vec::new();
    for (what, cluster) in [
        (
            "emoji ZWJ sequence",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        ),
        ("skin tone modifier", "\u{1F44D}\u{1F3FD}"),
        ("flag", "\u{1F1E9}\u{1F1EA}"),
        (
            "tag sequence",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
        ),
        ("decomposed Hangul jamo", "\u{1112}\u{1161}\u{11AB}"),
        ("Devanagari conjunct", "\u{0915}\u{094D}\u{0937}"),
    ] {
        let n = cluster.chars().count();
        for kept in 1..n {
            let x = "x".repeat(TITLE_CUT - kept);
            let body = format!("{x}{cluster}yz");
            if title(&read(&subjectless(&body))) != Some(x.as_str()) {
                split.push(format!("{what}, {kept} of {n} characters before the cut"));
            }
        }
        // The whole cluster fits when it ends at character 80.
        let x = "x".repeat(TITLE_CUT - n);
        let body = format!("{x}{cluster}yz");
        let whole = format!("{x}{cluster}");
        if title(&read(&subjectless(&body))) != Some(whole.as_str()) {
            split.push(format!("{what} whole"));
        }
    }
    assert!(split.is_empty(), "{split:#?}");
}

/// The title length the reader cuts at, in characters.
const TITLE_CUT: usize = 80;

#[test]
fn sender_has_a_row_when_it_is_not_the_author() {
    // A secretary sends for the author (RFC 5322 section 3.6.2): a Sender row after From.
    let mail = crlf(
        "From: Ann Example <ann@example.com>
Sender: Office <office@example.com>
To: bo@example.net
Subject: For Ann

Hi.
",
    );
    assert_eq!(
        table(&read(&mail), "headers"),
        vec![
            vec!["Field".to_string(), "Value".to_string()],
            vec![
                "From".to_string(),
                "Ann Example <ann@example.com>".to_string()
            ],
            vec![
                "Sender".to_string(),
                "Office <office@example.com>".to_string()
            ],
            vec!["To".to_string(), "bo@example.net".to_string()],
            vec!["Subject".to_string(), "For Ann".to_string()],
        ]
    );
    // Sender with the author's own address (any case, any display name) says nothing more:
    // no row.
    let same = crlf(
        "From: Ann Example <ann@example.com>
Sender: Ann <ANN@example.com>
Subject: Self

Hi.
",
    );
    assert_eq!(
        table(&read(&same), "headers"),
        vec![
            vec!["Field".to_string(), "Value".to_string()],
            vec![
                "From".to_string(),
                "Ann Example <ann@example.com>".to_string()
            ],
            vec!["Subject".to_string(), "Self".to_string()],
        ]
    );
    // An item of Sender that is not an address: kept as written, with the loss From gets.
    let words = crlf(
        "From: ann@example.com
Sender: just words
Subject: Odd

Hi.
",
    );
    let r = read(&words);
    assert!(
        table(&r, "headers").contains(&vec!["Sender".to_string(), "just words".to_string()]),
        "{:?}",
        table(&r, "headers")
    );
    assert_eq!(losses_at(&r, "header/Sender").len(), 1);
}

/// An inline picture whose bytes Rezzer cannot confirm stays in place for vision with its
/// declared type, and a note says the type is not confirmed: never listed without one.
#[test]
fn an_inline_picture_rezzer_cannot_confirm_is_listed_with_a_note() {
    let mail = String::from_utf8(pictured())
        .unwrap()
        .replace("iVBORw0KGgo=", "AEJJTgECAwQFBgcICQ==");
    let r = read(mail.as_bytes());
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str, bool)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str(), a.needs_vision))
        .collect();
    assert_eq!(assets, vec![("mail-2", "image/png", true)]);
    let notes: Vec<(&str, LossReason, Severity)> = doc
        .losses
        .iter()
        .filter(|l| l.location.starts_with("part/"))
        .map(|l| (l.location.as_str(), l.why, l.severity))
        .collect();
    assert_eq!(
        notes,
        vec![("part/2", LossReason::Uncertain, Severity::Info)],
        "{:#?}",
        doc.losses
    );
    let note = doc.losses.iter().find(|l| l.location == "part/2").unwrap();
    assert!(note.what.contains("cannot confirm"), "{}", note.what);
}

/// An inline picture whose bytes are plain text is no picture: it is listed with the parts and
/// a note says the bytes are text. A picture type that is text by design (SVG) is not
/// contradicted by text: it stays in place for vision, with the note that the type is not
/// confirmed.
#[test]
fn an_inline_picture_of_text_is_none_unless_its_type_is_text() {
    let text = String::from_utf8(pictured()).unwrap().replace(
        "iVBORw0KGgo=",
        "VGhpcyBpcyBubyBwaWN0dXJlLCBvbmx5IHdvcmRzLgo=",
    );
    let r = read(text.as_bytes());
    let doc = &r.outcome.document;
    assert!(doc.assets.is_empty(), "{:?}", doc.assets);
    let note = doc
        .losses
        .iter()
        .find(|l| l.location == "part/2")
        .unwrap_or_else(|| panic!("{:#?}", doc.losses));
    assert_eq!(
        (note.why, note.severity),
        (LossReason::Damaged, Severity::Info)
    );
    assert!(note.what.contains("text/plain"), "{}", note.what);

    let svg = String::from_utf8(pictured())
        .unwrap()
        .replace(
            "image/png; name=\"chart.png\"",
            "image/svg+xml; name=\"chart.svg\"",
        )
        .replace(
            "iVBORw0KGgo=",
            "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxIiBoZWlnaHQ9IjEiLz4K",
        );
    let r = read(svg.as_bytes());
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str, bool)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str(), a.needs_vision))
        .collect();
    assert_eq!(assets, vec![("mail-2", "image/svg+xml", true)]);
    let note = doc.losses.iter().find(|l| l.location == "part/2").unwrap();
    assert_eq!(note.why, LossReason::Uncertain, "{}", note.what);
}
