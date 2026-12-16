// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parts of a mail: the parts table, the derived attachments and forwards, the MIME caps
//! and the losses of the parts. Every mail is built in code (CPython `msg_07` and RFC 2046
//! shapes, rewritten with example.com names).

use std::sync::Arc;

use mailstore::{attachment_key, is_key_safe};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, DocLink, FormatId, Loss, LossReason,
    MailAttachment, MailFacts, MailRef, ReadOptions, Reader, Severity, Source, plain_text,
};
use rezzer_read_mail::{
    DerivedKind, MAIL_MIME_DEPTH, MailRead, MailReader, MessageContext, SourceFormat, read_message,
};
use sha2::{Digest, Sha256};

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

/// Lines joined with CRLF, as a mail is sent.
fn crlf(text: &str) -> Vec<u8> {
    text.lines().collect::<Vec<_>>().join("\r\n").into_bytes()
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

fn facts(read: &MailRead) -> &MailFacts {
    read.outcome
        .document
        .facets
        .mail
        .as_ref()
        .expect("the read has mail facts")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The rows of the parts table (role `parts`) as text, the header row first; empty when
/// there is no such table.
fn parts_table(read: &MailRead) -> Vec<Vec<String>> {
    let tables: Vec<&Vec<Vec<rezzer_model::Cell>>> = read
        .outcome
        .document
        .body
        .iter()
        .filter_map(|b| match b {
            Block::Table {
                role: Some(role),
                rows,
                ..
            } if role == "parts" => Some(rows),
            _ => None,
        })
        .collect();
    assert!(tables.len() <= 1, "one parts table at most");
    tables
        .first()
        .map(|rows| {
            rows.iter()
                .map(|row| row.iter().map(|c| plain_text(&c.inlines)).collect())
                .collect()
        })
        .unwrap_or_default()
}

/// The part ids of the parts table, without the header row.
fn listed(read: &MailRead) -> Vec<String> {
    parts_table(read)
        .into_iter()
        .skip(1)
        .map(|row| row[0].clone())
        .collect()
}

fn losses_with(read: &MailRead, why: LossReason) -> Vec<&Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.why == why)
        .collect()
}

fn losses_at<'a>(read: &'a MailRead, location: &str) -> Vec<&'a Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.location == location)
        .collect()
}

fn has_attachment_links(read: &MailRead) -> Vec<&DocLink> {
    read.outcome
        .document
        .facets
        .links
        .iter()
        .filter(|l| l.kind == "has_attachment")
        .collect()
}

/// `n` bytes that differ from each other, with no picture signature: they stand for any
/// attachment Rezzer derives as a document of its own.
fn attachment_bytes(n: usize) -> Vec<u8> {
    let mut bytes = b"\0BIN89".to_vec();
    let mut x: u32 = 7;
    while bytes.len() < n {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        bytes.push((x >> 16) as u8);
    }
    bytes
}

/// Standard base64 in lines of 76 characters.
fn base64_lines(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out.as_bytes()
        .chunks(76)
        .map(|line| std::str::from_utf8(line).expect("ascii"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The decoded size of `dingusfish.gif` in CPython's `msg_07`.
const DINGUS_BYTES: usize = 3512;

/// The shape of CPython's `msg_07.txt`: a text part and `dingusfish.gif`, here declared
/// `application/octet-stream` so it stays a plain attachment (a picture declared `image/*` is
/// shown in the body for vision, as `a_picture_sent_as_an_attachment_is_shown_for_vision_not_derived`
/// tests).
fn msg_07(gif: &[u8]) -> Vec<u8> {
    crlf(&format!(
        "MIME-Version: 1.0
From: Barry <barry@example.com>
To: Dingus Lovers <cravindogs@example.com>
Subject: Here is your dingus fish
Date: Fri, 20 Apr 2001 19:35:02 -0400
Message-ID: <msg07@example.com>
Content-Type: multipart/mixed; boundary=\"BOUNDARY\"

--BOUNDARY
Content-Type: text/plain; charset=\"us-ascii\"
Content-Transfer-Encoding: 7bit

Hi there,

This is the dingus fish.

--BOUNDARY
Content-Type: application/octet-stream; name=\"dingusfish.gif\"
Content-Transfer-Encoding: base64
content-disposition: attachment; filename=\"dingusfish.gif\"

{}
--BOUNDARY--
",
        base64_lines(gif)
    ))
}

/// The registry's reader reads a mail as any file: nothing writes its attachments and
/// forwards as documents of their own (only `rezzer_mail` does), so it links none of them and
/// a loss says why. The facts still list them.
#[test]
fn mail_read_as_a_plain_file_links_no_unwritten_part() {
    let gif = attachment_bytes(DINGUS_BYTES);
    let bytes = msg_07(&gif);
    let out = MailReader.read(
        &source(&bytes),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    let document = &out.document;
    assert!(
        !document
            .facets
            .links
            .iter()
            .any(|l| l.kind == "has_attachment"),
        "{:?}",
        document.facets.links
    );
    // The attachment stays listed with its hash, but names no document.
    let mail = document.facets.mail.as_ref().expect("mail facts");
    assert_eq!(mail.attachments.len(), 1);
    assert_eq!(mail.attachments[0].sha256, sha256_hex(&gif));
    assert_eq!(mail.attachments[0].key, "");
    let losses: Vec<&Loss> = document
        .losses
        .iter()
        .filter(|l| l.what.contains("not read as a document of its own"))
        .collect();
    assert_eq!(losses.len(), 1, "{:?}", document.losses);
    assert_eq!(losses[0].severity, Severity::Warning);
    assert_eq!(out.completeness, Completeness::Partial);
    // A mail without attachments or forwards has no such loss.
    let plain =
        crlf("From: a@example.com\nSubject: Hi\nDate: Fri, 20 Apr 2001 19:35:02 -0400\n\nHello\n");
    let out = MailReader.read(
        &source(&plain),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    assert!(
        !out.document
            .losses
            .iter()
            .any(|l| l.what.contains("not read as a document of its own")),
        "{:?}",
        out.document.losses
    );
}

#[test]
fn attachments_are_derived_with_keys() {
    let gif = attachment_bytes(DINGUS_BYTES);
    let sha = sha256_hex(&gif);
    let key = attachment_key(&sha);
    assert!(is_key_safe(&key), "a hash key is always safe: {key}");
    // A named attachment is derived even when the context knows no reader for it.
    let r = read(&msg_07(&gif));
    assert_eq!(r.derived.len(), 1, "{:?}", r.derived);
    let d = &r.derived[0];
    assert_eq!(d.kind, DerivedKind::Attachment);
    assert_eq!(d.part, "2");
    assert_eq!(d.name.as_deref(), Some("dingusfish.gif"));
    assert_eq!(d.mime, "application/octet-stream");
    assert_eq!(d.bytes.len(), DINGUS_BYTES);
    assert_eq!(d.bytes, gif);
    assert_eq!(d.sha256, sha);
    assert_eq!(d.key, key);
    assert!(is_key_safe(&d.key));
    assert_eq!(
        facts(&r).attachments,
        vec![MailAttachment {
            name: Some("dingusfish.gif".into()),
            mime: "application/octet-stream".into(),
            size: DINGUS_BYTES as u64,
            sha256: sha.clone(),
            key: key.clone(),
            part: "2".into(),
            inline: false,
        }]
    );
    assert_eq!(
        has_attachment_links(&r),
        vec![&DocLink {
            kind: "has_attachment".into(),
            target: format!("attachment/{key}"),
        }]
    );
    // The text part is body text: it is not listed.
    assert_eq!(
        parts_table(&r),
        vec![
            vec!["Part", "Type", "Name", "Size", "Role"],
            vec![
                "2",
                "application/octet-stream",
                "dingusfish.gif",
                "3512",
                "attachment"
            ],
        ]
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn the_part_size_cap_is_the_per_unit_limit_and_moves_both_ways() {
    let gif = attachment_bytes(DINGUS_BYTES);
    let ctx = MessageContext::alone(SourceFormat::Eml);
    let at = Limits {
        max_file_bytes: DINGUS_BYTES as u64,
        ..Limits::default()
    };
    let r = read_under(&msg_07(&gif), &ctx, at);
    assert_eq!(r.derived.len(), 1, "a part at the limit is read");
    assert!(losses_at(&r, "part/2").is_empty());

    let under = Limits {
        max_file_bytes: DINGUS_BYTES as u64 - 1,
        ..Limits::default()
    };
    let r = read_under(&msg_07(&gif), &ctx, under);
    assert!(r.derived.is_empty(), "a part over the limit has no bytes");
    assert!(facts(&r).attachments.is_empty());
    assert!(has_attachment_links(&r).is_empty());
    let losses = losses_at(&r, "part/2");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].why, LossReason::Limit);
    assert_eq!(losses[0].severity, Severity::Warning);
    assert!(
        losses[0].what.contains("3512") && losses[0].what.contains("3511"),
        "{}",
        losses[0].what
    );
    // Listed without bytes, with the size the part has.
    assert_eq!(
        parts_table(&r)[1],
        vec![
            "2",
            "application/octet-stream",
            "dingusfish.gif",
            "3512",
            "attachment"
        ]
    );
    assert_eq!(r.outcome.completeness, Completeness::Partial);
}

/// The shape of the example of RFC 2046 Appendix A, with example.com names and real
/// base64 in place of the placeholders. Its forward (part 5) has no Message-ID.
fn rfc2046() -> Vec<u8> {
    crlf(
        "MIME-Version: 1.0
From: Nathaniel Borenstein <nsb@example.com>
To: Ned Freed <ned@example.com>
Date: Fri, 07 Oct 1994 16:15:05 -0700
Subject: A multipart example
Message-ID: <rfc2046-a@example.com>
Content-Type: multipart/mixed; boundary=unique-boundary-1

This is the preamble area of a multipart message.

--unique-boundary-1

  ... Some text appears here ...

--unique-boundary-1
Content-type: text/plain; charset=US-ASCII

This could have been part of the previous part, but
illustrates explicit versus implicit typing of body
parts.

--unique-boundary-1
Content-Type: multipart/parallel; boundary=unique-boundary-2

--unique-boundary-2
Content-Type: audio/basic
Content-Transfer-Encoding: base64

AAECAwQFBgcICQ==

--unique-boundary-2
Content-Type: image/jpeg
Content-Transfer-Encoding: base64

/9j/4AAQSkZJRg==

--unique-boundary-2--

--unique-boundary-1
Content-type: text/enriched

This is <bold><italic>enriched.</italic></bold>
<smaller>as defined in RFC 1896</smaller>

--unique-boundary-1
Content-Type: message/rfc822

From: Keld <keld@example.com>
To: Nathaniel Borenstein <nsb@example.com>
Subject: Additional text
Content-Type: Text/plain; charset=ISO-8859-1
Content-Transfer-Encoding: Quoted-printable

  ... Additional text in ISO-8859-1 goes here ...

--unique-boundary-1--
",
    )
}

#[test]
fn forwarded_message_is_derived() {
    let r = read(&rfc2046());
    let forwards: Vec<_> = r
        .derived
        .iter()
        .filter(|d| d.kind == DerivedKind::Forward)
        .collect();
    assert_eq!(forwards.len(), 1, "{:?}", r.derived);
    let f = forwards[0];
    assert_eq!(f.part, "5");
    assert_eq!(f.mime, "message/rfc822");
    assert_eq!(f.sha256, sha256_hex(&f.bytes));
    assert!(is_key_safe(&f.key));
    // The key is the one the forward's own read gives it (here a content key: the forward
    // has no Message-ID).
    let own = read_with(
        &f.bytes,
        &MessageContext {
            depth: 1,
            ..MessageContext::alone(SourceFormat::Eml)
        },
    );
    assert_eq!(facts(&own).key, f.key);
    assert_eq!(facts(&own).id_from.as_deref(), Some("content"));
    assert_eq!(
        facts(&r).forwards,
        vec![MailRef {
            id: String::new(),
            key: f.key.clone(),
        }]
    );
    assert!(
        has_attachment_links(&r).contains(&&DocLink {
            kind: "has_attachment".into(),
            target: format!("mail/{}", f.key),
        }),
        "{:?}",
        r.outcome.document.facets.links
    );
    // The forward is listed, the part inside it is not; the other parts without a reader
    // and without a file name are listed only.
    let listed = listed(&r);
    assert!(listed.contains(&"5".to_string()), "{listed:?}");
    assert!(!listed.iter().any(|id| id.starts_with("5.")), "{listed:?}");
    let table = parts_table(&r);
    let row = table.iter().find(|row| row[0] == "5").expect("a row");
    assert_eq!(row[4], "forward");
    assert!(
        r.derived
            .iter()
            .all(|d| d.kind == DerivedKind::Forward || !d.mime.starts_with("text/enriched")),
        "a part without a reader and without a name is not derived: {:?}",
        r.derived
    );
}

#[test]
fn forward_key_from_a_message_id_matches_its_own_read() {
    let mail = crlf(
        "From: a@example.com
To: b@example.net
Subject: Fwd: report
Message-ID: <outer@example.com>
Content-Type: multipart/mixed; boundary=\"o\"

--o
Content-Type: text/plain

See below.
--o
Content-Type: message/rfc822

From: c@example.org
Subject: Report
Message-ID: <Inner.1@Example.ORG>

Inner text.
--o--
",
    );
    let r = read(&mail);
    assert_eq!(r.derived.len(), 1);
    let f = &r.derived[0];
    let own = read(&f.bytes);
    assert_eq!(facts(&own).key, f.key);
    assert_eq!(
        facts(&r).forwards,
        vec![MailRef {
            id: facts(&own).id.clone().expect("an id"),
            key: f.key.clone(),
        }]
    );
}

/// A mail that forwards a mail with a PDF attachment.
fn forward_with_pdf() -> Vec<u8> {
    crlf(
        "From: a@example.com
To: b@example.net
Subject: Fwd: the report
Message-ID: <outer-pdf@example.com>
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"outer\"

--outer
Content-Type: text/plain

Outer words.
--outer
Content-Type: message/rfc822

From: c@example.org
To: a@example.com
Subject: The report
Message-ID: <inner-pdf@example.org>
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"inner\"

--inner
Content-Type: text/plain

Forwarded text body.
--inner
Content-Type: application/pdf; name=\"report.pdf\"
Content-Disposition: attachment; filename=\"report.pdf\"
Content-Transfer-Encoding: base64

JVBERi0xLjQKJSVFT0YK
--inner--
--outer--
",
    )
}

#[test]
fn forward_parts_belong_to_the_forward() {
    let reads_everything = |_: &[u8], _: &str| true;
    let ctx = MessageContext {
        reads: &reads_everything,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&forward_with_pdf(), &ctx);
    assert_eq!(
        r.derived.iter().map(|d| d.kind).collect::<Vec<_>>(),
        vec![DerivedKind::Forward],
        "the outer read derives the forward only"
    );
    assert_eq!(has_attachment_links(&r).len(), 1);
    assert!(
        facts(&r).attachments.is_empty(),
        "no PDF in the outer facts"
    );
    assert_eq!(listed(&r), vec!["2"], "no PDF row in the outer parts table");
    let body = format!("{:?}", r.outcome.document.body);
    assert!(
        !body.contains("Forwarded text body"),
        "the outer body is not the forward's text"
    );
    // The forward's own read has the PDF.
    let own = read_with(&r.derived[0].bytes, &MessageContext { depth: 1, ..ctx });
    assert_eq!(
        own.derived
            .iter()
            .map(|d| d.mime.as_str())
            .collect::<Vec<_>>(),
        vec!["application/pdf"]
    );
}

#[test]
fn forward_depth_moves_both_ways() {
    let max = Limits::default().max_container_depth;
    let inside = MessageContext {
        depth: max - 1,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&forward_with_pdf(), &inside);
    assert_eq!(r.derived.len(), 1, "a forward within the limit is derived");

    let at = MessageContext {
        depth: max,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&forward_with_pdf(), &at);
    assert!(r.derived.is_empty(), "a forward past the limit is not read");
    assert!(facts(&r).forwards.is_empty());
    assert!(has_attachment_links(&r).is_empty());
    assert_eq!(listed(&r), vec!["2"], "it is still listed");
    let losses = losses_at(&r, "part/2");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].why, LossReason::Limit);
    assert_eq!(losses[0].severity, Severity::Warning);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
}

/// `mixed(alternative(text, html), forward)` where the forward is the same shape, `levels`
/// forwards deep, each level with a `multipart/related` in its alternative.
fn forwards_nested(levels: u32) -> String {
    let mut inner = "From: z@example.org
Subject: Bottom
Message-ID: <bottom@example.org>
Content-Type: text/plain

Bottom text."
        .to_string();
    for level in 0..levels {
        inner = format!(
            "From: f{level}@example.org
Subject: Level {level}
Message-ID: <level-{level}@example.org>
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"m{level}\"

--m{level}
Content-Type: multipart/alternative; boundary=\"a{level}\"

--a{level}
Content-Type: text/plain

Plain {level}.
--a{level}
Content-Type: multipart/related; boundary=\"r{level}\"

--r{level}
Content-Type: text/html

<p>Html {level}</p>
--r{level}
Content-Type: image/png
Content-ID: <pic{level}@example.org>

PNG
--r{level}--
--a{level}--
--m{level}
Content-Type: message/rfc822

{inner}
--m{level}--"
        );
    }
    inner
}

/// The losses that name a part cut by the depth cap.
fn depth_losses(read: &MailRead) -> Vec<&Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.what.contains("nested deeper"))
        .collect()
}

#[test]
fn mail_mime_depth_holds_every_forward_level() {
    assert!(
        MAIL_MIME_DEPTH >= 4 + 2 * Limits::default().max_container_depth,
        "every forward level the container depth allows fits"
    );
}

/// The caps the reader parses a mail with under the default limits.
fn read_caps() -> mimeparts::Caps {
    mimeparts::Caps {
        max_depth: MAIL_MIME_DEPTH,
        max_part_bytes: Limits::default().max_file_bytes,
        ..mimeparts::Caps::default()
    }
}

/// The `DepthCut` problems of the parse the reader makes. The read itself does not show a
/// cut inside a forward (the forward's own read does), so the parse is checked directly.
fn depth_cuts(mail: &[u8]) -> Vec<mimeparts::Problem> {
    mimeparts::parse(mail, &read_caps())
        .expect("a mail")
        .problems
        .into_iter()
        .filter(|p| matches!(p, mimeparts::Problem::DepthCut { .. }))
        .collect()
}

#[test]
fn ordinary_forward_is_not_cut_by_depth() {
    // mixed, alternative, a forwarded mixed plus alternative mail.
    let one = crlf(&forwards_nested(1));
    assert_eq!(depth_cuts(&one), vec![]);
    let r = read(&one);
    assert!(
        depth_losses(&r).is_empty(),
        "{:?}",
        r.outcome.document.losses
    );
    assert_eq!(r.derived.len(), 1);
    // Every forward level the default container depth allows, each with a related part.
    let deep = crlf(&forwards_nested(Limits::default().max_container_depth));
    let parsed = mimeparts::parse(&deep, &mimeparts::Caps::default()).expect("a mail");
    assert!(
        parsed
            .problems
            .iter()
            .any(|p| matches!(p, mimeparts::Problem::DepthCut { .. })),
        "the mimeparts default would cut it"
    );
    assert_eq!(depth_cuts(&deep), vec![], "the read caps hold it");
    let r = read(&deep);
    assert!(
        depth_losses(&r).is_empty(),
        "{:?}",
        r.outcome.document.losses
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

/// A mail whose multiparts nest `levels` deep, with one text leaf at the bottom.
fn nested(levels: u32) -> Vec<u8> {
    let mut m = b"From: a@example.com\r\nMessage-ID: <nested@example.com>\r\nMIME-Version: 1.0\r\n"
        .to_vec();
    for level in 0..levels {
        m.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=\"L{level}\"\r\n\r\n--L{level}\r\n")
                .as_bytes(),
        );
    }
    m.extend_from_slice(b"Content-Type: text/plain\r\n\r\nbottom\r\n");
    for level in (0..levels).rev() {
        m.extend_from_slice(format!("--L{level}--\r\n").as_bytes());
    }
    m
}

#[test]
fn mail_mime_depth_moves_both_ways() {
    // `MAIL_MIME_DEPTH` multiparts, the mail's own included (as `mimeparts` counts them).
    let at = read(&nested(MAIL_MIME_DEPTH));
    assert!(
        depth_losses(&at).is_empty(),
        "{:?}",
        at.outcome.document.losses
    );
    assert!(listed(&at).is_empty(), "the bottom text is body text");

    let past = read(&nested(MAIL_MIME_DEPTH + 1));
    let losses = depth_losses(&past);
    assert_eq!(losses.len(), 1, "{:?}", past.outcome.document.losses);
    assert_eq!(losses[0].why, LossReason::Limit);
    assert!(losses[0].location.starts_with("part/"), "{losses:?}");
    // The cut container is listed without a size: it has no bytes, and 0 would be a wrong
    // value.
    let table = parts_table(&past);
    assert_eq!(table.len(), 2, "{table:?}");
    assert_eq!(table[1][3], "");
    assert_eq!(past.outcome.completeness, Completeness::Partial);
}

#[test]
fn hostile_nesting_stays_within_the_search_budget() {
    if mimeparts::work_steps().is_none() {
        return;
    }
    // Far deeper than the cap: the boundary search budget is (MAIL_MIME_DEPTH + 1) times the
    // input plus the floor; the reader adds no pass of its own over the bytes.
    for levels in [60, 240] {
        let mail = nested(levels);
        let before = mimeparts::work_steps().expect("debug build");
        let r = read(&mail);
        let steps = mimeparts::work_steps().expect("debug build") - before;
        assert_eq!(depth_losses(&r).len(), 1);
        let floor = mimeparts::Caps::default().min_search_bytes;
        let factor = u64::from(MAIL_MIME_DEPTH) + 1 + 4;
        assert!(
            steps <= floor + factor * mail.len() as u64,
            "{levels}: {steps} steps for {} bytes",
            mail.len()
        );
    }
}

#[test]
fn encrypted_body_is_a_named_loss() {
    // RFC 3156 section 4.
    let pgp = crlf(
        "From: a@example.com
To: b@example.net
Subject: secret
Message-ID: <pgp@example.com>
MIME-Version: 1.0
Content-Type: multipart/encrypted; boundary=foo;
   protocol=\"application/pgp-encrypted\"

--foo
Content-Type: application/pgp-encrypted

Version: 1

--foo
Content-Type: application/octet-stream

-----BEGIN PGP MESSAGE-----

hIwDY32hYGCE8MkBA/wOu7d45aUxF4Q0RKJprD3v5Z9K1YcRJ2fve87lMlDlx4Oj
=XO1y
-----END PGP MESSAGE-----

--foo--
",
    );
    let r = read(&pgp);
    let losses = losses_with(&r, LossReason::Encrypted);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(
        losses[0].what,
        "encrypted body (S/MIME or PGP), not decrypted"
    );
    assert_eq!(losses[0].severity, Severity::Warning);
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert_eq!(r.outcome.completeness, Completeness::Partial);

    // RFC 8551 section 3.3, with a file name: still not derived.
    let smime = crlf(
        "From: a@example.com
To: b@example.net
Subject: secret
Message-ID: <smime@example.com>
MIME-Version: 1.0
Content-Type: application/pkcs7-mime; smime-type=Enveloped-Data; name=smime.p7m
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=smime.p7m

MIIBHgYJKoZIhvcNAQcDoIIBDzCCAQsCAQAxgcAwgb0CAQAwJjASMRAwDgYDVQQDEwdDYXJ0
",
    );
    let r = read(&smime);
    let losses = losses_with(&r, LossReason::Encrypted);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert_eq!(listed(&r), vec!["1"]);
    assert_eq!(parts_table(&r)[1][4], "encrypted");

    // A signed mail is read; its signature is listed, not derived, and no loss.
    let signed = crlf(
        "From: a@example.com
To: b@example.net
Subject: signed
Message-ID: <signed@example.com>
MIME-Version: 1.0
Content-Type: multipart/signed; boundary=bar; micalg=pgp-sha256;
   protocol=\"application/pgp-signature\"

--bar
Content-Type: text/plain

Signed words.
--bar
Content-Type: application/pgp-signature; name=\"signature.asc\"
Content-Disposition: attachment; filename=\"signature.asc\"

-----BEGIN PGP SIGNATURE-----

iQEzBAEBCAAdFiEE
=abcd
-----END PGP SIGNATURE-----
--bar--
",
    );
    let r = read(&signed);
    assert!(losses_with(&r, LossReason::Encrypted).is_empty());
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert_eq!(
        parts_table(&r)[1..],
        [vec![
            "2".to_string(),
            "application/pgp-signature".into(),
            "signature.asc".into(),
            parts_table(&r)[1][3].clone(),
            "signature".into(),
        ]]
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn calendar_part_is_derived_and_unknown_part_is_listed() {
    let mail = crlf(
        "From: a@example.com
To: b@example.net
Subject: Meeting
Message-ID: <cal@example.com>
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary=\"c\"

--c
Content-Type: text/plain

Please come.
--c
Content-Type: text/calendar; charset=utf-8; method=REQUEST

BEGIN:VCALENDAR
VERSION:2.0
METHOD:REQUEST
BEGIN:VEVENT
UID:meeting-1@example.com
DTSTART:20220101T100000Z
SUMMARY:Meeting
END:VEVENT
END:VCALENDAR
--c
Content-Type: application/x-unknown

opaque bytes
--c--
",
    );
    let reads_calendar = |bytes: &[u8], _: &str| bytes.starts_with(b"BEGIN:VCALENDAR");
    let ctx = MessageContext {
        reads: &reads_calendar,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&mail, &ctx);
    assert_eq!(r.derived.len(), 1, "{:?}", r.derived);
    let d = &r.derived[0];
    assert_eq!((d.kind, d.part.as_str()), (DerivedKind::Attachment, "2"));
    assert_eq!(d.mime, "text/calendar");
    assert_eq!(d.name, None);
    assert_eq!(facts(&r).attachments.len(), 1);
    assert_eq!(facts(&r).attachments[0].part, "2");
    assert_eq!(has_attachment_links(&r).len(), 1);
    let table = parts_table(&r);
    assert_eq!(listed(&r), vec!["2", "3"]);
    assert_eq!(table[2][1], "application/x-unknown");
    assert_eq!(table[2][4], "other");
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn same_bytes_twice_are_one_derived_part_and_one_link() {
    let gif = attachment_bytes(100);
    let part = |name: &str| {
        format!(
            "--B
Content-Type: application/octet-stream
Content-Disposition: attachment; filename=\"{name}\"
Content-Transfer-Encoding: base64

{}
",
            base64_lines(&gif)
        )
    };
    let mail = crlf(&format!(
        "From: a@example.com
Message-ID: <twice@example.com>
Content-Type: multipart/mixed; boundary=\"B\"

--B
Content-Type: text/plain

Two names.
{}{}--B--
",
        part("a.gif"),
        part("b.gif")
    ));
    let r = read(&mail);
    assert_eq!(r.derived.len(), 1, "one document per key");
    assert_eq!(has_attachment_links(&r).len(), 1);
    let names: Vec<_> = facts(&r)
        .attachments
        .iter()
        .map(|a| (a.part.as_str(), a.name.as_deref()))
        .collect();
    assert_eq!(names, vec![("2", Some("a.gif")), ("3", Some("b.gif"))]);
}

#[test]
fn long_header_lists_are_capped_with_a_loss() {
    let mail = |n: usize| {
        let ids: Vec<String> = (0..n).map(|i| format!("<{i}@example.com>")).collect();
        crlf(&format!(
            "From: a@example.com
To: b@example.net
Subject: long thread
Message-ID: <long@example.com>
References: {}

Body.
",
            ids.join("\n ")
        ))
    };
    let small = mail(10_000);
    let before = mimeparts::work_steps();
    let r = read(&small);
    let after = mimeparts::work_steps();
    assert_eq!(facts(&r).references.len(), 1_000);
    let losses = losses_at(&r, "header/References");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(
        losses[0].what,
        "References cut at 1000 ids, 9000 more not written"
    );
    assert_eq!(losses[0].severity, Severity::Info);
    let references = r
        .outcome
        .document
        .facets
        .links
        .iter()
        .filter(|l| l.kind == "references")
        .count();
    assert_eq!(references, 1_000, "the relations are capped too");
    if let (Some(before), Some(after)) = (before, after) {
        // A few passes over the input: the parse, the id scan, no work per id kept beyond
        // the cap.
        let steps = after - before;
        assert!(
            steps <= 8 * small.len() as u64,
            "{steps} steps for {} bytes",
            small.len()
        );
        let large = mail(40_000);
        let before = mimeparts::work_steps().expect("debug build");
        read(&large);
        let large_steps = mimeparts::work_steps().expect("debug build") - before;
        assert!(
            large_steps <= 8 * large.len() as u64,
            "{large_steps} steps for {} bytes",
            large.len()
        );
    }
}

#[test]
fn damaged_top_header_block_of_a_single_part_mail_is_a_header_loss() {
    // A header block that runs to the end without a blank line.
    let mail = crlf("From: a@example.com\nSubject: no body\nMessage-ID: <nb@example.com>");
    let parsed = mimeparts::parse(&mail, &mimeparts::Caps::default()).expect("a mail");
    let malformed: Vec<_> = parsed
        .problems
        .iter()
        .filter(|p| matches!(p, mimeparts::Problem::Malformed { .. }))
        .collect();
    assert!(!malformed.is_empty(), "{:?}", parsed.problems);
    let r = read(&mail);
    let header = losses_at(&r, "header");
    assert_eq!(
        header.len(),
        malformed.len(),
        "{:?}",
        r.outcome.document.losses
    );
    assert!(header[0].what.contains("no_blank_line"), "{header:?}");
    assert_eq!(header[0].why, LossReason::Damaged);
    assert!(
        losses_at(&r, "part/1").is_empty(),
        "the top block is not named as a part: {:?}",
        r.outcome.document.losses
    );
}

#[test]
fn an_envelope_problem_and_a_part_problem_are_each_one_loss() {
    let mail = crlf(
        "From: a@example.com
Subject: =?x-no-such-charset?Q?Hello?=
Message-ID: <two@example.com>
Content-Type: multipart/mixed; boundary=\"p\"

--p
Content-Type: text/plain

Words.
--p
Content-Type: application/octet-stream; name=\"x.bin\"
Content-Transfer-Encoding: x-unknown-encoding

abc
--p--
",
    );
    let r = read(&mail);
    let subject = losses_at(&r, "header/Subject");
    assert_eq!(subject.len(), 1, "{:?}", r.outcome.document.losses);
    let part = losses_at(&r, "part/2");
    assert_eq!(part.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(part[0].why, LossReason::Damaged);
    // Every loss of the read comes from one problem: as many losses as problems.
    let caps = mimeparts::Caps {
        max_depth: MAIL_MIME_DEPTH,
        max_part_bytes: Limits::default().max_file_bytes,
        ..mimeparts::Caps::default()
    };
    let problems = mimeparts::parse(&mail, &caps).expect("a mail").problems;
    assert_eq!(
        r.outcome.document.losses.len(),
        problems.len(),
        "{:?} from {problems:?}",
        r.outcome.document.losses
    );
    // A part without bytes is listed without a size and not derived.
    assert!(r.derived.is_empty());
    assert_eq!(parts_table(&r)[1][3], "");
}

/// A header field of `bytes` bytes, under the 256 KiB block cap.
fn pad(bytes: usize) -> String {
    format!("X-Pad: {}", "p".repeat(bytes))
}

#[test]
fn headers_cut_from_inside_a_forward_on_are_named_for_the_mail_itself() {
    // The forward's 20 parts each have 250 KB of header: the 4 MiB cap of all header bytes
    // is passed at its 17th part, and the cut runs on into the mail's own part 3.
    let mut inner = String::new();
    for i in 0..20 {
        inner.push_str(&format!(
            "--in\n{}\nContent-Type: text/plain\n\nInner {i}.\n",
            pad(250_000)
        ));
    }
    let mail = crlf(&format!(
        "From: a@example.com
Subject: big headers
Message-ID: <big@example.com>
Content-Type: multipart/mixed; boundary=\"out\"

--out
Content-Type: text/plain

Outer words.
--out
Content-Type: message/rfc822

From: b@example.net
Subject: inner
Message-ID: <inner-big@example.net>
Content-Type: multipart/mixed; boundary=\"in\"

{inner}--in--
--out
{}
Content-Type: application/octet-stream
Content-Disposition: attachment; filename=\"after.bin\"

after
--out--
",
        pad(250_000)
    ));
    let problems = mimeparts::parse(&mail, &read_caps())
        .expect("a mail")
        .problems;
    let cut = problems
        .iter()
        .find_map(|p| match p {
            mimeparts::Problem::HeadersTotalCut { part, ids, .. } => Some((part, ids)),
            _ => None,
        })
        .expect("the total header cap cuts");
    assert!(
        cut.0.starts_with("2."),
        "the cut starts in the forward: {cut:?}"
    );
    assert!(cut.1.contains(&"3".to_string()), "{cut:?}");
    let r = read(&mail);
    assert!(listed(&r).contains(&"3".to_string()), "{:?}", listed(&r));
    // Its Content-Type lay past the cut: the type is not known, never the default text/plain.
    let table = parts_table(&r);
    let row = table.iter().find(|row| row[0] == "3").expect("a row");
    assert_eq!(row[1], "unknown (header cut)", "{row:?}");
    assert!(
        r.derived.iter().all(|d| d.part != "3"),
        "part 3 has no bytes"
    );
    let losses = losses_at(&r, "part/3");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].why, LossReason::Limit);
    assert_ne!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn nested_encryption_of_another_protocol_is_a_named_loss() {
    let mail = crlf(
        "From: a@example.com
Subject: secret inside
Message-ID: <nested-enc@example.com>
Content-Type: multipart/mixed; boundary=\"o\"

--o
Content-Type: text/plain

Read the part below.
--o
Content-Type: multipart/encrypted; boundary=\"e\"; protocol=\"application/x-other\"

--e
Content-Type: application/x-other

control
--e
Content-Type: application/octet-stream; name=\"secret.bin\"
Content-Disposition: attachment; filename=\"secret.bin\"

cipher
--e--
--o--
",
    );
    let r = read(&mail);
    let losses = losses_with(&r, LossReason::Encrypted);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].location, "part/2");
    assert_eq!(losses[0].severity, Severity::Warning);
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert_eq!(listed(&r), vec!["2.1", "2.2"]);
    assert!(parts_table(&r)[1..].iter().all(|row| row[4] == "encrypted"));
}

#[test]
fn pkcs7_mime_without_smime_type_may_be_encrypted() {
    let mail = |smime_type: &str| {
        crlf(&format!(
            "From: a@example.com
Subject: opaque
Message-ID: <opaque@example.com>
Content-Type: multipart/mixed; boundary=\"o\"

--o
Content-Type: text/plain

See the part.
--o
Content-Type: application/pkcs7-mime; name=smime.p7m{smime_type}
Content-Disposition: attachment; filename=smime.p7m
Content-Transfer-Encoding: base64

MIIBHgYJKoZIhvcNAQcDoIIBDzCCAQsCAQAxgcAwgb0CAQAwJjASMRAwDgYDVQQDEwdDYXJ0
--o--
"
        ))
    };
    let r = read(&mail(""));
    let losses = losses_with(&r, LossReason::Uncertain);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].what, "may be encrypted, not decrypted");
    assert_eq!(losses[0].location, "part/2");
    assert!(losses_with(&r, LossReason::Encrypted).is_empty());
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert_ne!(r.outcome.completeness, Completeness::Complete);
    // Signed data is not encrypted: no loss, derived as the attachment it is.
    let r = read(&mail("; smime-type=signed-data"));
    assert!(losses_with(&r, LossReason::Uncertain).is_empty());
    assert!(losses_with(&r, LossReason::Encrypted).is_empty());
    assert_eq!(r.derived.len(), 1);
}

#[test]
fn a_text_part_of_an_encrypted_multipart_is_not_body_text() {
    let mail = crlf(
        "From: a@example.com
Subject: secret text
Message-ID: <enc-text@example.com>
Content-Type: multipart/encrypted; boundary=\"e\"; protocol=\"application/pgp-encrypted\"

--e
Content-Type: application/pgp-encrypted

Version: 1
--e
Content-Type: text/plain

-----BEGIN PGP MESSAGE-----

hIwDY32hYGCE8MkBA/wOu7d45aUxF4Q0RKJprD3v5Z9K1YcRJ2fve87lMlDlx4Oj
-----END PGP MESSAGE-----
--e--
",
    );
    let r = read(&mail);
    assert_eq!(
        listed(&r),
        vec!["1", "2"],
        "the ciphertext is listed, not body text"
    );
    assert!(parts_table(&r)[1..].iter().all(|row| row[4] == "encrypted"));
    let losses = losses_with(&r, LossReason::Encrypted);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].location, "body");
    assert!(r.derived.is_empty());
}

/// The loss of text outside the parts of a multipart.
const OUTSIDE: &str = "text outside the parts was not read";
/// The loss of the note before the first part of a multipart.
const PREAMBLE_NOTE: &str =
    "the note before the first part (for mail programs without MIME) was not read";

#[test]
fn text_outside_the_parts_is_an_info_loss() {
    // The forward's multipart is closed; the outer delimiter after it is garbled, so the
    // outer part that follows lands in the forward's epilogue.
    let mail = |after_inner: &str| {
        crlf(&format!(
            "From: a@example.com
Subject: garbled
Message-ID: <garbled@example.com>
Content-Type: multipart/mixed; boundary=\"out\"

--out
Content-Type: text/plain

Outer words.
--out
Content-Type: message/rfc822

From: b@example.net
Subject: inner
Message-ID: <garbled-inner@example.net>
Content-Type: multipart/mixed; boundary=\"in\"

--in
Content-Type: text/plain

Inner words.
--in--
{after_inner}
--out--
"
        ))
    };
    let r = read(&mail(
        "--outX\nContent-Type: application/octet-stream\n\nthe lost part",
    ));
    let losses = losses_at(&r, "part/2");
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].what, OUTSIDE);
    assert_eq!(losses[0].severity, Severity::Info);
    // Blank or white space only: no loss.
    for blank in ["", "   ", " \t "] {
        let r = read(&mail(blank));
        let outside: Vec<_> = r
            .outcome
            .document
            .losses
            .iter()
            .filter(|l| l.what == OUTSIDE)
            .collect();
        assert!(outside.is_empty(), "{blank:?}: {outside:?}");
    }
}

#[test]
fn a_preamble_that_is_not_blank_is_an_info_loss() {
    let mail = |preamble: &str| {
        crlf(&format!(
            "From: a@example.com
Subject: preamble
Message-ID: <preamble@example.com>
Content-Type: multipart/mixed; boundary=\"b\"

{preamble}--b
Content-Type: text/plain

Words.
--b--
"
        ))
    };
    let outside = |r: &MailRead| -> Vec<Loss> {
        r.outcome
            .document
            .losses
            .iter()
            .filter(|l| l.what == OUTSIDE)
            .cloned()
            .collect()
    };
    let note = |r: &MailRead| -> Vec<Loss> {
        r.outcome
            .document
            .losses
            .iter()
            .filter(|l| l.what == PREAMBLE_NOTE)
            .cloned()
            .collect()
    };
    // Text that looks like damaged structure: the Info loss an epilogue gets, damaged.
    let r = read(&mail("--bx\nContent-Type: application/pdf\n\nlost\n"));
    let losses = outside(&r);
    assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(losses[0].location, "body");
    assert_eq!(losses[0].severity, Severity::Info);
    assert_eq!(losses[0].why, LossReason::Damaged);
    assert!(note(&r).is_empty());
    // The usual note for readers without MIME is no damage: its own Info loss, unsupported.
    for preamble in [
        "This is a multi-part message in MIME format.\n",
        "Read this with a MIME reader.\nNote: thanks\n",
    ] {
        let r = read(&mail(preamble));
        assert!(outside(&r).is_empty(), "{:?}", r.outcome.document.losses);
        let losses = note(&r);
        assert_eq!(losses.len(), 1, "{:?}", r.outcome.document.losses);
        assert_eq!(losses[0].location, "body");
        assert_eq!(losses[0].severity, Severity::Info);
        assert_eq!(losses[0].why, LossReason::Unsupported);
        assert_eq!(
            r.outcome.completeness,
            Completeness::Complete,
            "{preamble:?}"
        );
    }
    let r = read(&mail(" \n\t\n"));
    assert_eq!(outside(&r), vec![], "white space is no loss");
    assert_eq!(note(&r), vec![], "white space is no loss");
}

#[test]
fn a_picture_sent_as_an_attachment_is_shown_for_vision_not_derived() {
    let mail = crlf(
        "From: a@example.com
Subject: fish
Message-ID: <fish@example.com>
Content-Type: multipart/mixed; boundary=\"b\"

--b
Content-Type: text/plain

Here is the fish.
--b
Content-Type: image/gif; name=\"fish.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"fish.gif\"

R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==
--b
Content-Type: image/png
Content-Transfer-Encoding: base64
Content-Disposition: attachment

iVBORw0KGgoAAAANSUhEUg==
--b
Content-Type: application/pdf
Content-Disposition: attachment; filename=\"a.pdf\"

%PDF-1.4
--b--
",
    );
    // Reads with assets extracted, as a write does.
    let opts = ReadOptions {
        extract_assets: true,
        ..ReadOptions::default()
    };
    let r = read_message(
        &source(&mail),
        &MessageContext::alone(SourceFormat::Eml),
        &opts,
        &Budget::new(Limits::default()),
    );
    let doc = &r.outcome.document;
    let ids: Vec<(&str, bool, Option<&str>)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.needs_vision, a.caption.as_deref()))
        .collect();
    assert_eq!(
        ids,
        vec![("mail-2", true, Some("fish.gif")), ("mail-3", true, None)]
    );
    let blobs: Vec<&str> = r.outcome.blobs.iter().map(|b| b.asset.as_str()).collect();
    assert_eq!(blobs, ["mail-2", "mail-3"]);
    assert!(
        doc.body
            .iter()
            .any(|b| matches!(b, Block::Media { asset, .. } if asset == "mail-2")),
        "{:?}",
        doc.body
    );
    // Only the PDF is a document of its own; the pictures keep their facts without a key.
    let derived: Vec<&str> = r.derived.iter().map(|d| d.part.as_str()).collect();
    assert_eq!(derived, ["4"]);
    let keys: Vec<(&str, bool)> = facts(&r)
        .attachments
        .iter()
        .map(|a| (a.part.as_str(), a.key.is_empty()))
        .collect();
    assert_eq!(keys, vec![("2", true), ("3", true), ("4", false)]);
    assert_eq!(doc.facets.links.len(), 1, "{:?}", doc.facets.links);
}

/// Older mail programs and phones send a picture as `application/octet-stream`. Its bytes
/// tell: GIF bytes are a picture for vision (typed by the bytes, as the written file is), other
/// bytes stay an attachment of its own. A picture name without picture bytes is no picture.
#[test]
fn a_picture_declared_octet_stream_is_typed_by_its_bytes() {
    let mail = crlf(
        "From: a@example.com
Subject: fish
Message-ID: <octet@example.com>
Content-Type: multipart/mixed; boundary=\"b\"

--b
Content-Type: text/plain

Here is the fish.
--b
Content-Type: application/octet-stream; name=\"fish.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"fish.gif\"

R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==
--b
Content-Type: application/octet-stream; name=\"not.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"not.gif\"

AEJJTgECAwQFBgcICQ==
--b
Content-Type: application/octet-stream; name=\"about.gif\"
Content-Disposition: attachment; filename=\"about.gif\"

GIF89a is a picture format from 1989.
--b--
",
    );
    let opts = ReadOptions {
        extract_assets: true,
        ..ReadOptions::default()
    };
    let r = read_message(
        &source(&mail),
        &MessageContext::alone(SourceFormat::Eml),
        &opts,
        &Budget::new(Limits::default()),
    );
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str, bool)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str(), a.needs_vision))
        .collect();
    assert_eq!(assets, vec![("mail-2", "image/gif", true)]);
    let blobs: Vec<&str> = r.outcome.blobs.iter().map(|b| b.asset.as_str()).collect();
    assert_eq!(blobs, ["mail-2"]);
    // Text that starts with `GIF89a` is no picture: it stays an attachment of its own.
    let derived: Vec<&str> = r.derived.iter().map(|d| d.part.as_str()).collect();
    assert_eq!(derived, ["3", "4"]);
    // The facts keep the type the mail declared.
    let facts: Vec<(&str, &str, bool)> = facts(&r)
        .attachments
        .iter()
        .map(|a| (a.part.as_str(), a.mime.as_str(), a.key.is_empty()))
        .collect();
    assert_eq!(
        facts,
        vec![
            ("2", "application/octet-stream", true),
            ("3", "application/octet-stream", false),
            ("4", "application/octet-stream", false)
        ]
    );
}

/// The bytes are checked against a declared picture. Bytes of another picture type are shown
/// as that type, with a note. Bytes Rezzer cannot confirm stay a picture of the declared type
/// for vision, with a note: never listed without one.
#[test]
fn a_declared_picture_is_checked_against_its_bytes() {
    let mail = crlf(
        "From: a@example.com
Subject: pictures
Message-ID: <declared@example.com>
Content-Type: multipart/mixed; boundary=\"b\"

--b
Content-Type: text/plain

Two pictures.
--b
Content-Type: image/gif; name=\"really.png\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"really.png\"

iVBORw0KGgoAAAANSUhEUg==
--b
Content-Type: image/gif; name=\"junk.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"junk.gif\"

AEJJTgECAwQFBgcICQ==
--b
Content-Type: image/jpg; name=\"alias.jpg\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"alias.jpg\"

/9j/4AAQ
--b--
",
    );
    let r = read(&mail);
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str()))
        .collect();
    assert_eq!(
        assets,
        vec![
            ("mail-2", "image/png"),
            ("mail-3", "image/gif"),
            ("mail-4", "image/jpeg")
        ]
    );
    assert!(r.derived.is_empty());
    let mut notes: Vec<(&str, LossReason, Severity)> = doc
        .losses
        .iter()
        .filter(|l| l.location.starts_with("part/"))
        .map(|l| (l.location.as_str(), l.why, l.severity))
        .collect();
    notes.sort_by_key(|n| n.0);
    assert_eq!(
        notes,
        vec![
            ("part/2", LossReason::Damaged, Severity::Info),
            ("part/3", LossReason::Uncertain, Severity::Info),
        ],
        "{:#?}",
        doc.losses
    );
    let at = |loc: &str| {
        doc.losses
            .iter()
            .find(|l| l.location == loc)
            .map(|l| l.what.clone())
            .unwrap_or_default()
    };
    assert!(at("part/2").contains("declared image/gif") && at("part/2").contains("image/png"));
    assert!(at("part/3").contains("cannot confirm"), "{}", at("part/3"));
}

/// A picture Rezzer can't confirm by its bytes (TIFF, HEIC, as phones send) is still a
/// picture for vision, extracted, with its declared type and a note. A BMP whose bytes carry
/// the BMP signature is confirmed, as the pipeline confirms it when it names the file: no
/// note. Bytes that contradict the declared type (plain text, a PDF) make it an attachment of
/// its own, with a note.
#[test]
fn a_picture_rezzer_cannot_confirm_stays_for_vision_unless_its_bytes_contradict() {
    let bmp = {
        let mut v = b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
        v.resize(70, 0);
        v
    };
    let tiff = {
        let mut v = b"II*\0\x08\0\0\0".to_vec();
        v.resize(40, 0);
        v
    };
    let heic = {
        let mut v = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
        v.resize(60, 1);
        v
    };
    let text = b"This is no picture, only words.\n".to_vec();
    let pdf = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n".to_vec();
    let mut mail = String::from(
        "From: a@example.com\r\nSubject: pics\r\nMessage-ID: <pics@example.com>\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\n\
         Content-Type: text/plain\r\n\r\nPictures.\r\n",
    );
    for (declared, name, bytes) in [
        ("image/bmp", "a.bmp", &bmp),
        ("image/tiff", "b.tif", &tiff),
        ("image/heic", "c.heic", &heic),
        ("image/png", "d.png", &text),
        ("image/jpeg", "e.jpg", &pdf),
    ] {
        mail.push_str(&format!(
            "--b\r\nContent-Type: {declared}; name=\"{name}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{}\r\n",
            base64_lines(bytes).replace('\n', "\r\n")
        ));
    }
    mail.push_str("--b--\r\n");
    let r = read_message(
        &source(mail.as_bytes()),
        &MessageContext::alone(SourceFormat::Eml),
        &ReadOptions {
            extract_assets: true,
            ..ReadOptions::default()
        },
        &Budget::new(Limits::default()),
    );
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str, bool)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str(), a.needs_vision))
        .collect();
    assert_eq!(
        assets,
        vec![
            ("mail-2", "image/bmp", true),
            ("mail-3", "image/tiff", true),
            ("mail-4", "image/heic", true),
        ]
    );
    let blobs: Vec<&str> = r.outcome.blobs.iter().map(|b| b.asset.as_str()).collect();
    assert_eq!(blobs, ["mail-2", "mail-3", "mail-4"]);
    let derived: Vec<&str> = r.derived.iter().map(|d| d.part.as_str()).collect();
    assert_eq!(derived, ["5", "6"]);
    let mut notes: Vec<(&str, LossReason)> = doc
        .losses
        .iter()
        .filter(|l| l.location.starts_with("part/"))
        .map(|l| (l.location.as_str(), l.why))
        .collect();
    notes.sort_by_key(|n| n.0);
    assert_eq!(
        notes,
        vec![
            ("part/3", LossReason::Uncertain),
            ("part/4", LossReason::Uncertain),
            ("part/5", LossReason::Damaged),
            ("part/6", LossReason::Damaged),
        ],
        "{:#?}",
        doc.losses
    );
    let at = |loc: &str| {
        doc.losses
            .iter()
            .find(|l| l.location == loc)
            .map(|l| l.what.clone())
            .unwrap_or_default()
    };
    assert!(
        at("part/4").contains("declared image/heic"),
        "{}",
        at("part/4")
    );
    assert!(at("part/5").contains("text/plain"), "{}", at("part/5"));
    assert!(at("part/6").contains("application/pdf"), "{}", at("part/6"));
    assert!(doc.losses.iter().all(|l| l.severity == Severity::Info));
}

/// Picture types that are text by design (SVG, XBM, XPM, EPS) are not contradicted by text:
/// an attached SVG is a picture for vision, confirmed by its root element (no note); an XBM
/// keeps the note that its type is not confirmed. JSON declared as SVG is no picture.
#[test]
fn a_text_picture_type_is_not_contradicted_by_text() {
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>\n".to_vec();
    let xbm = b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0x00 };\n".to_vec();
    let json = b"{\"not\": \"a picture\"}".to_vec();
    let mut mail = String::from(
        "From: a@example.com\r\nSubject: svg\r\nMessage-ID: <svg@example.com>\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\n\
         Content-Type: text/plain\r\n\r\nDrawings.\r\n",
    );
    for (declared, name, bytes) in [
        ("image/svg+xml", "a.svg", &svg),
        ("image/x-xbitmap", "b.xbm", &xbm),
        ("image/svg+xml", "c.svg", &json),
    ] {
        mail.push_str(&format!(
            "--b\r\nContent-Type: {declared}; name=\"{name}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{}\r\n",
            base64_lines(bytes).replace('\n', "\r\n")
        ));
    }
    mail.push_str("--b--\r\n");
    let r = read(mail.as_bytes());
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str()))
        .collect();
    assert_eq!(
        assets,
        vec![("mail-2", "image/svg+xml"), ("mail-3", "image/x-xbitmap")]
    );
    let derived: Vec<&str> = r.derived.iter().map(|d| d.part.as_str()).collect();
    assert_eq!(derived, ["4"]);
    let mut notes: Vec<(&str, LossReason)> = doc
        .losses
        .iter()
        .filter(|l| l.location.starts_with("part/"))
        .map(|l| (l.location.as_str(), l.why))
        .collect();
    notes.sort_by_key(|n| n.0);
    assert_eq!(
        notes,
        vec![
            ("part/3", LossReason::Uncertain),
            ("part/4", LossReason::Damaged),
        ],
        "{:#?}",
        doc.losses
    );
}

/// Whole-branch review I-3: `text/enriched` and `text/watch-html` in a `multipart/alternative`
/// with a shown body are versions of the body: listed as `text version`, no attachment, no
/// `has_attachment` link, even when a reader would read their bytes. The HTML is shown, the
/// plain text is a version too.
#[test]
fn enriched_and_watch_html_alternatives_are_versions() {
    let mail = crlf(
        "From: a@example.com
To: b@example.com
Subject: alt
Message-ID: <alt1@example.com>
MIME-Version: 1.0
Content-Type: multipart/alternative; boundary=\"B\"

--B
Content-Type: text/plain; charset=utf-8

Plain version.
--B
Content-Type: text/enriched; charset=utf-8

<bold>Enriched</bold> version.
--B
Content-Type: text/watch-html; charset=utf-8

<b>Watch</b> version.
--B
Content-Type: text/html; charset=utf-8

<html><body><p>HTML version.</p></body></html>
--B--
",
    );
    let reads_all = |_: &[u8], _: &str| true;
    let ctx = MessageContext {
        reads: &reads_all,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&mail, &ctx);
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert!(
        facts(&r).attachments.is_empty(),
        "{:?}",
        facts(&r).attachments
    );
    assert!(has_attachment_links(&r).is_empty());
    let table = parts_table(&r);
    let roles: Vec<(&str, &str)> = table
        .iter()
        .skip(1)
        .map(|row| (row[1].as_str(), row[4].as_str()))
        .collect();
    assert_eq!(
        roles,
        [
            ("text/plain", "text version"),
            ("text/enriched", "text version"),
            ("text/watch-html", "text version"),
        ],
        "{table:?}"
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

/// I-3 without HTML: an enriched version beside a plain text body is a version, and the plain
/// text is shown.
#[test]
fn an_enriched_version_beside_plain_text_is_a_version() {
    let mail = crlf(
        "From: a@example.com
To: b@example.com
Subject: alt
Message-ID: <alt2@example.com>
MIME-Version: 1.0
Content-Type: multipart/alternative; boundary=\"B\"

--B
Content-Type: text/plain; charset=utf-8

Plain version.
--B
Content-Type: text/enriched; charset=utf-8

<bold>Enriched</bold> version.
--B--
",
    );
    let reads_all = |_: &[u8], _: &str| true;
    let ctx = MessageContext {
        reads: &reads_all,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&mail, &ctx);
    assert!(r.derived.is_empty(), "{:?}", r.derived);
    assert!(has_attachment_links(&r).is_empty());
    let table = parts_table(&r);
    assert_eq!(table[1][1], "text/enriched", "{table:?}");
    assert_eq!(table[1][4], "text version", "{table:?}");
    let body: Vec<String> = r
        .outcome
        .document
        .body
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, .. } => Some(plain_text(inlines)),
            _ => None,
        })
        .collect();
    assert!(body.iter().any(|p| p == "Plain version."), "{body:?}");
}

/// I-3, the other way: an Outlook invite's `text/calendar` in the alternative is no version of
/// the body. It keeps its attachment document and its `has_attachment` link.
#[test]
fn an_invite_in_an_alternative_keeps_its_attachment() {
    let mail = crlf(
        "From: Olaf <olaf@example.com>
To: me@example.org
Subject: Meeting
Message-ID: <inv1@example.com>
MIME-Version: 1.0
Content-Type: multipart/alternative; boundary=\"A\"

--A
Content-Type: text/plain; charset=utf-8

Join the meeting.
--A
Content-Type: text/html; charset=utf-8

<html><body><p>Join the meeting.</p></body></html>
--A
Content-Type: text/calendar; charset=utf-8; method=REQUEST

BEGIN:VCALENDAR
METHOD:REQUEST
BEGIN:VEVENT
SUMMARY:Meeting
DTSTART:20231121T100000Z
END:VEVENT
END:VCALENDAR
--A--
",
    );
    let reads_calendar = |bytes: &[u8], _: &str| bytes.starts_with(b"BEGIN:VCALENDAR");
    let ctx = MessageContext {
        reads: &reads_calendar,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    let r = read_with(&mail, &ctx);
    assert_eq!(r.derived.len(), 1, "{:?}", r.derived);
    assert_eq!(r.derived[0].mime, "text/calendar");
    assert_eq!(has_attachment_links(&r).len(), 1);
    let table = parts_table(&r);
    let calendar = table.iter().find(|row| row[1] == "text/calendar").unwrap();
    assert_eq!(calendar[4], "other", "{table:?}");
}
