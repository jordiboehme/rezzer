// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Apple Mail `.emlx` files: the message range only, a bad count line, and the bodies of a
//! partial `.emlx`. Every mail is built in code.

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Bytes, Completeness, Confidence, Detection, FormatId, Loss, LossReason, ReadOptions,
    Reader, Severity, Source, plain_text,
};
use rezzer_read_mail::{MailReader, MessageContext, PartialFiles, SourceFormat, read_message};

fn source(bytes: &[u8], name: &str) -> Source {
    Source {
        path: None,
        name: name.into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format: FormatId::Emlx,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "emlx".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

fn crlf(text: &str) -> Vec<u8> {
    text.lines().collect::<Vec<_>>().join("\r\n").into_bytes()
}

const PLIST_TEXT: &str = "SECRETFLAGKEY";

/// An `.emlx` file: the count line, the message, a plist.
fn emlx(message: &[u8]) -> Vec<u8> {
    let mut file = format!("{}\n", message.len()).into_bytes();
    file.extend_from_slice(message);
    file.extend_from_slice(
        format!(
            "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict><key>{PLIST_TEXT}</key>\
             <integer>8590195713</integer></dict></plist>\n"
        )
        .as_bytes(),
    );
    file
}

const SIMPLE: &str = "From: Barry <barry@example.com>
To: Anne <anne@example.com>
Subject: Plain note
Date: Fri, 20 Apr 2001 19:35:02 -0400
Message-ID: <emlx1@example.com>

Hello from the message.
";

fn read_file(bytes: &[u8], name: &str) -> rezzer_read_mail::MailRead {
    let ctx = MessageContext::alone(SourceFormat::Emlx);
    read_message(
        &source(bytes, name),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    )
}

fn body_text(read: &rezzer_read_mail::MailRead) -> String {
    format!("{:?}", read.outcome.document.body)
}

fn losses_at<'a>(read: &'a rezzer_read_mail::MailRead, location: &str) -> Vec<&'a Loss> {
    read.outcome
        .document
        .losses
        .iter()
        .filter(|l| l.location == location)
        .collect()
}

#[test]
fn emlx_reads_its_message_only() {
    let message = crlf(SIMPLE);
    let file = emlx(&message);
    let r = read_file(&file, "1234.emlx");
    let doc = &r.outcome.document;
    let facts = doc.facets.mail.as_ref().expect("mail facts");
    assert_eq!(facts.source_format, "emlx");
    assert_eq!(doc.properties.title.as_deref(), Some("Plain note"));
    assert!(body_text(&r).contains("Hello from the message."));
    assert_eq!(r.outcome.completeness, Completeness::Complete);
    assert!(doc.losses.is_empty(), "{:?}", doc.losses);
    // The plist is skipped: nothing of it anywhere in the document.
    let all = serde_json::to_string(doc).expect("json");
    assert!(!all.contains(PLIST_TEXT), "the plist leaked");
    assert!(!all.contains("8590195713"), "the plist leaked");
    // The same message read as an eml has the same keys: a flag change in the plist does not
    // change the document.
    let mut other = emlx(&message);
    let n = other.len();
    other[n - 5] = b'x';
    let again = read_file(&other, "1234.emlx");
    assert_eq!(
        again.outcome.document.facets.mail.as_ref().unwrap().key,
        facts.key
    );
}

#[test]
fn bad_count_line_is_a_loss() {
    let message = crlf(SIMPLE);
    // No count line, but the file starts with a header block: read whole, a Damaged Warning.
    let r = read_file(&message, "a.emlx");
    let l = losses_at(&r, "document");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Damaged);
    assert_eq!(l[0].severity, Severity::Warning);
    assert!(l[0].what.contains("count"), "{}", l[0].what);
    assert!(body_text(&r).contains("Hello from the message."));
    assert_ne!(r.outcome.completeness, Completeness::Failed);

    // A count past the end of the file: the file holds no header block (it starts with the
    // digits), so the read fails and says why.
    let mut file = format!("{}\n", message.len() + 100).into_bytes();
    file.extend_from_slice(&message);
    let r = read_file(&file, "a.emlx");
    assert_eq!(r.outcome.completeness, Completeness::Failed);
    let l = losses_at(&r, "document");
    assert!(l.iter().any(|l| l.why == LossReason::Damaged), "{l:?}");

    // A count of garbage in front of nothing like a mail.
    let r = read_file(b"not a count\njust some text\n", "a.emlx");
    assert_eq!(r.outcome.completeness, Completeness::Failed);
}

/// The shape of a partial message: the attachment's part has headers and no body.
fn partial_message() -> Vec<u8> {
    crlf(
        "MIME-Version: 1.0
From: Barry <barry@example.com>
To: Anne <anne@example.com>
Subject: Big picture
Date: Fri, 20 Apr 2001 19:35:02 -0400
Message-ID: <partial1@example.com>
Content-Type: multipart/mixed; boundary=\"BOUNDARY\"

--BOUNDARY
Content-Type: text/plain; charset=\"us-ascii\"
Content-Transfer-Encoding: 7bit

See the picture.

--BOUNDARY
Content-Type: image/gif; name=\"big.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"big.gif\"
X-Apple-Content-Length: 40


--BOUNDARY--
",
    )
}

const MISSING: &str =
    "partial emlx: the attachment bytes Apple Mail keeps in Attachments/<n>/<part>/ are missing";

#[test]
fn partial_part_without_its_file_is_a_loss() {
    let file = emlx(&partial_message());
    let r = read_file(&file, "77.partial.emlx");
    let l = losses_at(&r, "part/2");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].what, MISSING);
    assert_eq!(l[0].severity, Severity::Warning);
    assert!(r.derived.is_empty(), "no bytes, nothing derived");
    assert_ne!(r.outcome.completeness, Completeness::Complete);
}

struct Stub(Result<Vec<u8>, String>, std::sync::Mutex<Vec<String>>);

impl PartialFiles for Stub {
    fn part_bytes(&self, part_id: &str) -> Result<Vec<u8>, String> {
        self.1.lock().unwrap().push(part_id.to_string());
        self.0.clone()
    }
}

fn gif40() -> Vec<u8> {
    let mut b = b"GIF89a".to_vec();
    b.extend((0..34u8).map(|i| i.wrapping_mul(7)));
    b
}

#[test]
fn partial_part_reads_from_the_given_files() {
    let gif = gif40();
    let stub = Stub(Ok(gif.clone()), Default::default());
    let mut ctx = MessageContext::alone(SourceFormat::Emlx);
    ctx.partial = Some(&stub);
    let file = emlx(&partial_message());
    let r = read_message(
        &source(&file, "77.partial.emlx"),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    assert_eq!(*stub.1.lock().unwrap(), ["2"], "only the empty part asked");
    assert!(
        r.outcome.document.losses.is_empty(),
        "{:?}",
        r.outcome.document.losses
    );
    assert_eq!(r.derived.len(), 1);
    assert_eq!(r.derived[0].bytes, gif);
    assert_eq!(r.derived[0].name.as_deref(), Some("big.gif"));
    let table = r
        .outcome
        .document
        .body
        .iter()
        .find_map(|b| match b {
            Block::Table { rows, role, .. } if role.as_deref() == Some("parts") => Some(rows),
            _ => None,
        })
        .expect("parts table");
    let cells: Vec<String> = table[1].iter().map(|c| plain_text(&c.inlines)).collect();
    assert_eq!(cells[0], "2");
    assert_eq!(cells[3], "40");

    // The files fail: the Warning names the part and the reason.
    let stub = Stub(Err("no such file".into()), Default::default());
    let mut ctx = MessageContext::alone(SourceFormat::Emlx);
    ctx.partial = Some(&stub);
    let r = read_message(
        &source(&file, "77.partial.emlx"),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    let l = losses_at(&r, "part/2");
    assert_eq!(l.len(), 1);
    assert!(l[0].what.starts_with(MISSING), "{}", l[0].what);
    assert!(l[0].what.contains("no such file"));
    assert!(r.derived.is_empty());
}

#[test]
fn mail_reader_reads_an_emlx_given_alone() {
    let file = emlx(&crlf(SIMPLE));
    let out = MailReader.read(
        &source(&file, "1.emlx"),
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    assert_eq!(out.document.properties.title.as_deref(), Some("Plain note"));
}
