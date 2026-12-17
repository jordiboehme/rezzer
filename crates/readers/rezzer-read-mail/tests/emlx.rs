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
use rezzer_read_mail::{
    MailReader, MessageContext, PartialError, PartialFiles, SourceFormat, read_message,
};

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
Content-Type: application/octet-stream; name=\"big.gif\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename=\"big.gif\"
X-Apple-Content-Length: 57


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

type Answer = Box<dyn Fn(&str) -> Result<Vec<u8>, PartialError> + Send + Sync>;

/// The files of a partial message: the answer per part id, and what each call was asked.
struct Stub {
    answer: Answer,
    asked: std::sync::Mutex<Vec<(String, u64)>>,
}

impl Stub {
    fn new(answer: impl Fn(&str) -> Result<Vec<u8>, PartialError> + Send + Sync + 'static) -> Stub {
        Stub {
            answer: Box::new(answer),
            asked: Default::default(),
        }
    }

    fn ids(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.0.clone())
            .collect()
    }
}

impl PartialFiles for Stub {
    fn part_bytes(&self, part_id: &str, max_bytes: u64) -> Result<Vec<u8>, PartialError> {
        self.asked
            .lock()
            .unwrap()
            .push((part_id.to_string(), max_bytes));
        (self.answer)(part_id)
    }
}

fn bytes40() -> Vec<u8> {
    // No picture signature: the part stays an attachment of its own.
    let mut b = b"\0BIN89".to_vec();
    b.extend((0..34u8).map(|i| i.wrapping_mul(7)));
    b
}

#[test]
fn partial_part_reads_from_the_given_files() {
    let gif = bytes40();
    let want = gif.clone();
    let stub = Stub::new(move |_| Ok(want.clone()));
    let mut ctx = MessageContext::alone(SourceFormat::Emlx);
    ctx.partial = Some(&stub);
    let file = emlx(&partial_message());
    let r = read_message(
        &source(&file, "77.partial.emlx"),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    assert_eq!(stub.ids(), ["2"], "only the empty part asked");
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
    let stub = Stub::new(|_| Err(PartialError::Missing("no such file".into())));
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

fn read_with_files(file: &[u8], files: &Stub, limits: Limits) -> rezzer_read_mail::MailRead {
    let mut ctx = MessageContext::alone(SourceFormat::Emlx);
    ctx.partial = Some(files);
    read_message(
        &source(file, "77.partial.emlx"),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(limits),
    )
}

#[test]
fn a_short_count_names_the_cut_message() {
    let message = crlf(SIMPLE);
    // The right count: no loss (see emlx_reads_its_message_only). Twenty bytes short: the
    // bytes after the counted message are no plist.
    let mut file = format!("{}\n", message.len() - 20).into_bytes();
    file.extend_from_slice(&message);
    file.extend_from_slice(b"<?xml version=\"1.0\"?><plist/>\n");
    let r = read_file(&file, "a.emlx");
    let l = losses_at(&r, "document");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Damaged);
    assert_eq!(l[0].severity, Severity::Warning);
    assert!(l[0].what.contains("may be cut"), "{}", l[0].what);
    assert_eq!(r.outcome.completeness, Completeness::Partial);
    // A count that cuts the header block is named the same way.
    let mut file = b"40\n".to_vec();
    file.extend_from_slice(&message);
    file.extend_from_slice(b"<?xml version=\"1.0\"?><plist/>\n");
    let r = read_file(&file, "a.emlx");
    assert!(
        losses_at(&r, "document")
            .iter()
            .any(|l| l.severity == Severity::Warning && l.what.contains("may be cut")),
        "{:?}",
        r.outcome.document.losses
    );
    assert_ne!(r.outcome.completeness, Completeness::Complete);
    // A binary plist and a trailing blank line are no cut.
    for tail in [&b"bplist00\x00\x01"[..], b"\r\n", b"  <plist/>"] {
        let mut file = emlx(&message);
        file.truncate(format!("{}\n", message.len()).len() + message.len());
        file.extend_from_slice(tail);
        let r = read_file(&file, "a.emlx");
        assert!(r.outcome.document.losses.is_empty(), "{tail:?}");
    }
}

#[test]
fn a_count_of_zero_is_named() {
    let mut file = b"0\n".to_vec();
    file.extend_from_slice(&crlf(SIMPLE));
    let r = read_file(&file, "a.emlx");
    assert_eq!(r.outcome.completeness, Completeness::Failed);
    let l = losses_at(&r, "document");
    assert!(l.iter().any(|l| l.what.contains("says 0 bytes")), "{l:?}");
}

#[test]
fn a_first_line_with_a_colon_is_no_header_block() {
    for file in [&b"https://example.com/x\nhello\n"[..], b"C:\\x\\y\nstuff\n"] {
        let r = read_file(file, "a.emlx");
        assert_eq!(r.outcome.completeness, Completeness::Failed);
    }
}

#[test]
fn an_empty_partial_file_is_missing_not_a_zero_byte_attachment() {
    let file = emlx(&partial_message());
    let stub = Stub::new(|_| Ok(Vec::new()));
    let r = read_with_files(&file, &stub, Limits::default());
    let l = losses_at(&r, "part/2");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert!(l[0].what.starts_with(MISSING), "{}", l[0].what);
    assert!(l[0].what.contains("empty"), "{}", l[0].what);
    assert!(r.derived.is_empty());
}

/// A partial message with one external part of the given transfer encoding and field value.
fn partial_with(cte: &str, declared: u64) -> Vec<u8> {
    let text = String::from_utf8(partial_message()).unwrap();
    text.replace(
        "Content-Transfer-Encoding: base64",
        &format!("Content-Transfer-Encoding: {cte}"),
    )
    .replace(
        "X-Apple-Content-Length: 57",
        &format!("X-Apple-Content-Length: {declared}"),
    )
    .into_bytes()
}

/// Bytes that are not all alike.
fn noise(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

/// The lines of an Apple Mail store: base64 at 76 characters, each line end `eol` long.
fn stored_base64(n: usize, eol: u64) -> u64 {
    let chars = 4 * (n as u64).div_ceil(3);
    chars + chars.div_ceil(76) * eol
}

fn warned(file: &[u8], bytes: Vec<u8>) -> bool {
    let stub = Stub::new(move |_| Ok(bytes.clone()));
    let r = read_with_files(file, &stub, Limits::default());
    assert_eq!(r.derived.len(), 1, "the bytes are kept");
    let l = losses_at(&r, "part/2");
    assert!(l.len() <= 1, "{l:?}");
    l.first().is_some_and(|l| {
        assert_eq!(l.why, LossReason::Uncertain);
        assert_eq!(l.severity, Severity::Warning);
        true
    })
}

#[test]
fn partial_bytes_are_compared_in_their_stored_encoding() {
    // The shapes of public Apple Mail samples: the field is the part as stored.
    for n in [26_624usize, 75_066, 153_094, 40, 1] {
        for eol in [1, 2] {
            let file = emlx(&partial_with("base64", stored_base64(n, eol)));
            assert!(
                !warned(&file, noise(n)),
                "base64 {n} with line ends of {eol}"
            );
        }
    }
    // A base64 part cut by one byte, or by one full line of 57 bytes, is a miss.
    // (Sizes of 3k+1 bytes: one byte less is one base64 group less, so it can be seen.)
    for n in [26_623usize, 75_064, 40] {
        for eol in [1, 2] {
            let file = emlx(&partial_with("base64", stored_base64(n, eol)));
            assert!(warned(&file, noise(n - 1)), "{n} cut by a byte, eol {eol}");
            if n > 57 {
                assert!(warned(&file, noise(n - 57)), "{n} cut by a line, eol {eol}");
            }
        }
    }
    // Quoted-printable text is larger than its decoded form.
    let file = emlx(&partial_with("quoted-printable", 2146));
    assert!(!warned(&file, noise(2004)));
    // 7bit: equal, and with one line end per line less in the file.
    let file = emlx(&partial_with("7bit", 12));
    assert!(!warned(&file, b"short, text.".to_vec()));
    let file = emlx(&partial_with("7bit", 11));
    assert!(!warned(&file, b"two\nlines".to_vec()[..9].to_vec()));
    // Clear misses: a replaced file far smaller than declared, a file larger than the field.
    let file = emlx(&partial_with("base64", 1_170_460));
    assert!(warned(&file, noise(7040)));
    let file = emlx(&partial_with("base64", 138_412));
    assert!(warned(&file, noise(7790)));
    let file = emlx(&partial_with("base64", stored_base64(40, 1)));
    assert!(warned(&file, noise(5000)));
    let file = emlx(&partial_with("7bit", 12));
    assert!(warned(&file, noise(30)));
    assert!(warned(&file, noise(3)));
    let file = emlx(&partial_with("quoted-printable", 100));
    assert!(warned(&file, noise(2004)));
    // The text names both sizes.
    let file = emlx(&partial_with("7bit", 100));
    let stub = Stub::new(|_| Ok(noise(30)));
    let r = read_with_files(&file, &stub, Limits::default());
    let l = losses_at(&r, "part/2");
    assert!(
        l[0].what.contains("30") && l[0].what.contains("100"),
        "{}",
        l[0].what
    );
}

fn two_partial_parts() -> Vec<u8> {
    let text = String::from_utf8(partial_message()).unwrap();
    let extra = "--BOUNDARY\r\nContent-Type: application/octet-stream; name=\"two.gif\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        Content-Disposition: attachment; filename=\"two.gif\"\r\n\
        X-Apple-Content-Length: 57\r\n\r\n\r\n--BOUNDARY--";
    let at = text.rfind("--BOUNDARY--").unwrap();
    format!(
        "{}{extra}{}",
        &text[..at],
        &text[at + "--BOUNDARY--".len()..]
    )
    .into_bytes()
}

#[test]
fn partial_bytes_are_charged_to_the_budget() {
    let file = emlx(&two_partial_parts());
    let limits = Limits {
        max_unpacked_bytes: 60,
        ..Limits::default()
    };
    let stub = Stub::new(|id| Ok(vec![id.len() as u8 + id.as_bytes()[0]; 40]));
    let r = read_with_files(&file, &stub, limits);
    assert_eq!(r.derived.len(), 1, "{:?}", r.outcome.document.losses);
    let asked = stub.asked.lock().unwrap().clone();
    assert_eq!(asked[0], ("2".to_string(), 60), "the whole budget is left");
    assert!(asked.iter().skip(1).all(|a| a.1 <= 20), "{asked:?}");
    let l = losses_at(&r, "part/3");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Limit);
    assert_eq!(l[0].severity, Severity::Warning);
    // Without the small budget the part limit is what the files are asked with.
    let stub = Stub::new(|id| Ok(vec![id.len() as u8 + id.as_bytes()[0]; 40]));
    let r = read_with_files(&file, &stub, Limits::default());
    assert_eq!(r.derived.len(), 2);
    assert_eq!(
        stub.asked.lock().unwrap()[0].1,
        Limits::default().max_file_bytes
    );
}

#[test]
fn parts_of_a_forwarded_mail_are_not_asked_for() {
    let inner = "From: Carl <carl@example.com>\r\nSubject: Inner\r\n\
        Message-ID: <inner@example.com>\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"IN\"\r\n\r\n\
        --IN\r\nContent-Type: text/plain\r\n\r\nInner text.\r\n\
        --IN\r\nContent-Type: application/octet-stream; name=\"in.gif\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        Content-Disposition: attachment; filename=\"in.gif\"\r\n\
        X-Apple-Content-Length: 57\r\n\r\n\r\n--IN--\r\n";
    let outer = format!(
        "From: Barry <barry@example.com>\r\nSubject: Fwd\r\n\
         Message-ID: <outer@example.com>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"OUT\"\r\n\r\n\
         --OUT\r\nContent-Type: text/plain\r\n\r\nSee below.\r\n\
         --OUT\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n--OUT--\r\n"
    );
    let file = emlx(outer.as_bytes());
    let stub = Stub::new(|id| Ok(vec![id.len() as u8 + id.as_bytes()[0]; 40]));
    let r = read_with_files(&file, &stub, Limits::default());
    assert!(stub.ids().is_empty(), "{:?}", stub.ids());
    assert!(
        losses_at(&r, "part/2.2").is_empty(),
        "{:?}",
        r.outcome.document.losses
    );
}

#[test]
fn the_content_key_does_not_depend_on_the_partial_files() {
    let text = String::from_utf8(partial_message()).unwrap();
    let no_id: String = text
        .lines()
        .filter(|l| !l.starts_with("Message-ID"))
        .collect::<Vec<_>>()
        .join("\r\n")
        .replace("--BOUNDARY\r\nContent-Type: text/plain; charset=\"us-ascii\"\r\nContent-Transfer-Encoding: 7bit\r\n\r\nSee the picture.\r\n\r\n", "");
    let file = emlx(no_id.as_bytes());
    let none = read_file(&file, "77.partial.emlx");
    let stub = Stub::new(|id| Ok(vec![id.len() as u8 + id.as_bytes()[0]; 40]));
    let with = read_with_files(&file, &stub, Limits::default());
    let key = |r: &rezzer_read_mail::MailRead| {
        r.outcome.document.facets.mail.as_ref().unwrap().key.clone()
    };
    assert!(
        no_id.contains("big.gif") && !no_id.contains("See the picture"),
        "the external part is the first leaf"
    );
    assert_eq!(key(&none), key(&with));
}

#[test]
fn the_plist_and_the_frame_do_not_change_a_content_key() {
    let message = crlf(&SIMPLE.replace("Message-ID: <emlx1@example.com>\n", ""));
    let facts = |r: &rezzer_read_mail::MailRead| {
        r.outcome.document.facets.mail.as_ref().unwrap().key.clone()
    };
    let as_eml = {
        let mut s = source(&message, "a.eml");
        s.format = FormatId::Eml;
        read_message(
            &s,
            &MessageContext::alone(SourceFormat::Eml),
            &ReadOptions::default(),
            &Budget::new(Limits::default()),
        )
    };
    let file = emlx(&message);
    let key = facts(&read_file(&file, "a.emlx"));
    assert_eq!(key, facts(&as_eml));
    let mut other = file.clone();
    let n = other.len();
    other[n - 5] = b'x';
    assert_eq!(key, facts(&read_file(&other, "a.emlx")));
    // The key does follow the message.
    let changed = crlf(
        &SIMPLE
            .replace("Message-ID: <emlx1@example.com>\n", "")
            .replace("Hello", "Howdy"),
    );
    assert_ne!(key, facts(&read_file(&emlx(&changed), "a.emlx")));
}

#[test]
fn a_refusal_by_size_is_a_limit_loss() {
    let file = emlx(&partial_message());
    let stub = Stub::new(|_| Err(PartialError::TooLarge));
    let r = read_with_files(&file, &stub, Limits::default());
    let l = losses_at(&r, "part/2");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Limit);
    assert!(!l[0].what.contains("missing"), "{}", l[0].what);
    assert!(l[0].what.contains("part limit"), "{}", l[0].what);
    assert!(r.derived.is_empty());
    // An unreadable file is Damaged and says so.
    let stub = Stub::new(|_| Err(PartialError::Unreadable("denied".into())));
    let r = read_with_files(&file, &stub, Limits::default());
    let l = losses_at(&r, "part/2");
    assert_eq!(l[0].why, LossReason::Damaged);
    assert!(l[0].what.contains("denied"), "{}", l[0].what);
}

#[test]
fn bytes_over_the_asked_limit_are_dropped() {
    // A stub that ignores the cap: 40 bytes where 30 are left.
    let file = emlx(&partial_message());
    let limits = Limits {
        max_unpacked_bytes: 30,
        ..Limits::default()
    };
    let stub = Stub::new(|_| Ok(noise(40)));
    let r = read_with_files(&file, &stub, limits);
    let l = losses_at(&r, "part/2");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Limit);
    assert!(l[0].what.contains("unpacked budget"), "{}", l[0].what);
    assert!(l[0].what.contains("40") && l[0].what.contains("30"));
    assert!(r.derived.is_empty());
}

#[test]
fn an_used_up_budget_stops_asking_the_files() {
    let mut text = String::from_utf8(two_partial_parts()).unwrap();
    let extra = "--BOUNDARY\r\nContent-Type: application/octet-stream; name=\"three.gif\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        Content-Disposition: attachment; filename=\"three.gif\"\r\n\
        X-Apple-Content-Length: 57\r\n\r\n\r\n";
    let at = text.rfind("--BOUNDARY--").unwrap();
    text.insert_str(at, extra);
    let file = emlx(text.as_bytes());
    let limits = Limits {
        max_unpacked_bytes: 40,
        ..Limits::default()
    };
    let stub = Stub::new(|id| Ok(vec![id.as_bytes()[0]; 40]));
    let r = read_with_files(&file, &stub, limits);
    assert_eq!(
        stub.ids(),
        ["2"],
        "the files are not asked once the budget is gone"
    );
    let l = losses_at(&r, "parts");
    assert_eq!(l.len(), 1, "{:?}", r.outcome.document.losses);
    assert_eq!(l[0].why, LossReason::Limit);
    assert!(l[0].what.contains("3, 4"), "{}", l[0].what);
}

/// A picture of a partial message comes from Apple Mail's own file: filled before the body is
/// read, so it is shown for vision as a picture sent whole is, and is no document of its own.
#[test]
fn a_picture_of_a_partial_message_is_shown_for_vision() {
    // A GIF header and its screen descriptor, 40 bytes as the stored size of the part says.
    let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0".to_vec();
    gif.resize(40, 0);
    let want = gif.clone();
    let stub = Stub::new(move |_| Ok(want.clone()));
    let mut ctx = MessageContext::alone(SourceFormat::Emlx);
    ctx.partial = Some(&stub);
    let opts = ReadOptions {
        extract_assets: true,
        ..ReadOptions::default()
    };
    let r = read_message(
        &source(&emlx(&partial_message()), "77.partial.emlx"),
        &ctx,
        &opts,
        &Budget::new(Limits::default()),
    );
    assert_eq!(stub.ids(), ["2"]);
    let doc = &r.outcome.document;
    let assets: Vec<(&str, &str, bool)> = doc
        .assets
        .iter()
        .map(|a| (a.id.as_str(), a.mime.as_str(), a.needs_vision))
        .collect();
    assert_eq!(assets, vec![("mail-2", "image/gif", true)]);
    assert_eq!(r.outcome.blobs.len(), 1);
    assert_eq!(r.outcome.blobs[0].bytes, gif);
    assert!(r.derived.is_empty(), "{:?}", r.derived.len());
    assert!(doc.losses.is_empty(), "{:?}", doc.losses);
}
