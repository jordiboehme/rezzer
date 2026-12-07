// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `message_key` gives the key the read gives: a mail's document is written at
//! `mail/<message_key>.md` before the read, so the two must never differ. Every mail is built
//! in code.

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{Bytes, Confidence, Detection, FormatId, ReadOptions, Source};
use rezzer_read_mail::{MessageContext, SourceFormat, message_key, read_message};

fn source(bytes: &[u8], name: &str, format: FormatId) -> Source {
    Source {
        path: None,
        name: name.into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "test".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    }
}

/// The key the read gives, if any.
fn read_key(bytes: &[u8], name: &str, format: SourceFormat) -> Option<String> {
    let id = match format {
        SourceFormat::Emlx => FormatId::Emlx,
        _ => FormatId::Eml,
    };
    let ctx = MessageContext::alone(format);
    let read = read_message(
        &source(bytes, name, id),
        &ctx,
        &ReadOptions::default(),
        &Budget::new(Limits::default()),
    );
    read.outcome.document.facets.mail.map(|m| m.key)
}

const WITH_ID: &str = "From: Anne <anne@example.org>\r\n\
To: Bert <bert@example.org>\r\n\
Subject: With an id\r\n\
Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
Message-ID: <Key.Test@Example.org>\r\n\
\r\n\
Hello.\r\n";

const WITHOUT_ID: &str = "From: Anne <anne@example.org>\r\n\
To: Bert <bert@example.org>\r\n\
Subject: Without an id\r\n\
Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"k\"\r\n\
\r\n\
--k\r\n\
Content-Type: text/plain\r\n\
\r\n\
First part.\r\n\
--k\r\n\
Content-Type: text/plain; name=\"a.txt\"\r\n\
Content-Disposition: attachment; filename=\"a.txt\"\r\n\
\r\n\
An attachment.\r\n\
--k--\r\n";

fn emlx(message: &str) -> Vec<u8> {
    let mut file = format!("{}\n", message.len()).into_bytes();
    file.extend_from_slice(message.as_bytes());
    file.extend_from_slice(
        b"<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict></dict></plist>\n",
    );
    file
}

#[test]
fn message_key_is_the_key_the_read_gives() {
    let cases: Vec<(Vec<u8>, &str, SourceFormat)> = vec![
        (WITH_ID.as_bytes().to_vec(), "a.eml", SourceFormat::Eml),
        (WITHOUT_ID.as_bytes().to_vec(), "b.eml", SourceFormat::Eml),
        (emlx(WITHOUT_ID), "1.emlx", SourceFormat::Emlx),
        (emlx(WITH_ID), "2.partial.emlx", SourceFormat::Emlx),
        (WITHOUT_ID.as_bytes().to_vec(), "c.mbox", SourceFormat::Mbox),
    ];
    for (bytes, name, format) in cases {
        let key = message_key(&bytes, name, format).map(|k| k.key);
        assert!(key.is_some(), "{name}");
        assert_eq!(key, read_key(&bytes, name, format), "{name}");
    }
    // The emlx framing is applied: the plist changes neither the key nor the hash and size,
    // which are those of the message bytes.
    let framed = message_key(&emlx(WITHOUT_ID), "1.emlx", SourceFormat::Emlx).unwrap();
    let plain = message_key(WITHOUT_ID.as_bytes(), "b.eml", SourceFormat::Eml).unwrap();
    assert_eq!(framed, plain);
    assert_eq!(plain.size, WITHOUT_ID.len() as u64);
    assert_eq!(plain.sha256.len(), 64);
}

/// The paths where the key is made in another way: an id that is empty or no id (the content
/// key), an unknown transfer encoding (the raw key), an emlx count line that is too short or
/// bad, and an mbox `From ` line. Each gives the same key on both sides, or none on both.
#[test]
fn every_key_path_agrees_with_the_read() {
    let short = "From: a@example.org\r\nSubject: S\r\n\r\nBody text here.\r\n";
    let cases: Vec<(&str, String, SourceFormat)> = vec![
        (
            "empty id",
            "From: a@example.org\r\nSubject: S\r\nMessage-ID: <>\r\n\r\nBody.\r\n".into(),
            SourceFormat::Eml,
        ),
        (
            "junk id",
            "From: a@example.org\r\nSubject: S\r\nMessage-ID: no id here\r\n\r\nBody.\r\n"
                .into(),
            SourceFormat::Eml,
        ),
        (
            "unknown transfer encoding",
            "From: a@example.org\r\nSubject: S\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/plain\r\nContent-Transfer-Encoding: x-weird\r\n\r\nBody.\r\n"
                .into(),
            SourceFormat::Eml,
        ),
        (
            "multipart unknown transfer encoding",
            "From: a@example.org\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\n\
             Content-Type: text/plain\r\nContent-Transfer-Encoding: x-weird\r\n\r\nB\r\n--b--\r\n"
                .into(),
            SourceFormat::Eml,
        ),
        (
            "bad emlx count",
            "abc\nFrom: a@example.org\r\nSubject: S\r\n\r\nBody.\r\n".into(),
            SourceFormat::Emlx,
        ),
        (
            "emlx count too short",
            format!("{}\n{short}trailing junk", short.len() - 5),
            SourceFormat::Emlx,
        ),
        (
            "mbox from line",
            "From a@example.org Mon Dec  7 09:30:00 2026\nFrom: a@example.org\nSubject: S\n\nBody.\n"
                .into(),
            SourceFormat::Mbox,
        ),
    ];
    for (what, text, format) in cases {
        let bytes = text.into_bytes();
        let key = message_key(&bytes, "x.eml", format).map(|k| k.key);
        assert_eq!(key, read_key(&bytes, "x.eml", format), "{what}");
    }
}

#[test]
fn no_message_gives_no_key() {
    for (bytes, format) in [
        (&b""[..], SourceFormat::Eml),
        (b"just some words, no header", SourceFormat::Eml),
        (b"999\nFrom: a@example.org\r\n\r\nx", SourceFormat::Emlx),
    ] {
        assert_eq!(message_key(bytes, "x", format), None);
        assert_eq!(read_key(bytes, "x", format), None);
    }
}
