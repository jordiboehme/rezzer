// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HTML bodies, read by the HTML reader in place: the choice between the text and the HTML
//! version, `cid:` pictures through the mail's own parts (never a forward's), the parts the
//! HTML uses, quotes, the shared budget and the work. Every mail is built in code (CPython
//! `msg_15` and Outlook shapes, rewritten with example.com names).

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, FormatId, Inline, Loss, LossReason,
    MailFacts, ReadOptions, Severity, Source, plain_text,
};
use rezzer_read_mail::{MailRead, MessageContext, SourceFormat, read_message};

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
    text.split('\n')
        .collect::<Vec<_>>()
        .join("\r\n")
        .into_bytes()
}

fn read_full(bytes: &[u8], ctx: &MessageContext<'_>, extract: bool, budget: &Budget) -> MailRead {
    read_message(
        &source(bytes),
        ctx,
        &ReadOptions {
            extract_assets: extract,
            ..ReadOptions::default()
        },
        budget,
    )
}

fn read(bytes: &[u8]) -> MailRead {
    read_full(
        bytes,
        &MessageContext::alone(SourceFormat::Eml),
        false,
        &Budget::new(Limits::default()),
    )
}

/// A read with a reader for every part, so a part that is listed and not excluded would be
/// derived.
fn read_all_readers(bytes: &[u8]) -> MailRead {
    let ctx = MessageContext {
        reads: &|_: &[u8], _: &str| true,
        ..MessageContext::alone(SourceFormat::Eml)
    };
    read_full(bytes, &ctx, false, &Budget::new(Limits::default()))
}

fn body(read: &MailRead) -> &[Block] {
    &read.outcome.document.body
}

fn facts(read: &MailRead) -> &MailFacts {
    read.outcome
        .document
        .facets
        .mail
        .as_ref()
        .expect("mail facts")
}

fn losses(read: &MailRead) -> &[Loss] {
    &read.outcome.document.losses
}

/// The rows of the table with role `role` as text, the header row first.
fn table(read: &MailRead, role: Option<&str>) -> Vec<Vec<String>> {
    body(read)
        .iter()
        .find_map(|b| match b {
            Block::Table { role: r, rows, .. } if r.as_deref() == role => Some(
                rows.iter()
                    .map(|row| row.iter().map(|c| plain_text(&c.inlines)).collect())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

/// The ids and roles of the parts table, without the header row.
fn listed(read: &MailRead) -> Vec<(String, String)> {
    table(read, Some("parts"))
        .into_iter()
        .skip(1)
        .map(|row| (row[0].clone(), row[4].clone()))
        .collect()
}

fn lines_of(inlines: &[Inline]) -> String {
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
    lines.join(" / ")
}

fn walk(blocks: &[Block], level: usize, out: &mut Vec<String>) {
    for b in blocks {
        let pad = "  ".repeat(level);
        match b {
            Block::Paragraph { inlines, .. } => out.push(format!("{pad}P {}", lines_of(inlines))),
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
            Block::Heading { inlines, .. } => out.push(format!("{pad}H {}", plain_text(inlines))),
            _ => out.push(format!("{pad}?")),
        }
    }
}

/// The body as an outline: `P a / b` for a paragraph, `Q` or `Q <cite>` for a quote, `M
/// <asset>` for a picture, `T <role>` for a table, `H` for a heading; two spaces of indent per
/// quote level.
fn outline(read: &MailRead) -> Vec<String> {
    let mut out = Vec::new();
    walk(body(read), 0, &mut out);
    out
}

/// The whole document as JSON, to find an asset id or a note wherever the model keeps it.
fn json(read: &MailRead) -> String {
    serde_json::to_string(&read.outcome.document).expect("the document serializes")
}

/// The body blocks as JSON, in order.
fn body_json(read: &MailRead) -> String {
    serde_json::to_string(body(read)).expect("the body serializes")
}

/// The cite the mail with Message-ID `id` gets: `mail/<key>`.
fn cite_of(id: &str) -> String {
    let normalized = mailstore::normalize_id(id).expect("a usable id");
    format!("mail/{}", mailstore::id_key(&normalized).as_str())
}

/// A PNG of `w` by `h` with an empty IDAT: enough for the picture checks.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0]);
    v.extend([0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    v
}

/// Base64 (RFC 4648) in lines of 76 characters, as mail is sent.
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    let mut lines = String::new();
    for (i, c) in out.chars().enumerate() {
        if i > 0 && i % 76 == 0 {
            lines.push('\n');
        }
        lines.push(c);
    }
    lines
}

/// The shape of CPython's `msg_15.txt`: a `multipart/alternative` whose text part is Latin-1
/// in quoted-printable, with an HTML version in Latin-1 that holds a table.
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
Ort: K=F6ln, Wetter: sch=F6n
--ALT
Content-Type: text/html; charset=\"iso-8859-1\"
Content-Transfer-Encoding: quoted-printable

<html><body><p>Gr=FC=DFe aus K=F6ln,</p>
<table><tr><th>Ort</th><th>Wetter</th></tr>
<tr><td>K=F6ln</td><td>sch=F6n</td></tr></table></body></html>
--ALT--
",
    )
}

#[test]
fn alternative_prefers_html() {
    let r = read(&msg_15());
    assert_eq!(
        table(&r, None),
        vec![
            vec!["Ort".to_string(), "Wetter".to_string()],
            vec!["Köln".to_string(), "schön".to_string()],
        ],
        "the table of the HTML version survives as a table: {:?}",
        outline(&r)
    );
    assert_eq!(
        outline(&r),
        vec!["T headers", "P Grüße aus Köln,", "T ", "T parts"],
        "only the HTML version is shown"
    );
    // The text version is listed, the HTML version read is not (ruling 113).
    assert_eq!(
        listed(&r),
        vec![("1".to_string(), "text version".to_string())]
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    // The text version is never derived, not even with a reader for every part.
    let all = read_all_readers(&msg_15());
    assert!(all.derived.is_empty(), "{:?}", all.derived);
    assert!(facts(&all).attachments.is_empty());
}

/// `alternative(text, related(html, picture))`: the HTML names the picture by `cid:`.
fn related(picture_type: &str, picture: &[u8], name: &str) -> Vec<u8> {
    crlf(&format!(
        "From: a@example.com
Subject: Related
Content-Type: multipart/alternative; boundary=\"A\"

--A
Content-Type: text/plain

Before. After.
--A
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html; charset=utf-8

<p>Before.</p><img src=\"cid:pic@example.com\" alt=\"Chart\"><p>After.</p>
--R
Content-Type: {picture_type}; name=\"{name}\"
Content-Disposition: inline; filename=\"{name}\"
Content-ID: <pic@example.com>
Content-Transfer-Encoding: base64

{}
--R--
--A--
",
        base64(picture)
    ))
}

#[test]
fn cid_picture_is_placed() {
    let picture = png(40, 30);
    let mail = related("image/png", &picture, "chart.png");
    let r = read_full(
        &mail,
        &MessageContext::alone(SourceFormat::Eml),
        true,
        &Budget::new(Limits::default()),
    );
    let assets = &r.outcome.document.assets;
    assert_eq!(assets.len(), 1, "{assets:?}");
    let id = &assets[0].id;
    assert!(id.starts_with("p2-1-"), "the HTML part's prefix: {id}");
    assert!(assets[0].needs_vision);
    // In place: between the text before and after the picture.
    let blocks = body_json(&r);
    let at = |needle: &str| {
        blocks
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} in {blocks}"))
    };
    assert!(at("Before.") < at(id.as_str()) && at(id.as_str()) < at("After."));
    // Placed once: not again by part order after the text version.
    assert!(!blocks.contains("mail-2-2"), "{blocks}");
    assert_eq!(r.outcome.blobs.len(), 1);
    assert_eq!(r.outcome.blobs[0].bytes, picture);
    // The used part is not listed again, and it is no attachment.
    assert_eq!(
        listed(&r),
        vec![("1".to_string(), "text version".to_string())]
    );
    assert!(facts(&r).attachments.is_empty());
    assert!(
        !r.outcome
            .document
            .facets
            .links
            .iter()
            .any(|l| l.kind == "has_attachment")
    );
    assert!(read_all_readers(&mail).derived.is_empty());
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

/// A picture the HTML reader does not take (a type it does not know) stays a picture for
/// vision, placed by the mail as before, with the uncertain note (Wave A).
#[test]
fn refused_cid_picture_stays_for_vision() {
    let bytes: Vec<u8> = (0..64u8).map(|b| b.wrapping_mul(37) | 0x80).collect();
    let r = read(&related("image/x-unknown-raw", &bytes, "scan.raw"));
    let ids: Vec<&str> = r
        .outcome
        .document
        .assets
        .iter()
        .map(|a| a.id.as_str())
        .collect();
    assert_eq!(ids, vec!["mail-2-2"], "{:?}", outline(&r));
    assert!(r.outcome.document.assets[0].needs_vision);
    assert!(
        losses(&r)
            .iter()
            .any(|l| l.location == "part/2.2" && l.why == LossReason::Uncertain),
        "{:?}",
        losses(&r)
    );
}

/// When the HTML version has no bytes, the text version is the body, and a picture of the
/// HTML version is placed after it.
#[test]
fn html_without_bytes_leaves_the_text_version() {
    let mail = String::from_utf8(related("image/png", &png(40, 30), "chart.png"))
        .expect("ascii")
        .replace(
            "Content-Type: text/html; charset=utf-8\r\n",
            "Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: x-unknown\r\n",
        );
    let r = read(mail.as_bytes());
    assert_eq!(
        outline(&r),
        vec!["T headers", "P Before. After.", "M mail-2-2", "T parts"]
    );
    assert!(
        listed(&r).contains(&("2.1".to_string(), "html body".to_string())),
        "{:?}",
        listed(&r)
    );
}

#[test]
fn cid_never_resolves_into_a_forward() {
    let fwd_png = png(50, 50);
    let mail = crlf(&format!(
        "From: a@example.com
Subject: Forward
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/html; charset=utf-8

<p>See below.</p><img src=\"cid:fwd@example.org\" alt=\"Inner\">
--M
Content-Type: message/rfc822

From: z@example.org
Subject: Inner
Message-ID: <inner@example.org>
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html

<p>Inner</p><img src=\"cid:fwd@example.org\">
--R
Content-Type: image/png
Content-ID: <fwd@example.org>
Content-Transfer-Encoding: base64

{}
--R--
--M--
",
        base64(&fwd_png)
    ));
    let r = read(&mail);
    assert!(
        r.outcome.document.assets.is_empty(),
        "{:?}",
        r.outcome.document.assets
    );
    assert!(json(&r).contains("part-missing"), "{}", json(&r));
    assert_eq!(listed(&r), vec![("2".to_string(), "forward".to_string())]);
}

/// A forward that comes first and has the same Content-ID as a part of the mail: the mail's
/// own part is found.
#[test]
fn a_shadowed_cid_finds_the_mails_own_part() {
    let fwd_png = png(50, 50);
    let own_png = png(60, 60);
    let mail = crlf(&format!(
        "From: a@example.com
Subject: Same id
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: message/rfc822

From: z@example.org
Subject: Inner
Message-ID: <inner@example.org>
Content-Type: image/png
Content-ID: <same@example.org>
Content-Transfer-Encoding: base64

{}
--M
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html

<p>Mine.</p><img src=\"cid:same@example.org\" alt=\"Mine\">
--R
Content-Type: image/png
Content-ID: <same@example.org>
Content-Transfer-Encoding: base64

{}
--R--
--M--
",
        base64(&fwd_png),
        base64(&own_png)
    ));
    let r = read(&mail);
    let assets = &r.outcome.document.assets;
    assert_eq!(assets.len(), 1, "{assets:?}");
    let own = rezzer_model::text::hex(&<sha2::Sha256 as sha2::Digest>::digest(&own_png));
    assert_eq!(assets[0].sha256, own);
}

/// Two top-level `blockquote type="cite"` quotes, as Apple Mail and Thunderbird write a reply
/// with inline answers: both name the parent.
#[test]
fn html_blockquotes_cite_the_parent() {
    let r = read(&html_reply(
        "<blockquote type=\"cite\"><p>Can you come?</p></blockquote><p>Yes.</p>\
         <blockquote type=\"cite\"><p>And the slides?</p></blockquote><p>I will.</p>",
    ));
    let cite = cite_of("<p1@example.com>");
    assert_eq!(
        outline(&r),
        vec![
            "T headers".to_string(),
            format!("Q {cite}"),
            "  P Can you come?".to_string(),
            "P Yes.".to_string(),
            format!("Q {cite}"),
            "  P And the slides?".to_string(),
            "P I will.".to_string(),
        ]
    );
}

/// Apple Mail nests the quotes of older mails inside the quote of the parent: only the
/// outermost one names the parent, an inner one quotes a mail further back.
#[test]
fn only_the_outermost_cite_quote_names_the_parent() {
    let r = read(&html_reply(
        "<p>Fine.</p><blockquote type=\"cite\"><p>Shall we?</p>\
         <blockquote type=\"cite\"><p>First idea.</p></blockquote></blockquote>",
    ));
    let cite = cite_of("<p1@example.com>");
    assert_eq!(
        outline(&r),
        vec![
            "T headers".to_string(),
            "P Fine.".to_string(),
            format!("Q {cite}"),
            "  P Shall we?".to_string(),
            "  Q".to_string(),
            "    P First idea.".to_string(),
        ]
    );
}

/// Apple Mail puts a forwarded mail in a `type="cite"` quote after its forward marker line:
/// that quote is the forwarded mail, not the parent, and names nothing.
#[test]
fn a_cite_quote_after_a_forward_marker_names_no_parent() {
    let r = read(&html_reply(
        "<div>See below.</div><div><br><div>Begin forwarded message:</div><br>\
         <blockquote type=\"cite\"><div>From: Cy</div><div>Old news.</div></blockquote></div>",
    ));
    let out = outline(&r);
    assert!(out.iter().any(|l| l == "Q"), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("mail/")), "{out:?}");
}

/// A reply in HTML with In-Reply-To `<p1@example.com>`.
fn html_reply(html: &str) -> Vec<u8> {
    crlf(&format!(
        "From: Bo Example <bo@example.net>
To: ann@example.com
Subject: Re: Plan
Message-ID: <r1@example.net>
In-Reply-To: <p1@example.com>
Content-Type: text/html; charset=utf-8

<html><body>{html}</body></html>
"
    ))
}

/// A blockquote that is not a mail quote (no `type="cite"`) names no parent: a wrong cite is
/// worse than none.
#[test]
fn plain_html_blockquote_names_no_parent() {
    let r = read(&html_reply(
        "<p>As the poet said:</p><blockquote><p>Less is more.</p></blockquote>",
    ));
    assert_eq!(
        outline(&r),
        vec!["T headers", "P As the poet said:", "Q", "  P Less is more."]
    );
}

/// Outlook writes its body into layout tables: they read as paragraphs, not as a table.
#[test]
fn outlook_table_mail_reads_as_paragraphs() {
    let mail = crlf(
        "From: Cy Example <cy@example.org>
Subject: Report
Content-Type: text/html; charset=\"us-ascii\"

<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"><head>
<meta name=Generator content=\"Microsoft Word 15 (filtered medium)\"></head>
<body lang=EN-US><div class=WordSection1>
<table class=MsoNormalTable border=0 cellspacing=0 cellpadding=0 width=\"100%\" style='width:100.0%'>
<tr><td style='padding:0cm 0cm 0cm 0cm'>
<p class=MsoNormal>Hello Bo,<o:p></o:p></p>
<p class=MsoNormal>the report is attached.<o:p></o:p></p>
</td></tr></table>
</div></body></html>
",
    );
    let r = read(&mail);
    let out = outline(&r);
    assert!(
        !out.iter().any(|l| l == "T "),
        "no table besides the header table: {out:?}"
    );
    assert!(out.contains(&"P Hello Bo,".to_string()), "{out:?}");
    assert!(
        out.contains(&"P the report is attached.".to_string()),
        "{out:?}"
    );
}

#[test]
fn html_only_mail_is_complete() {
    let mail = crlf(
        "From: a@example.com
Subject: Only HTML
Content-Type: text/html; charset=utf-8

<p>Hello <b>there</b>.</p><ul><li>one</li><li>two</li></ul>
",
    );
    let r = read(&mail);
    assert_eq!(outline(&r)[..2], ["T headers", "P Hello there."]);
    assert!(
        body(&r).iter().any(|b| matches!(b, Block::List { .. })),
        "the list survives: {:?}",
        outline(&r)
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    assert!(
        losses(&r).iter().all(|l| l.severity < Severity::Warning),
        "{:?}",
        losses(&r)
    );
    // The HTML read is the body: it is not listed (ruling 113), so there is no parts table.
    assert!(listed(&r).is_empty(), "{:?}", listed(&r));
    assert!(read_all_readers(&mail).derived.is_empty());
}

/// A text part and an HTML part in a `multipart/mixed` are two pieces of content: both are
/// read, in part order.
#[test]
fn html_beside_text_is_read_in_order() {
    let mail = crlf(
        "From: a@example.com
Subject: Two parts
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/plain

See the table below.
--M
Content-Type: text/html

<table><tr><th>A</th></tr><tr><td>1</td></tr></table>
--M--
",
    );
    let r = read(&mail);
    assert_eq!(
        outline(&r),
        vec!["T headers", "P See the table below.", "T "]
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

#[test]
fn no_html_loss_left() {
    let mixed = crlf(
        "From: a@example.com
Subject: Two parts
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/plain

Text.
--M
Content-Type: text/html

<p>Html.</p>
--M--
",
    );
    for mail in [
        msg_15(),
        related("image/png", &png(40, 30), "chart.png"),
        html_reply("<p>Hi</p>"),
        mixed,
    ] {
        let r = read(&mail);
        for l in losses(&r) {
            assert!(
                !l.what.contains("HTML reader is not in this build")
                    && l.why != LossReason::NotImplemented
                    && l.location != "body/html",
                "{l:?}"
            );
        }
    }
}

/// HTML losses are located at the part: `body/<part id>`.
#[test]
fn html_losses_name_their_part() {
    let r = read(&crlf(
        "From: a@example.com
Subject: Script
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: text/plain

Text.
--M
Content-Type: text/html

<p>Html.</p><script>alert(1)</script><img src=\"cid:none@example.com\">
--M--
",
    ));
    let at: Vec<&str> = losses(&r)
        .iter()
        .filter(|l| l.location.starts_with("body/"))
        .map(|l| l.location.as_str())
        .collect();
    // The prefix `body/<part id>` and `": "`, then the HTML reader's place.
    assert!(at.contains(&"body/2: body"), "{at:?}");
    assert!(at.iter().all(|l| l.starts_with("body/2: ")), "{at:?}");
}

#[test]
fn subjectless_html_mail_takes_its_title_from_the_body() {
    let r = read(&crlf(
        "From: a@example.com
Content-Type: text/html; charset=utf-8

<p><b>Quarterly</b> numbers are in.</p>
",
    ));
    assert_eq!(
        r.outcome.document.properties.title.as_deref(),
        Some("Quarterly numbers are in.")
    );
}

/// An HTML part labelled US-ASCII that holds UTF-8 is read as UTF-8, as a text part is: the
/// label is a default senders write over 8-bit text.
#[test]
fn ascii_label_over_utf8_html_reads_utf8() {
    let r = read(&crlf(
        "From: a@example.com
Subject: Gruss
Content-Type: text/html; charset=us-ascii
Content-Transfer-Encoding: 8bit

<p>Grüße</p>
",
    ));
    assert_eq!(outline(&r), vec!["T headers", "P Grüße"]);
}

/// An HTML body of `n` paragraphs.
fn long_html(n: usize) -> Vec<u8> {
    let mut html = String::new();
    for i in 0..n {
        html.push_str(&format!("<p>Paragraph {i}.</p>\n"));
    }
    crlf(&format!(
        "From: a@example.com
Subject: Long
Content-Type: text/html; charset=utf-8

{html}"
    ))
}

/// The HTML body is read under the mail's budget: its elements count, and a small element
/// limit cuts it with a loss, so the read is partial.
#[test]
fn html_body_shares_the_mail_budget() {
    let mail = long_html(200);
    let whole = Budget::new(Limits::default());
    let r = read_full(
        &mail,
        &MessageContext::alone(SourceFormat::Eml),
        false,
        &whole,
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    let used = whole.elements();
    assert!(used >= 200, "{used} elements for 200 paragraphs");
    let small = Budget::new(Limits {
        max_elements: used / 2,
        ..Limits::default()
    });
    let cut = read_full(
        &mail,
        &MessageContext::alone(SourceFormat::Eml),
        false,
        &small,
    );
    assert_eq!(cut.outcome.completeness, Completeness::Partial);
    assert!(
        losses(&cut)
            .iter()
            .any(|l| l.location.starts_with("body/1") && l.why == LossReason::Limit),
        "{:?}",
        losses(&cut)
    );
    assert!(outline(&cut).len() < outline(&r).len());
}

/// The MIME and HTML work steps of one read, when the build counts them.
fn steps(mail: &[u8]) -> Option<u64> {
    let before = mimeparts::work_steps()? + rezzer_html::work_steps()?;
    let _ = read(mail);
    Some(mimeparts::work_steps()? + rezzer_html::work_steps()? - before)
}

/// A mail whose HTML names `n` pictures by `cid:`: the mail's own parts, a forward's parts,
/// and Content-IDs both have (the forward comes first, so each lookup finds its part first).
fn many_cids(n: usize) -> Vec<u8> {
    let mut html = String::new();
    for i in 0..n {
        // Every tenth a part of the mail itself; every tenth plus five a Content-ID that a
        // forward's part has first and the mail's own part too (the shadow path); the rest a
        // forward's part only.
        let id = match i % 10 {
            0 => "own",
            5 => "both",
            _ => "fwd",
        };
        html.push_str(&format!(
            "<p>Row {i}</p><img src=\"cid:{id}{i}@example.org\" alt=\"{i}\">\n"
        ));
    }
    let mut fwd = String::new();
    let mut own = String::new();
    let picture = base64(&png(40, 30));
    for i in 0..n {
        fwd.push_str(&format!(
            "--F\nContent-Type: image/png\nContent-ID: <fwd{i}@example.org>\n\
             Content-Transfer-Encoding: base64\n\n{picture}\n"
        ));
        if i % 10 == 5 {
            fwd.push_str(&format!(
                "--F\nContent-Type: image/png\nContent-ID: <both{i}@example.org>\n\
                 Content-Transfer-Encoding: base64\n\n{picture}\n"
            ));
            own.push_str(&format!(
                "--R\nContent-Type: image/png\nContent-ID: <both{i}@example.org>\n\
                 Content-Transfer-Encoding: base64\n\n{picture}\n"
            ));
        }
        if i % 10 == 0 {
            own.push_str(&format!(
                "--R\nContent-Type: image/png\nContent-ID: <own{i}@example.org>\n\
                 Content-Transfer-Encoding: base64\n\n{picture}\n"
            ));
        }
    }
    crlf(&format!(
        "From: a@example.com
Subject: Many
Content-Type: multipart/mixed; boundary=\"M\"

--M
Content-Type: message/rfc822

From: z@example.org
Subject: Inner
Content-Type: multipart/mixed; boundary=\"F\"

{fwd}--F--
--M
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html

{html}
{own}--R--
--M--
"
    ))
}

/// The work of an HTML body grows with the mail, not with references times parts: two sizes,
/// ten times apart, take at most a fixed number of steps per byte each.
#[test]
fn html_work_is_linear() {
    let small = many_cids(100);
    let large = many_cids(1_000);
    let (Some(s), Some(l)) = (steps(&small), steps(&large)) else {
        return;
    };
    let per_byte = |steps: u64, mail: &[u8]| steps as f64 / mail.len() as f64;
    let (ps, pl) = (per_byte(s, &small), per_byte(l, &large));
    // Measured 2026-12-16: 4.6 steps per byte at both sizes.
    assert!(
        pl <= ps * 1.2,
        "{s} steps for {} bytes, {l} for {}",
        small.len(),
        large.len()
    );
    assert!(pl < 10.0, "{l} steps for {} bytes", large.len());
}

/// The mail's loss about names dropped inside unopened multiparts says a reference to one of
/// them reads as a missing part: an HTML `cid:` reference to a dropped name does, and one to a
/// kept name says that its part is nested too deep (ruling 439).
#[test]
fn a_cid_to_a_dropped_inner_name_reads_as_missing() {
    let cap = mimeparts::Caps::default().max_parts;
    let depth = rezzer_read_mail::MAIL_MIME_DEPTH as usize + 2;
    let mut inner = String::new();
    for l in 1..=depth {
        inner.push_str(&format!(
            "Content-Type: multipart/related; boundary=\"b{l}\"\n\n--b{l}\n"
        ));
    }
    let names = (0..=cap)
        .map(|k| format!("Content-Type: image/png\nContent-ID: <i{k}@x>\n\nx\n"))
        .collect::<Vec<_>>()
        .join(&format!("--b{depth}\n"));
    inner.push_str(&names);
    for l in (1..=depth).rev() {
        inner.push_str(&format!("--b{l}--\n"));
    }
    let mail = crlf(&format!(
        "From: a@example.com
Subject: Deep
Content-Type: multipart/related; boundary=\"TOP\"

--TOP
Content-Type: text/html

<p>T</p><img src=\"cid:i0@x\" alt=\"kept\"><img src=\"cid:i{cap}@x\" alt=\"dropped\">
--TOP
{inner}--TOP--
"
    ));
    let r = read(&mail);
    assert!(
        losses(&r)
            .iter()
            .any(|l| l.location == "parts" && l.what.contains("1 more names were not kept")),
        "{:?}",
        losses(&r)
    );
    let notes = &r
        .outcome
        .document
        .facets
        .page
        .as_ref()
        .expect("page facts")
        .pictures;
    let kind_of = |target: &str| {
        notes
            .iter()
            .find(|n| n.target == target)
            .map(|n| n.kind.as_str())
    };
    assert_eq!(
        kind_of(&format!("cid:i{cap}@x")),
        Some("part-missing"),
        "the dropped name reads as missing: {notes:?}"
    );
    assert_ne!(kind_of("cid:i0@x"), Some("part-missing"), "{notes:?}");
    // The HTML reader's words for a part in a multipart that was not opened.
    assert!(
        losses(&r)
            .iter()
            .any(|l| l.location.starts_with("body/1") && l.what.contains("nested deeper")),
        "the kept name says why it is unread: {:?}",
        losses(&r)
    );
}

// Task 25 fix round 1.

fn markdown(read: &MailRead) -> String {
    rezzer_render::render(
        &read.outcome.document,
        read.outcome.completeness,
        &rezzer_render::RenderOptions::default(),
    )
}

/// A `file:` Content-Location names a path on the sender's machine: it is no base, so it
/// reaches neither the page facts nor a link (review probe 1). A relative link keeps its text
/// without the link (whole-branch review M-8: it names nothing), and a relative picture still
/// finds its part by that location.
#[test]
fn a_file_content_location_reaches_no_output() {
    let mail = crlf(&format!(
        "From: a@example.com
Subject: Local
Message-ID: <p1@example.org>
Content-Type: multipart/related; boundary=\"R\"

--R
Content-Type: text/html; charset=utf-8
Content-Location: file:///Users/secret/Desktop/draft.html

<p>Hi <a href=\"notes.html\">notes</a></p><img src=\"pic.png\" alt=\"x\">
--R
Content-Type: image/png
Content-Location: file:///Users/secret/Desktop/pic.png
Content-Transfer-Encoding: base64

{}
--R--
",
        base64(&png(40, 30))
    ));
    let r = read(&mail);
    let (md, doc) = (markdown(&r), json(&r));
    assert!(
        !md.contains("file:") && !md.contains("/Users/secret"),
        "{md}"
    );
    assert!(
        !doc.contains("file:") && !doc.contains("/Users/secret"),
        "{doc}"
    );
    assert!(md.contains("Hi notes"), "the link text stays: {md}");
    assert!(!md.contains("](notes.html)"), "no dead link: {md}");
    let ids: Vec<&str> = r
        .outcome
        .document
        .assets
        .iter()
        .map(|a| a.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["p1-pic1"],
        "the picture is still found by its location"
    );
}

/// A web Content-Location is the base, as before.
#[test]
fn a_web_content_location_is_the_base() {
    let r = read(&crlf(
        "From: a@example.com
Subject: Web
Content-Type: text/html; charset=utf-8
Content-Location: https://example.org/a/page.html

<p>Hi <a href=\"notes.html\">notes</a></p>
",
    ));
    assert!(
        json(&r).contains("https://example.org/a/notes.html"),
        "{}",
        json(&r)
    );
}

/// `alternative(mixed(text, text), html)`: the text branch is one version (review probe 3).
#[test]
fn alternative_with_a_multipart_text_branch_shows_one_version() {
    let r = read(&crlf(
        "From: a@example.com
Subject: P3
Content-Type: multipart/alternative; boundary=A

--A
Content-Type: multipart/mixed; boundary=T

--T
Content-Type: text/plain

Plain version words.
--T
Content-Type: text/plain

Plain tail.
--T--
--A
Content-Type: text/html

<p>Html version words.</p>
--A--
",
    ));
    assert_eq!(
        outline(&r),
        vec!["T headers", "P Html version words.", "T parts"]
    );
    assert_eq!(
        listed(&r),
        vec![
            ("1.1".to_string(), "text version".to_string()),
            ("1.2".to_string(), "text version".to_string()),
        ]
    );
}

/// `alternative(text, html, html)`: the last version is shown (RFC 2046 section 5.1.4), the
/// others are listed (review probe 4).
#[test]
fn two_html_branches_show_the_last() {
    let mail = crlf(
        "From: a@example.com
Subject: P6
Content-Type: multipart/alternative; boundary=A

--A
Content-Type: text/plain

Plain.
--A
Content-Type: text/html

<p>Html one.</p>
--A
Content-Type: text/html

<p>Html two.</p>
--A--
",
    );
    let r = read(&mail);
    assert_eq!(outline(&r), vec!["T headers", "P Html two.", "T parts"]);
    assert_eq!(
        listed(&r),
        vec![
            ("1".to_string(), "text version".to_string()),
            ("2".to_string(), "html version".to_string()),
        ]
    );
    assert!(read_all_readers(&mail).derived.is_empty());
}

/// Two HTML parts: the counts of both are summed; the title and meta of the second, which the
/// document does not keep, are named (review probe 2).
#[test]
fn later_html_parts_add_their_counts_and_name_what_is_dropped() {
    let r = read(&crlf(
        "From: a@example.com
Subject: P2
Content-Type: multipart/mixed; boundary=M

--M
Content-Type: text/html

<html><head><title>First</title></head><body><p>One.</p>\
<img src=\"https://t.example.com/a.gif\" width=1 height=1></body></html>
--M
Content-Type: text/html

<html><head><title>Second</title><meta name=author content=Zed></head><body><p>Two.</p>\
<img src=\"https://t.example.com/p.gif\" width=1 height=1><script>x()</script></body></html>
--M--
",
    ));
    let page = r.outcome.document.facets.page.as_ref().expect("page facts");
    assert_eq!(page.title.as_deref(), Some("First"));
    assert_eq!(page.counts.tracking_pixels, 2);
    assert_eq!(page.counts.scripts, 1);
    let dropped: Vec<&Loss> = losses(&r)
        .iter()
        .filter(|l| l.location == "body/2" && l.what.contains("not kept"))
        .collect();
    assert_eq!(dropped.len(), 1, "{:?}", losses(&r));
    assert!(dropped[0].what.contains("title"), "{}", dropped[0].what);
    assert!(dropped[0].what.contains("meta"), "{}", dropped[0].what);
}

/// Structured data of a later HTML part: its entities graph goes with its entities, both
/// named as not kept; the graph never stays without the entities it indexes.
#[test]
fn a_later_parts_entities_graph_goes_with_its_entities() {
    let ld = "<script type=\"application/ld+json\">{\"@context\":\"https://schema.org\",\
              \"@type\":\"Person\",\"name\":\"Zed\",\"knows\":{\"@type\":\"Person\",\
              \"name\":\"Ann\"}}</script>";
    let r = read(&crlf(&format!(
        "From: a@example.com
Subject: LD
Content-Type: multipart/mixed; boundary=M

--M
Content-Type: text/html

<p>One.</p>
--M
Content-Type: text/html

<html><head>{ld}</head><body><p>Two.</p></body></html>
--M--
"
    )));
    let doc = &r.outcome.document;
    let page = doc.facets.page.as_ref().expect("page facts");
    assert!(page.entities.is_empty());
    assert!(
        doc.facets.graphs.iter().all(|g| g.id != "entities"),
        "{:?}",
        doc.facets.graphs
    );
    assert!(
        losses(&r)
            .iter()
            .any(|l| l.location == "body/2" && l.what.contains("structured data")),
        "{:?}",
        losses(&r)
    );
}

/// A plain-text body names its picture by `[cid:...]`, the picture is in the
/// `multipart/related`: it is written for vision and placed after the text with a note
/// (ruling 127(b), review probe 10).
#[test]
fn text_body_cid_picture_is_listed_for_vision() {
    let mail = crlf(&format!(
        "From: a@example.com
Subject: P11
Content-Type: multipart/related; boundary=R

--R
Content-Type: text/plain

See [cid:pic@example.org] here.
--R
Content-Type: image/png
Content-ID: <pic@example.org>
Content-Transfer-Encoding: base64

{}
--R--
",
        base64(&png(40, 30))
    ));
    let r = read_full(
        &mail,
        &MessageContext::alone(SourceFormat::Eml),
        true,
        &Budget::new(Limits::default()),
    );
    assert_eq!(
        outline(&r),
        vec![
            "T headers",
            "P See [cid:pic@example.org] here.",
            "M mail-2",
            "T parts"
        ]
    );
    let assets = &r.outcome.document.assets;
    assert_eq!(assets.len(), 1);
    assert!(assets[0].needs_vision);
    assert_eq!(r.outcome.blobs.len(), 1);
    assert_eq!(listed(&r), vec![("2".to_string(), "inline".to_string())]);
    assert!(read_all_readers(&mail).derived.is_empty());
    assert!(
        losses(&r).iter().any(|l| l.location == "part/2"
            && l.what.contains("[cid:pic@example.org]")
            && l.what.contains("after the text")),
        "{:?}",
        losses(&r)
    );
}

/// A part the HTML names only as a frame is not read in place (frames are listed, never
/// loaded), so it keeps its row and is read as a document of its own (review M-1, probe 6).
#[test]
fn a_framed_part_is_still_listed_and_derived() {
    let mail = crlf(
        "From: a@example.com
Subject: P4
Content-Type: multipart/related; boundary=R

--R
Content-Type: text/html

<p>Top.</p><iframe src=\"cid:inner@example.org\"></iframe>
--R
Content-Type: text/html
Content-ID: <inner@example.org>

<p>Framed words.</p>
--R--
",
    );
    let r = read_all_readers(&mail);
    assert!(
        listed(&r).iter().any(|(id, _)| id == "2"),
        "{:?}",
        listed(&r)
    );
    assert_eq!(
        r.derived
            .iter()
            .map(|d| d.part.as_str())
            .collect::<Vec<_>>(),
        vec!["2"]
    );
}

/// A text version that is not shown still names its picture: the picture gets its note
/// (re-review N-3).
#[test]
fn a_hidden_text_version_names_its_cid_picture() {
    let r = read(&crlf(&format!(
        "From: a@example.com
Subject: N3
Content-Type: multipart/mixed; boundary=M

--M
Content-Type: multipart/alternative; boundary=A

--A
Content-Type: text/plain

See [cid:pic@example.org] here.
--A
Content-Type: text/html

<p>Html words.</p>
--A--
--M
Content-Type: multipart/related; boundary=R

--R
Content-Type: text/plain

Related words.
--R
Content-Type: image/png
Content-ID: <pic@example.org>
Content-Transfer-Encoding: base64

{}
--R--
--M--
",
        base64(&png(40, 30))
    )));
    assert_eq!(
        listed(&r)
            .iter()
            .filter(|(_, k)| k == "text version")
            .count(),
        1,
        "{:?}",
        listed(&r)
    );
    assert!(
        losses(&r)
            .iter()
            .any(|l| l.location == "part/2.2" && l.what.contains("[cid:pic@example.org]")),
        "{:?}",
        losses(&r)
    );
}

/// More `[cid:...]` references than the cap: one Info loss says so; a picture named only past
/// the cap is placed without its note, one named before it keeps its note (re-review N-2).
#[test]
fn cid_references_past_the_cap_are_named() {
    const CAP: usize = 256;
    let mut text = String::new();
    for i in 0..CAP {
        text.push_str(&format!("[cid:n{i}@x] "));
    }
    text.push_str("[cid:late@x]\n");
    let picture = base64(&png(4, 3));
    let r = read(&crlf(&format!(
        "From: a@example.com
Subject: N2
Content-Type: multipart/related; boundary=R

--R
Content-Type: text/plain

{text}
--R
Content-Type: image/png
Content-ID: <n0@x>
Content-Transfer-Encoding: base64

{picture}
--R
Content-Type: image/png
Content-ID: <late@x>
Content-Transfer-Encoding: base64

{picture}
--R--
"
    )));
    let at = |location: &str| {
        losses(&r)
            .iter()
            .filter(|l| l.location == location)
            .map(|l| l.what.clone())
            .collect::<Vec<_>>()
    };
    assert!(
        at("body")
            .iter()
            .any(|w| w.contains(&format!("more than {CAP} parts by [cid:...]"))),
        "{:?}",
        losses(&r)
    );
    assert!(at("part/2").iter().any(|w| w.contains("[cid:n0@x]")));
    assert!(at("part/3").iter().all(|w| !w.contains("[cid:")));
    assert_eq!(r.outcome.document.assets.len(), 2);
}

/// Whole-branch review I-3: an enriched version is a version of the body, but never the one
/// shown in place of a cut HTML version: the plain text version is shown, the enriched one
/// stays a listed version.
#[test]
fn a_cut_html_version_falls_back_to_plain_text_not_to_enriched() {
    let mut html = String::new();
    for i in 0..200 {
        html.push_str(&format!("<p>Paragraph {i}.</p>\n"));
    }
    let mail = crlf(&format!(
        "From: a@example.com
Subject: Long
Message-ID: <rich@example.com>
MIME-Version: 1.0
Content-Type: multipart/alternative; boundary=\"B\"

--B
Content-Type: text/plain; charset=utf-8

Plain version.
--B
Content-Type: text/enriched; charset=utf-8

<bold>Enriched</bold> version.
--B
Content-Type: text/html; charset=utf-8

{html}
--B--
"
    ));
    // The markup limit cuts the HTML before it is parsed: the cut spends no elements.
    let small = Budget::new(Limits {
        max_markup_bytes: 1_000,
        ..Limits::default()
    });
    let r = read_full(
        &mail,
        &MessageContext::alone(SourceFormat::Eml),
        false,
        &small,
    );
    assert!(
        losses(&r).iter().any(|l| l
            .what
            .contains("the complete text version in part 1 is shown instead")),
        "{:?}",
        losses(&r)
    );
    let text = body_json(&r);
    assert!(text.contains("Plain version."), "{text}");
    assert!(!text.contains("Enriched"), "{text}");
    assert!(
        listed(&r).contains(&("2".to_string(), "text version".to_string())),
        "{:?}",
        listed(&r)
    );
}

/// An HTML reply with In-Reply-To `<q1@example.com>` and the HTML body `html`.
fn outlook_reply(html: &str) -> Vec<u8> {
    crlf(&format!(
        "From: Olaf <olaf@example.com>
To: me@example.org
Subject: RE: question
Message-ID: <ol1@example.com>
In-Reply-To: <q1@example.com>
MIME-Version: 1.0
Content-Type: text/html; charset=utf-8

{html}"
    ))
}

/// The cite of a quote of `read`: `mail/<key of q1@example.com>`.
fn q1_cite() -> String {
    let key = rezzer_read_mail::message_key(
        b"Message-ID: <q1@example.com>\r\nFrom: a@example.com\r\n\r\nx\r\n",
        "m",
        SourceFormat::Eml,
    )
    .unwrap()
    .key;
    format!("mail/{key}")
}

/// Whole-branch review I-4: Outlook's HTML reply. The header block (From, Sent, To, Subject in
/// one paragraph, as Outlook writes it in a bordered `div`) starts a paragraph; everything
/// after it is the quoted history, one quote that names the mail replied to.
#[test]
fn an_outlook_html_reply_marks_its_history_as_a_quote() {
    let r = read(&outlook_reply(
        "<html><body><p>My answer.</p>\
         <div style=\"border:none;border-top:solid #E1E1E1 1.0pt\"><p class=\"MsoNormal\">\
         <b>From:</b> Somebody &lt;s@example.com&gt;<br><b>Sent:</b> Monday, November 20, \
         2023 9:00 AM<br><b>To:</b> Olaf &lt;olaf@example.com&gt;<br><b>Subject:</b> \
         question</p></div><p>Earlier text.</p><p>More earlier text.</p></body></html>",
    ));
    let cite = q1_cite();
    assert_eq!(
        outline(&r),
        [
            "T headers".to_string(),
            "P My answer.".to_string(),
            "P From: Somebody <s@example.com> / Sent: Monday, November 20, 2023 9:00 AM / \
             To: Olaf <olaf@example.com> / Subject: question"
                .to_string(),
            format!("Q {cite}"),
            "  P Earlier text.".to_string(),
            "  P More earlier text.".to_string(),
        ],
    );
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    // The mail's own words give the title, never the header block.
    assert_eq!(
        r.outcome.document.properties.title.as_deref(),
        Some("RE: question")
    );
}

/// I-4, a German Outlook: Von, Gesendet, An and Betreff, each label in a paragraph of its own.
#[test]
fn a_german_outlook_html_reply_marks_its_history_as_a_quote() {
    let r = read(&outlook_reply(
        "<p>Meine Antwort.</p>\
         <p><b>Von:</b> Jemand &lt;s@example.com&gt;</p><p><b>Gesendet:</b> Montag, 20. \
         November 2023 09:00</p><p><b>An:</b> Olaf</p><p><b>Betreff:</b> Frage</p>\
         <p>Fr\u{fc}herer Text.</p>",
    ));
    let cite = q1_cite();
    assert_eq!(
        outline(&r),
        [
            "T headers".to_string(),
            "P Meine Antwort.".to_string(),
            "P Von: Jemand <s@example.com>".to_string(),
            "P Gesendet: Montag, 20. November 2023 09:00".to_string(),
            "P An: Olaf".to_string(),
            "P Betreff: Frage".to_string(),
            format!("Q {cite}"),
            "  P Fr\u{fc}herer Text.".to_string(),
        ],
    );
}

/// I-4, never a guess: "From:" in a sentence, a From line with only one more label, and a
/// header block that runs on into the text of its own paragraph (the evidence ends inside a
/// paragraph) all stay plain text.
#[test]
fn weak_outlook_evidence_in_html_stays_plain() {
    for html in [
        "<p>Hello,</p><p>From: what I heard, the plan holds.</p><p>To: be sure, ask Anne.</p>\
         <p>Best, Olaf</p>",
        "<p>Hello,</p><p><b>From:</b> Somebody<br><b>To:</b> Olaf</p><p>Text.</p>",
        "<p>See below. From: Somebody<br>Sent: Monday<br>Subject: q</p><p>Text.</p>",
        "<p>Answer.</p><p><b>From:</b> Somebody<br><b>Sent:</b> Monday<br><b>Subject:</b> \
         q<br>Earlier text in the same paragraph.</p><p>More.</p>",
    ] {
        let r = read(&outlook_reply(html));
        assert!(
            outline(&r).iter().all(|l| !l.starts_with('Q')),
            "{html}: {:?}",
            outline(&r)
        );
    }
}

/// I-4: an Outlook header under a forward marker line is the forwarded mail's: its history is
/// a quote, which names no parent, as in a text body.
#[test]
fn an_outlook_header_under_a_forward_marker_names_no_parent() {
    let r = read(&outlook_reply(
        "<p>See below.</p><p>---------- Forwarded message ---------</p>\
         <p><b>From:</b> Somebody<br><b>Sent:</b> Monday<br><b>Subject:</b> q</p>\
         <p>Forwarded text.</p>",
    ));
    let outline = outline(&r);
    assert!(outline.contains(&"Q".to_string()), "{outline:?}");
    assert!(
        outline.contains(&"  P Forwarded text.".to_string()),
        "{outline:?}"
    );
}

/// An HTML-only mail with the body `html`.
fn html_only(html: &str) -> Vec<u8> {
    crlf(&format!(
        "From: a@example.com
To: b@example.com
Subject: Page
Message-ID: <page@example.com>
MIME-Version: 1.0
Content-Type: text/html; charset=utf-8

{html}"
    ))
}

/// Whole-branch review M-6: the `lang` of the HTML body is the mail's language; without one
/// there is none.
#[test]
fn the_html_lang_is_the_mail_language() {
    let r = read(&html_only(
        "<html lang=\"de\"><body><p>Guten Tag.</p></body></html>",
    ));
    assert_eq!(
        r.outcome.document.properties.language.as_deref(),
        Some("de")
    );
    let r = read(&html_only("<html><body><p>Hello.</p></body></html>"));
    assert_eq!(r.outcome.document.properties.language, None);
}

/// M-6, "when the mail gives none": the mail's own Content-Language wins over the HTML lang.
#[test]
fn the_mail_content_language_wins_over_the_html_lang() {
    let mail = crlf(
        "From: a@example.com
To: b@example.com
Subject: Page
Message-ID: <lang@example.com>
Content-Language: fr-CA, en
MIME-Version: 1.0
Content-Type: text/html; charset=utf-8

<html lang=\"de\"><body><p>Bonjour.</p></body></html>",
    );
    let r = read(&mail);
    assert_eq!(
        r.outcome.document.properties.language.as_deref(),
        Some("fr-CA")
    );
}

/// Whole-branch review M-8: with no web address, a relative link names nothing; its text is
/// kept without the link, with one Info loss that counts it. In-page, web, `mailto:` and
/// scheme-relative links stay links.
#[test]
fn a_relative_link_without_a_web_base_is_kept_as_text() {
    let r = read(&html_only(
        "<html><body><p><a href=\"other.html\">Other page</a> and \
         <a href=\"#sec\">jump</a> and <a href=\"https://example.com/x\">web</a> and \
         <a href=\"mailto:a@example.com\">mail</a> and <a href=\"//example.org/y\">host</a>.\
         </p><h2 id=\"sec\">Section</h2><p>Text.</p></body></html>",
    ));
    let json = body_json(&r);
    assert!(!json.contains("other.html"), "{json}");
    assert!(json.contains("Other page"), "{json}");
    assert!(json.contains("https://example.com/x"), "{json}");
    assert!(json.contains("mailto:a@example.com"), "{json}");
    assert!(json.contains("//example.org/y"), "{json}");
    let jump = json.find("\"jump\"").expect("the in-page link text");
    assert!(json[..jump].rfind("\"type\":\"link\"").is_some(), "{json}");
    let notes: Vec<&Loss> = losses(&r)
        .iter()
        .filter(|l| {
            l.what
                .contains("relative, and the mail gives no web address")
        })
        .collect();
    assert_eq!(notes.len(), 1, "{:?}", losses(&r));
    assert!(notes[0].what.starts_with("1 links"), "{:?}", notes[0]);
    assert_eq!(notes[0].severity, Severity::Info);
    assert_eq!(r.outcome.completeness, Completeness::Complete);
}

/// M-8, the other way: a web Content-Location resolves the relative link, which stays a link.
#[test]
fn a_relative_link_under_a_web_base_stays_a_link() {
    let mail = crlf(
        "From: a@example.com
To: b@example.com
Subject: Page
Message-ID: <page2@example.com>
MIME-Version: 1.0
Content-Type: text/html; charset=utf-8
Content-Location: https://example.com/news/

<html><body><p><a href=\"other.html\">Other page</a></p></body></html>",
    );
    let r = read(&mail);
    let json = body_json(&r);
    assert!(
        json.contains("https://example.com/news/other.html"),
        "{json}"
    );
    assert!(
        !losses(&r).iter().any(|l| l.what.contains("no web address")),
        "{:?}",
        losses(&r)
    );
}

/// I-4 on Outlook for the desktop's own HTML (Word HTML): `WordSection1`, `MsoNormal`
/// paragraphs, `o:p` marks and `&nbsp;` spacer paragraphs around the bordered header. The
/// header is found and the history after it is one quote.
#[test]
fn an_outlook_desktop_html_reply_marks_its_history_as_a_quote() {
    let r = read(&outlook_reply(
        "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"><body lang=DE>\
         <div class=WordSection1><p class=MsoNormal>My answer.<o:p></o:p></p>\
         <p class=MsoNormal><o:p>&nbsp;</o:p></p>\
         <div style=\"border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0cm 0cm 0cm\">\
         <p class=MsoNormal><b>From:</b> Somebody &lt;s@example.com&gt; <br><b>Sent:</b> \
         Monday, November 20, 2023 9:00 AM<br><b>To:</b> Olaf &lt;olaf@example.com&gt;<br>\
         <b>Subject:</b> question<o:p></o:p></p></div>\
         <p class=MsoNormal><o:p>&nbsp;</o:p></p><p class=MsoNormal>Earlier text.<o:p></o:p>\
         </p></div></body></html>",
    ));
    let outline = outline(&r);
    let header = outline
        .iter()
        .position(|l| l.starts_with("P From: Somebody"))
        .unwrap_or_else(|| panic!("{outline:?}"));
    assert_eq!(
        outline[header + 1],
        format!("Q {}", q1_cite()),
        "{outline:?}"
    );
    assert!(
        outline[header + 2..].contains(&"  P Earlier text.".to_string()),
        "{outline:?}"
    );
    assert_eq!(outline[1], "P My answer.", "{outline:?}");
}
