// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The mbox splitter. Every mbox is built in code from the RFC 5322 appendix A shapes, with
//! example.com and example.net addresses.

use mail_parser::mailbox::mbox::MessageIterator;
use mailstore::{
    LINE_PIECE_BYTES, MboxCaps, MboxEntry, MboxEvent, Splitter, parse_separator, unquote,
};
use sha2::{Digest, Sha256};

fn caps() -> MboxCaps {
    MboxCaps {
        max_message_bytes: 1 << 20,
        max_head_bytes: 256 * 1024,
    }
}

fn events_with(mbox: &[u8], caps: MboxCaps) -> Vec<MboxEvent> {
    Splitter::new(mbox, caps)
        .map(|e| e.expect("reading a slice cannot fail"))
        .collect()
}

fn events(mbox: &[u8]) -> Vec<MboxEvent> {
    events_with(mbox, caps())
}

fn entries(events: &[MboxEvent]) -> Vec<&MboxEntry> {
    events
        .iter()
        .filter_map(|e| match e {
            MboxEvent::Message(m) => Some(m),
            _ => None,
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The raw bytes of an entry's span and its contents after the separator line.
fn span(mbox: &[u8], offset: u64, len: u64) -> &[u8] {
    &mbox[offset as usize..(offset + len) as usize]
}

fn contents_of(raw_span: &[u8]) -> &[u8] {
    let end = raw_span
        .iter()
        .position(|&b| b == b'\n')
        .map_or(raw_span.len(), |p| p + 1);
    &raw_span[end..]
}

/// RFC 5322 A.1.1 with example addresses.
const HELLO: &str = "From: John Doe <jdoe@example.com>\n\
To: Mary Smith <mary@example.net>\n\
Subject: Saying Hello\n\
Date: Fri, 21 Nov 1997 09:55:06 -0600\n\
Message-ID: <1234@local.example.com>\n\
\n\
This is a message just to say hello.\n\
So, \"Hello\".\n";

/// RFC 5322 A.2, the reply.
const REPLY: &str = "From: Mary Smith <mary@example.net>\n\
To: John Doe <jdoe@example.com>\n\
Reply-To: \"Mary Smith: Personal Account\" <smith@home.example.net>\n\
Subject: Re: Saying Hello\n\
Date: Fri, 21 Nov 1997 10:01:10 -0600\n\
Message-ID: <3456@example.net>\n\
In-Reply-To: <1234@local.example.com>\n\
References: <1234@local.example.com>\n\
\n\
This is a reply to your hello.\n";

fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

/// Shaped like the corpus: a preamble, LF and CRLF messages, `>From` and `>>From` body lines,
/// the separator forms of mutt, Gmail Takeout and Thunderbird, and no final newline.
fn corpus() -> Vec<u8> {
    let mut m = String::new();
    m.push_str("This text comes before the first message.\n\n");
    m.push_str("From jdoe@example.com Fri Nov 21 09:55:06 1997\n");
    m.push_str(HELLO);
    m.push_str(">From the start, we said hello.\n>>From here on, twice quoted.\n\n");
    m.push_str("From mary@example.net Fri Nov 21 10:01:10 1997\r\n");
    m.push_str(&crlf(REPLY));
    m.push_str(&crlf(">From the reply.\n\n"));
    m.push_str("From 1234567890@xxx Wed Jan 01 12:00:00 +0000 2020\n");
    m.push_str(HELLO);
    m.push('\n');
    m.push_str("From - Wed Jan  1 12:00:00 2020\n");
    m.push_str(REPLY);
    m.push('\n');
    m.push_str("From mary@example.net Sat Jan  3 01:05:34 1996 UTC\n");
    m.push_str(HELLO.trim_end_matches('\n'));
    m.into_bytes()
}

#[test]
fn agrees_with_mail_parser_on_dated_mboxes() {
    let mbox = corpus();
    let ours = events(&mbox);
    let ours = entries(&ours);
    let theirs: Vec<_> = MessageIterator::new(&mbox[..])
        .map(|m| m.expect("reading a slice cannot fail"))
        .collect();
    assert_eq!(ours.len(), 5);
    assert_eq!(ours.len(), theirs.len(), "a message was cut or merged");
    for (i, (e, t)) in ours.iter().zip(&theirs).enumerate() {
        assert_eq!(e.index, i as u64);
        let unquoted = unquote(contents_of(span(&mbox, e.offset, e.len)));
        assert_eq!(unquoted, t.contents(), "message {i}");
        assert_eq!(e.sha256, hex(t.contents()), "message {i}");
        assert_eq!(e.separator.sender, t.from(), "message {i}");
    }
    // The quoting is undone, once.
    assert!(
        theirs[0]
            .contents()
            .windows(17)
            .any(|w| w == b"\nFrom the start, ")
    );
    assert!(
        theirs[0]
            .contents()
            .windows(10)
            .any(|w| w == b"\n>From her")
    );
}

#[test]
fn every_byte_is_in_exactly_one_event() {
    let mut mbox = corpus();
    // Add an undated line, a too large message and a message after it.
    mbox.extend_from_slice(b"\nFrom the start of time.\n");
    mbox.extend_from_slice(b"From jdoe@example.com Fri Nov 21 09:55:06 1997\n");
    mbox.extend_from_slice(&vec![b'a'; 1200]);
    mbox.extend_from_slice(b"\nFrom jdoe@example.com Fri Nov 21 09:55:06 1997\nSubject: x\n\nok\n");
    let caps = MboxCaps {
        max_message_bytes: 1000,
        max_head_bytes: 64,
    };
    let evs = events_with(&mbox, caps);
    let mut next = 0u64;
    let mut kinds = String::new();
    for e in &evs {
        match e {
            MboxEvent::Preamble { len } => {
                assert_eq!(next, 0);
                next += len;
                kinds.push('P');
            }
            MboxEvent::Message(m) => {
                assert_eq!(m.offset, next, "spans are contiguous");
                next += m.len;
                kinds.push('M');
            }
            MboxEvent::TooLarge { offset, len, .. } => {
                assert_eq!(*offset, next, "spans are contiguous");
                next += len;
                kinds.push('T');
            }
            MboxEvent::UndatedFrom { .. } => kinds.push('U'),
        }
    }
    assert_eq!(next, mbox.len() as u64, "the spans sum to the file length");
    assert_eq!(kinds, "PMMMMUMTM");
    assert_eq!(
        evs[0],
        MboxEvent::Preamble {
            len: "This text comes before the first message.\n\n".len() as u64
        }
    );
}

#[test]
fn separator_forms() {
    let sep = |line: &str| parse_separator(line.as_bytes());
    let asctime = sep("From jdoe@example.com Sat Jan  3 01:05:34 1996\n").expect("asctime");
    assert_eq!(asctime.sender, "jdoe@example.com");
    assert_eq!(asctime.date, "Sat Jan  3 01:05:34 1996");
    let takeout = sep("From 1234567890@xxx Wed Jan 01 12:00:00 +0000 2020\r\n").expect("takeout");
    assert_eq!(takeout.sender, "1234567890@xxx");
    assert_eq!(takeout.date, "Wed Jan 01 12:00:00 +0000 2020");
    let thunderbird = sep("From - Wed Jan 01 12:00:00 2020").expect("thunderbird");
    assert_eq!(thunderbird.sender, "-");
    let mutt = sep("From mary@example.net Wed Jan  1 12:00:00 2020\n").expect("mutt");
    assert_eq!(mutt.date, "Wed Jan  1 12:00:00 2020");
    let qmail = sep("From jdoe@example.com Wed Jan 01 12:00:00 2020 UTC\n").expect("qmail");
    assert_eq!(qmail.date, "Wed Jan 01 12:00:00 2020 UTC");
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 PST 2020\n").is_some());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 2020 -0800\n").is_some());
    assert!(sep("From jdoe@example.com wed jan 01 12:00:00 2020\n").is_some());

    assert!(sep("From the start").is_none());
    assert!(sep("From the start of a long sentence Wed Jan 01 2020").is_none());
    assert!(sep("From jdoe@example.com Wed Jan 01 24:00:00 2020").is_none());
    assert!(sep("From jdoe@example.com Wed Feb 30 12:00:00 2020").is_none());
    assert!(sep("From jdoe@example.com Wed Feb 29 12:00:00 2019").is_none());
    assert!(sep("From jdoe@example.com Sat Feb 29 12:00:00 2020").is_some());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00 2020").is_none());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 2020 UTC +0000").is_none());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 2020 remote from x").is_none());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 20").is_none());
    assert!(sep("From jdoe@example.com Xyz Jan 01 12:00:00 2020").is_none());
    assert!(sep("From jdoe@example.com Wed Jan 01 12:00:00 +00 2020").is_none());
    assert!(sep(">From jdoe@example.com Wed Jan 01 12:00:00 2020").is_none());
    assert!(sep("From  Wed Jan 01 12:00:00 2020").is_none());
}

#[test]
fn undated_from_line_stays_body_text() {
    let mut mbox = String::new();
    mbox.push_str("From jdoe@example.com Fri Nov 21 09:55:06 1997\n");
    mbox.push_str(HELLO);
    mbox.push_str("From the start we knew.\n\n");
    mbox.push_str("From mary@example.net Fri Nov 21 10:01:10 1997\n");
    mbox.push_str(REPLY);
    let mbox = mbox.into_bytes();
    let evs = events(&mbox);
    let ours = entries(&evs);
    assert_eq!(ours.len(), 2, "one message, not two, for the first");
    let undated_line = 1 + HELLO.lines().count() as u64 + 1;
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, MboxEvent::UndatedFrom { .. }))
            .collect::<Vec<_>>(),
        [&MboxEvent::UndatedFrom {
            index: 0,
            line: undated_line
        }]
    );
    let first = unquote(contents_of(span(&mbox, ours[0].offset, ours[0].len)));
    assert!(first.ends_with(b"From the start we knew.\n\n"));
    // mail-parser's iterator splits at any `From ` line: the one expected difference.
    assert_eq!(MessageIterator::new(&mbox[..]).count(), 3);
}

#[test]
fn undated_from_line_in_the_preamble_is_reported() {
    let mbox = b"From the start.\nFrom jdoe@example.com Fri Nov 21 09:55:06 1997\nSubject: x\n\n";
    let evs = events(mbox);
    assert_eq!(
        evs[0],
        MboxEvent::UndatedFrom { index: 0, line: 1 },
        "{evs:?}"
    );
    assert_eq!(evs[1], MboxEvent::Preamble { len: 16 });
    assert_eq!(entries(&evs).len(), 1);
}

#[test]
fn file_without_a_separator_is_all_preamble() {
    let evs = events(HELLO.as_bytes());
    assert_eq!(
        evs,
        [MboxEvent::Preamble {
            len: HELLO.len() as u64
        }]
    );
    assert!(events(b"").is_empty());
}

/// Contents of `unquoted` bytes after unquoting, with one `>From ` line, so the raw contents
/// are one byte longer.
fn contents_with_quote(unquoted: usize) -> String {
    let fixed = "Subject: x\n\n>From me\n\n";
    let fill = unquoted + 1 - fixed.len();
    format!("{fixed}{}\n", "a".repeat(fill - 1))
}

#[test]
fn message_cap_moves_both_ways() {
    let sep = "From jdoe@example.com Fri Nov 21 09:55:06 1997\n";
    let big = contents_with_quote(101);
    let fits = contents_with_quote(100);
    assert_eq!(unquote(big.as_bytes()).len(), 101);
    assert_eq!(fits.len(), 101, "raw contents over the cap, unquoted at it");
    let mbox = format!("{sep}{big}{sep}{fits}").into_bytes();
    let at = |max| {
        events_with(
            &mbox,
            MboxCaps {
                max_message_bytes: max,
                max_head_bytes: 64,
            },
        )
    };
    let evs = at(100);
    let first_len = (sep.len() + big.len()) as u64;
    assert_eq!(
        evs[0],
        MboxEvent::TooLarge {
            index: 0,
            offset: 0,
            len: first_len
        }
    );
    let MboxEvent::Message(m) = &evs[1] else {
        panic!("{evs:?}")
    };
    assert_eq!((m.index, m.offset), (1, first_len));
    assert_eq!(m.sha256, hex(&unquote(fits.as_bytes())));
    assert_eq!(evs.len(), 2);
    let evs = at(101);
    assert_eq!(entries(&evs).len(), 2);
    let evs = at(99);
    assert!(evs.iter().all(|e| matches!(e, MboxEvent::TooLarge { .. })));
    assert_eq!(evs.len(), 2);
}

/// A header block of exactly `len` bytes, its closing empty line included.
fn header_block(len: usize) -> String {
    let fixed = "Subject: \n\n";
    format!("Subject: {}\n\n", "h".repeat(len - fixed.len()))
}

#[test]
fn head_cap_moves_both_ways() {
    let sep = "From jdoe@example.com Fri Nov 21 09:55:06 1997\n";
    let long = header_block(65);
    let exact = header_block(64);
    assert_eq!((long.len(), exact.len()), (65, 64));
    let body = "The body is not in the head.\n";
    let mbox = format!("{sep}{long}{body}{sep}{exact}{body}").into_bytes();
    let at = |max| {
        events_with(
            &mbox,
            MboxCaps {
                max_message_bytes: 1 << 20,
                max_head_bytes: max,
            },
        )
    };
    let evs = at(64);
    let got = entries(&evs);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].head, long.as_bytes()[..64]);
    assert_eq!(got[1].head, exact.as_bytes());
    assert_eq!(got[0].sha256, hex(format!("{long}{body}").as_bytes()));
    assert_eq!(got[1].sha256, hex(format!("{exact}{body}").as_bytes()));
    let evs = at(65);
    let got = entries(&evs);
    assert_eq!(got[0].head, long.as_bytes());
    assert_eq!(got[1].head, exact.as_bytes());
    let evs = at(63);
    let got = entries(&evs);
    assert_eq!(got[1].head, exact.as_bytes()[..63]);
}

#[test]
fn head_is_unquoted_and_ends_at_the_empty_line() {
    let mbox = b"From - Wed Jan 01 12:00:00 2020\r\nSubject: x\r\n>From odd\r\n\r\nbody\r\n";
    let evs = events(mbox);
    assert_eq!(entries(&evs)[0].head, b"Subject: x\r\nFrom odd\r\n\r\n");
    let no_body = b"From - Wed Jan 01 12:00:00 2020\nSubject: x";
    assert_eq!(entries(&events(no_body))[0].head, b"Subject: x");
}

#[test]
fn hash_is_streamed_over_unquoted_bytes() {
    let long_line = "b".repeat(5 * LINE_PIECE_BYTES + 7);
    let contents = format!(
        "{}\r\n>From the top.\r\n>>From further.\r\n{long_line}\r\n>From after a long line.\r\nx{}>From mid-line stays.\r\n",
        crlf(HELLO),
        "c".repeat(LINE_PIECE_BYTES - 1)
    );
    let mbox = format!("From - Wed Jan 01 12:00:00 2020\r\n{contents}").into_bytes();
    let evs = events(&mbox);
    let got = entries(&evs);
    assert_eq!(got.len(), 1);
    let unquoted = unquote(contents.as_bytes());
    assert_eq!(unquoted.len(), contents.len() - 3);
    assert_eq!(got[0].sha256, hex(&unquoted));
    assert_ne!(got[0].sha256, hex(contents.as_bytes()));
    assert_eq!(
        unquoted,
        MessageIterator::new(&mbox[..])
            .next()
            .expect("one")
            .expect("io")
            .contents()
    );
}

#[test]
fn unquote_drops_one_quote_at_a_line_start() {
    assert_eq!(unquote(b">From a\n"), b"From a\n");
    assert_eq!(unquote(b">>From a\r\n"), b">From a\r\n");
    assert_eq!(unquote(b"x\n>>>From a"), b"x\n>>From a");
    assert_eq!(unquote(b">Fromage\n"), b">Fromage\n");
    assert_eq!(unquote(b"x>From a\n"), b"x>From a\n");
    assert_eq!(unquote(b"> From a\n"), b"> From a\n");
    assert_eq!(unquote(b">\n"), b">\n");
}

#[test]
fn separator_line_window_moves_both_ways() {
    let date = " Wed Jan 01 12:00:00 2020\n";
    let line = |len: usize| {
        let sender = "s".repeat(len - "From ".len() - date.len());
        format!("From {sender}{date}")
    };
    let mbox = |len| format!("{}Subject: a\n\n{}Subject: b\n\n", HELLO_SEP, line(len)).into_bytes();
    let fits = events(&mbox(LINE_PIECE_BYTES));
    assert_eq!(entries(&fits).len(), 2);
    let over = events(&mbox(LINE_PIECE_BYTES + 1));
    assert_eq!(entries(&over).len(), 1);
    assert!(
        over.iter()
            .any(|e| matches!(e, MboxEvent::UndatedFrom { index: 0, line: 4 }))
    );
}

const HELLO_SEP: &str = "From jdoe@example.com Fri Nov 21 09:55:06 1997\n";

#[test]
fn long_line_without_newline_is_read_in_pieces() {
    let tail = vec![b'z'; 3 * 1024 * 1024 + 11];
    let mut mbox = format!("{HELLO_SEP}Subject: x\n\n").into_bytes();
    mbox.extend_from_slice(&tail);
    let caps = MboxCaps {
        max_message_bytes: 4 * 1024 * 1024,
        max_head_bytes: 64,
    };
    let mut splitter = Splitter::new(&mbox[..], caps);
    let evs: Vec<_> = splitter.by_ref().map(|e| e.expect("io")).collect();
    let got = entries(&evs);
    assert_eq!(got.len(), 1);
    let mut contents = b"Subject: x\n\n".to_vec();
    contents.extend_from_slice(&tail);
    assert_eq!(got[0].sha256, hex(&contents));
    assert_eq!(got[0].len, mbox.len() as u64);
    // Three lines, the last one read in pieces of at most LINE_PIECE_BYTES.
    assert_eq!(
        splitter.lines_read(),
        3 + tail.len().div_ceil(LINE_PIECE_BYTES) as u64
    );
}

#[test]
fn work_is_linear() {
    let build = |n: usize| {
        let mut m = String::new();
        for _ in 0..n {
            m.push_str(HELLO_SEP);
            m.push_str(HELLO);
            m.push_str(">From a quoted line.\n\n");
        }
        m.into_bytes()
    };
    let lines_read = |mbox: &[u8]| {
        let mut s = Splitter::new(mbox, caps());
        let n = s.by_ref().count();
        (n, s.lines_read())
    };
    let one = build(25);
    let four = build(100);
    let (n1, l1) = lines_read(&one);
    let (n4, l4) = lines_read(&four);
    assert_eq!((n1, n4), (25, 100));
    assert_eq!(l1, one.iter().filter(|&&b| b == b'\n').count() as u64);
    assert_eq!(l4, 4 * l1);
}
