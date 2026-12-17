// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! MIME part trees, transfer decoding and caps. Every message is built here; none comes
//! from a file.
//!
//! The bound on mail-parser's own work does not rest on its upstream fuzzing alone: the
//! vendored copy has a linear boundary search (vendor/mail-parser/UPSTREAM.md), the tests
//! below count its search work at two sizes, and the `mime_parse` fuzz target runs it on
//! arbitrary input.

use mimeparts::{Caps, MimeError, PartRole, Problem, parse, work_steps};

/// A Chrome-style MHTML file: one `multipart/related` with the given parts, each
/// `(content type, transfer encoding, body)`.
fn mime_related(parts: &[(&str, &str, &[u8])]) -> Vec<u8> {
    let mut m = b"From: <Saved by Blink>\r\n\
Snapshot-Content-Location: https://example.com/\r\n\
Subject: A page\r\n\
Date: Mon, 23 Nov 2026 10:00:00 +0100\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/related;\r\n\
\ttype=\"text/html\";\r\n\
\tboundary=\"----MultipartBoundary--abc----\"\r\n\r\n"
        .to_vec();
    for (index, (content_type, encoding, body)) in parts.iter().enumerate() {
        m.extend_from_slice(b"------MultipartBoundary--abc----\r\n");
        m.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
        m.extend_from_slice(format!("Content-ID: <frame-{index}@mhtml.blink>\r\n").as_bytes());
        m.extend_from_slice(format!("Content-Transfer-Encoding: {encoding}\r\n").as_bytes());
        m.extend_from_slice(
            format!("Content-Location: https://example.com/{index}\r\n\r\n").as_bytes(),
        );
        m.extend_from_slice(body);
        m.extend_from_slice(b"\r\n");
    }
    m.extend_from_slice(b"------MultipartBoundary--abc------\r\n");
    m
}

/// A message whose multiparts nest `levels` deep, with one text leaf at the bottom.
fn nested(levels: u32) -> Vec<u8> {
    let mut m = b"MIME-Version: 1.0\r\n".to_vec();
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
fn caps_defaults_are_pinned() {
    let caps = Caps::default();
    assert_eq!(caps.max_parts, 10_000);
    assert_eq!(caps.max_depth, 4);
    assert_eq!(caps.max_part_bytes, 64 << 20);
    assert_eq!(caps.max_header_bytes, 256 << 10);
    assert_eq!(caps.min_search_bytes, 4 << 20);
    assert_eq!(caps.max_total_header_bytes, 4 << 20);
    assert_eq!(caps.max_list_items, 1_000);
}

#[test]
fn quoted_printable_and_base64_parts_decode_to_bytes() {
    let m = mime_related(&[
        (
            "text/html; charset=\"utf-8\"",
            "quoted-printable",
            b"<p class=3D\"x\">caf=C3=A9 and a long =\r\nline</p>",
        ),
        ("image/png", "base64", b"iVBORw0K\r\nGgo="),
        ("text/css", "binary", b"p { color: red }"),
    ]);
    let message = parse(&m, &Caps::default()).expect("parses");
    assert_eq!(message.problems, vec![]);
    assert_eq!(message.header("subject"), Some("A page"));
    assert_eq!(
        message.header("Snapshot-Content-Location"),
        Some("https://example.com/")
    );
    let ids: Vec<&str> = message.parts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["1", "2", "3"]);
    let html = &message.parts[0];
    assert_eq!(html.media_type, "text/html");
    assert_eq!(html.depth, 1);
    assert_eq!(html.transfer_encoding.as_deref(), Some("quoted-printable"));
    assert_eq!(
        html.bytes(),
        Some("<p class=\"x\">café and a long line</p>".as_bytes())
    );
    assert_eq!(html.decoded_len, html.bytes().map_or(0, |b| b.len() as u64));
    assert_eq!(html.content_id.as_deref(), Some("frame-0@mhtml.blink"));
    assert_eq!(
        html.content_location.as_deref(),
        Some("https://example.com/0")
    );
    let png = &message.parts[1];
    assert_eq!(png.bytes(), Some(&b"\x89PNG\r\n\x1a\n"[..]));
    assert_eq!(png.decoded_len, 8);
    assert_eq!(message.parts[2].bytes(), Some(&b"p { color: red }"[..]));
}

#[test]
fn charset_is_reported_not_applied() {
    let m = mime_related(&[("text/html; charset=windows-1252", "8bit", b"caf\xe9")]);
    let message = parse(&m, &Caps::default()).expect("parses");
    let part = &message.parts[0];
    assert_eq!(part.charset.as_deref(), Some("windows-1252"));
    assert_eq!(part.bytes(), Some(&b"caf\xe9"[..]));
}

#[test]
fn folded_parameters_are_read() {
    let m = mime_related(&[(
        "text/html;\r\n charset=\"utf-8\";\r\n\tname*0=\"page\";\r\n name*1=\".html\"",
        "7bit",
        b"<p>x</p>",
    )]);
    let message = parse(&m, &Caps::default()).expect("parses");
    let part = &message.parts[0];
    assert_eq!(part.media_type, "text/html");
    assert_eq!(part.charset.as_deref(), Some("utf-8"));
    assert!(
        part.params
            .contains(&("name".to_string(), "page.html".to_string())),
        "{:?}",
        part.params
    );
}

#[test]
fn caps_cut_both_ways() {
    let leaf: (&str, &str, &[u8]) = ("text/plain", "7bit", b"x");
    let parts = Caps {
        max_parts: 3,
        ..Caps::default()
    };
    let three = parse(&mime_related(&[leaf; 3]), &parts).expect("parses");
    assert_eq!(three.parts.len(), 3);
    assert_eq!(three.problems, vec![]);
    let four = parse(&mime_related(&[leaf; 4]), &parts).expect("parses");
    assert_eq!(four.parts.len(), 3);
    assert_eq!(four.problems, vec![Problem::PartsCut { more: 1 }]);
    assert!(four.parts.iter().all(|p| p.bytes() == Some(&b"x"[..])));

    let depth = Caps {
        max_depth: 2,
        ..Caps::default()
    };
    let two = parse(&nested(2), &depth).expect("parses");
    assert_eq!(two.problems, vec![]);
    assert_eq!(two.parts[0].id, "1.1");
    assert_eq!(two.parts[0].depth, 2);
    assert_eq!(two.parts[0].bytes(), Some(&b"bottom"[..]));
    let three = parse(&nested(3), &depth).expect("parses");
    assert_eq!(
        three.problems,
        vec![Problem::DepthCut {
            part: "1.1".to_string()
        }]
    );
    assert_eq!(three.parts.len(), 1);
    assert_eq!(three.parts[0].bytes(), None);

    let size = Caps {
        max_part_bytes: 10,
        ..Caps::default()
    };
    let ten = parse(
        &mime_related(&[("text/plain", "base64", b"MDEyMzQ1Njc4OQ==")]),
        &size,
    )
    .expect("parses");
    assert_eq!(ten.problems, vec![]);
    assert_eq!(ten.parts[0].bytes(), Some(&b"0123456789"[..]));
    let eleven = parse(
        &mime_related(&[("text/plain", "base64", b"MDEyMzQ1Njc4OWE=")]),
        &size,
    )
    .expect("parses");
    assert_eq!(
        eleven.problems,
        vec![Problem::PartTooLarge {
            part: "1".to_string(),
            size: 11
        }]
    );
    assert_eq!(eleven.parts[0].decoded_len, 11);
    assert_eq!(eleven.parts[0].bytes(), None);
}

#[test]
fn header_cap_cuts_both_ways() {
    let subject = "x".repeat(200);
    let m =
        format!("Subject: {subject}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nbody\r\n")
            .into_bytes();
    let block = m.len() as u64 - "body\r\n".len() as u64;
    let fits = Caps {
        max_header_bytes: block as usize,
        ..Caps::default()
    };
    let read = parse(&m, &fits).expect("parses");
    assert_eq!(read.problems, vec![]);
    assert_eq!(read.parts[0].charset.as_deref(), Some("utf-8"));
    let tight = Caps {
        max_header_bytes: 100,
        ..Caps::default()
    };
    let cut = parse(&m, &tight).expect("parses");
    assert_eq!(
        cut.problems,
        vec![Problem::HeaderTooLarge {
            part: "0".to_string(),
            size: block
        }]
    );
    assert_eq!(cut.header("subject"), None);
    assert_eq!(cut.parts[0].charset, None);
    // The fields past the cap may have held the transfer encoding or a multipart type:
    // the body is not given as if it were decoded.
    assert_eq!(cut.parts[0].bytes(), None);
    assert_eq!(cut.parts[0].decoded_len, 0);
}

#[test]
fn a_cut_part_header_withholds_its_bytes() {
    let mut m = b"Content-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\n".to_vec();
    m.extend_from_slice(format!("X-Pad: {}\r\n", "p".repeat(200)).as_bytes());
    m.extend_from_slice(b"Content-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--B--\r\n");
    let caps = Caps {
        max_header_bytes: 120,
        ..Caps::default()
    };
    let message = parse(&m, &caps).expect("parses");
    assert!(
        matches!(
            message.problems.as_slice(),
            [Problem::HeaderTooLarge { part, .. }] if part == "1"
        ),
        "{:?}",
        message.problems
    );
    assert_eq!(message.parts[0].bytes(), None);
}

#[test]
fn parts_after_the_cut_count_only_real_delimiters() {
    let leaf: (&str, &str, &[u8]) = ("text/plain", "7bit", b"x");
    let mut m = mime_related(&[leaf; 2]);
    let close = m.len() - "------MultipartBoundary--abc------\r\n".len();
    let tail = m.split_off(close);
    // A line that only starts like a delimiter is not one.
    m.extend_from_slice(b"------MultipartBoundary--abc----X\r\nnot a part\r\n");
    m.extend_from_slice(
        b"------MultipartBoundary--abc----\r\nContent-Type: text/plain\r\n\r\ny\r\n",
    );
    m.extend_from_slice(&tail);
    let caps = Caps {
        max_parts: 1,
        ..Caps::default()
    };
    let message = parse(&m, &caps).expect("parses");
    assert_eq!(message.parts.len(), 1);
    assert_eq!(message.problems, vec![Problem::PartsCut { more: 2 }]);
}

#[test]
fn no_headers_is_not_mime() {
    let caps = Caps::default();
    assert_eq!(
        parse(b"just some text\nand more", &caps),
        Err(MimeError::NotMime)
    );
    assert_eq!(parse(b"\r\n\r\nbody only", &caps), Err(MimeError::NotMime));
    assert_eq!(parse(b"", &caps), Err(MimeError::NotMime));
}

#[test]
fn bad_transfer_encodings_are_named() {
    let m = mime_related(&[
        ("image/png", "base64", b"iVBO*Rw0KGgo="),
        ("text/plain", "x-uuencode", b"begin 644 a\n`\nend"),
        ("text/plain", "quoted-printable", b"a=ZZb"),
    ]);
    let message = parse(&m, &Caps::default()).expect("parses");
    assert_eq!(
        message.problems,
        vec![
            Problem::BadTransferEncoding {
                part: "1".to_string()
            },
            Problem::BadTransferEncoding {
                part: "2".to_string()
            },
            Problem::BadTransferEncoding {
                part: "3".to_string()
            },
        ]
    );
    assert_eq!(message.parts[0].bytes(), Some(&b"\x89PNG\r\n\x1a\n"[..]));
    assert_eq!(message.parts[1].bytes(), None);
    assert_eq!(message.parts[2].bytes(), Some(&b"a=ZZb"[..]));
}

#[test]
fn a_single_part_message_is_part_1() {
    let m = b"Content-Type: text/html; charset=utf-8\r\nContent-Language: de\r\n\r\n<p>x</p>";
    let message = parse(m, &Caps::default()).expect("parses");
    assert_eq!(message.parts.len(), 1);
    let part = &message.parts[0];
    assert_eq!((part.id.as_str(), part.depth), ("1", 0));
    assert_eq!(part.content_language.as_deref(), Some("de"));
    assert_eq!(part.bytes(), Some(&b"<p>x</p>"[..]));
}

fn unterminated(size: usize) -> Vec<u8> {
    let mut m = b"Content-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\n\
Content-Type: text/html\r\n\r\n"
        .to_vec();
    while m.len() < size {
        m.extend_from_slice(b"<p>a line of the page that goes on and on</p>\r\n");
    }
    m
}

#[test]
fn a_boundary_that_never_ends_returns_with_a_problem() {
    let caps = Caps::default();
    for size in [1 << 20, 4 << 20] {
        let message = parse(&unterminated(size), &caps).expect("parses");
        assert!(message.problems.contains(&Problem::Unterminated));
        assert_eq!(message.parts.len(), 1);
        assert!(message.parts[0].decoded_len <= caps.max_part_bytes);
    }
}

/// Sibling multiparts split by delimiters in the middle of a line, with the only line
/// delimiter far away at the end (S1 in the A8a report). Unpatched, each sibling read the
/// rest of the input again.
fn sibling_multiparts(parts: usize, filler: usize) -> Vec<u8> {
    let mut m = b"Content-Type: multipart/mixed; boundary=O\n\n--O\n\
Content-Type: multipart/mixed; boundary=X\n\nx--X\n"
        .to_vec();
    for i in 0..parts {
        m.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=Y{i}\n\nx--X\n").as_bytes(),
        );
    }
    for _ in 0..filler / 78 {
        m.extend_from_slice(&[b'a'; 77]);
        m.push(b'\n');
    }
    m.extend_from_slice(b"\n--O--\n");
    m
}

/// The same without any line delimiter (S2): each new boundary was searched to the end.
fn unseen_boundaries(parts: usize, filler: usize) -> Vec<u8> {
    let mut m = b"Content-Type: multipart/mixed; boundary=O\n\nx--O\n".to_vec();
    for i in 0..parts {
        m.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=Z{i}\n\nx--O\n").as_bytes(),
        );
    }
    for _ in 0..filler / 78 {
        m.extend_from_slice(&[b'a'; 77]);
        m.push(b'\n');
    }
    m
}

/// Steps of work for one parse, and whether the search budget cut a multipart.
fn steps_and_cut(input: &[u8], caps: &Caps) -> (u64, bool) {
    let before = work_steps().expect("debug build");
    let message = parse(input, caps).expect("parses");
    let steps = work_steps().expect("debug build") - before;
    let cut = message
        .problems
        .iter()
        .any(|p| matches!(p, Problem::SearchCut { .. }));
    (steps, cut)
}

#[test]
fn boundary_search_work_stays_linear() {
    if work_steps().is_none() {
        return;
    }
    let caps = Caps::default();
    for shape in [sibling_multiparts, unseen_boundaries] {
        let small = shape(2_000, 1 << 20);
        let large = shape(8_000, 4 << 20);
        let (small_steps, small_cut) = steps_and_cut(&small, &caps);
        let (large_steps, large_cut) = steps_and_cut(&large, &caps);
        assert!(small_cut && large_cut, "the search budget was spent");
        // The stated bound: floor + (max_depth + 1 + 4) times the length for the
        // searches, plus one pass of mimeparts' own over the bytes it copies.
        for (steps, len) in [(small_steps, small.len()), (large_steps, large.len())] {
            assert!(
                steps <= caps.min_search_bytes + 10 * len as u64,
                "{steps} {len}"
            );
        }
        let small = small_steps as f64 / small.len() as f64;
        let large = large_steps as f64 / large.len() as f64;
        // The budget is (max_depth + 1) times the input plus the 4 MiB floor; the reads
        // that follow the parse add a few passes. 4 times the input and the parts must not
        // raise the work per byte (it did 4-fold before the fix).
        assert!(small < 16.0 && large < 16.0, "{small} {large}");
        assert!(large < small * 1.5, "{small} {large}");
    }
}

#[test]
fn the_search_floor_keeps_small_messages_whole() {
    if work_steps().is_none() {
        return;
    }
    // 25 siblings each read the 64 KiB filler twice (seek and mid-line search): about
    // 3.3 MiB of searches, far past five times the input but under the 4 MiB floor.
    let input = sibling_multiparts(25, 64 << 10);
    let caps = Caps::default();
    let (steps, cut) = steps_and_cut(&input, &caps);
    assert!(!cut, "under the floor nothing is cut");
    assert!(
        steps > 5 * input.len() as u64,
        "the shape needs the floor: {steps}"
    );
    assert!(steps < caps.min_search_bytes, "{steps}");
    let no_floor = Caps {
        min_search_bytes: 0,
        ..Caps::default()
    };
    assert!(
        steps_and_cut(&input, &no_floor).1,
        "without the floor it is cut"
    );
}

#[test]
fn siblings_under_the_budget_read_as_before() {
    let message = parse(&sibling_multiparts(3, 0), &Caps::default()).expect("parses");
    assert!(
        !message
            .problems
            .iter()
            .any(|p| matches!(p, Problem::SearchCut { .. })),
        "{:?}",
        message.problems
    );
}

#[test]
fn a_search_cut_names_its_offset() {
    let input = sibling_multiparts(40, 64 << 10);
    let caps = Caps {
        min_search_bytes: 0,
        ..Caps::default()
    };
    let message = parse(&input, &caps).expect("parses");
    let cuts: Vec<(&str, u64)> = message
        .problems
        .iter()
        .filter_map(|p| match p {
            Problem::SearchCut { part, offset } => Some((part.as_str(), *offset)),
            _ => None,
        })
        .collect();
    assert!(!cuts.is_empty());
    for (part, offset) in cuts {
        let at = usize::try_from(offset).expect("offset");
        assert!(
            input[at..].starts_with(b"Content-Type: multipart/mixed; boundary=Y"),
            "{part} at {offset}"
        );
    }
}

#[test]
fn total_header_cap_cuts_both_ways() {
    let leaf: (&str, &str, &[u8]) = ("text/plain", "7bit", b"x");
    let m = mime_related(&[leaf; 3]);
    let whole = parse(&m, &Caps::default()).expect("parses");
    assert_eq!(whole.problems, vec![]);
    // The header bytes of the whole message: everything but the bodies and delimiters.
    let body_start = |at: usize| {
        m[at..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map_or(m.len(), |p| at + p + 4)
    };
    let root = body_start(0);
    let mut total = root;
    let mut starts = Vec::new();
    let mut at = root;
    while let Some(p) = m[at..]
        .windows(35)
        .position(|w| w == b"------MultipartBoundary--abc----\r\nC")
    {
        let start = at + p + 34;
        let end = body_start(start);
        starts.push(start);
        total += end - start;
        at = end;
    }
    assert_eq!(starts.len(), 3);
    let fits = Caps {
        max_total_header_bytes: total,
        ..Caps::default()
    };
    let read = parse(&m, &fits).expect("parses");
    assert_eq!(read.problems, vec![]);
    let tight = Caps {
        max_total_header_bytes: total - 10,
        ..Caps::default()
    };
    let cut = parse(&m, &tight).expect("parses");
    assert_eq!(
        cut.problems,
        vec![Problem::HeadersTotalCut {
            part: "3".to_string(),
            offset: starts[2] as u64,
            parts: 1,
            ids: vec!["3".to_string()],
        }]
    );
    assert_eq!(cut.parts[2].bytes(), None);
    assert_eq!(cut.parts[1].bytes(), Some(&b"x"[..]));
}

#[test]
fn a_total_header_cut_lists_the_cut_parts_within_a_bound() {
    let leaf: (&str, &str, &[u8]) = ("text/plain", "7bit", b"x");
    let m = mime_related(&[leaf; 100]);
    // The root block and about one part block fit; every later field is cut.
    let caps = Caps {
        max_total_header_bytes: 400,
        ..Caps::default()
    };
    let message = parse(&m, &caps).expect("parses");
    let [Problem::HeadersTotalCut { parts, ids, .. }] = message.problems.as_slice() else {
        panic!("{:?}", message.problems);
    };
    let cut: Vec<&str> = message
        .parts
        .iter()
        .filter(|p| p.bytes().is_none())
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(*parts, cut.len() as u64);
    assert!(cut.len() > 64, "{}", cut.len());
    assert_eq!(ids.len(), 64);
    assert_eq!(
        ids.iter().map(String::as_str).collect::<Vec<_>>(),
        cut[..64]
    );
}

#[test]
fn a_multipart_cut_by_depth_is_an_attachment_without_bytes() {
    // mail-parser does not tag a multipart past the depth cap as a multipart: it is a leaf
    // in the attachments list, named by its cut and without bytes.
    let caps = Caps {
        max_depth: 1,
        ..Caps::default()
    };
    let message = parse(&nested(3), &caps).expect("parses");
    let cut: Vec<(&str, PartRole, bool)> = message
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.role, p.bytes().is_none()))
        .collect();
    assert_eq!(cut, vec![("1", PartRole::Attachment, true)]);
    assert_eq!(
        message.problems,
        vec![Problem::DepthCut {
            part: "1".to_string()
        }]
    );
}

#[test]
fn decode_charset_knows_the_full_encoding_set() {
    assert_eq!(
        mimeparts::decode_charset("utf-7", b"Hi +AOk-"),
        Some(("Hi \u{e9}".to_string(), false))
    );
    assert_eq!(
        mimeparts::decode_charset(" ISO-8859-1 ", b"caf\xe9"),
        Some(("caf\u{e9}".to_string(), false))
    );
    let (text, malformed) = mimeparts::decode_charset("utf-8", b"a\xffb").expect("known");
    assert_eq!((text.as_str(), malformed), ("a\u{FFFD}b", true));
    assert_eq!(mimeparts::decode_charset("x-unknown-9", b"a"), None);
    assert_eq!(mimeparts::decode_charset("iso-2022-kr", b"a"), None);
}

#[test]
fn decode_charset_keeps_the_labelled_charset_over_a_bom() {
    // Latin-1 over bytes that start like a UTF-16LE byte order mark: Latin-1 text.
    let (text, _) = mimeparts::decode_charset("iso-8859-1", b"\xff\xfeA\x00").expect("known");
    assert_eq!(text, "\u{ff}\u{fe}A\u{0}");
    // Shift_JIS over the same mark: read as Shift_JIS, never as UTF-16 ("A").
    let (text, malformed) =
        mimeparts::decode_charset("shift_jis", b"\xff\xfeA\x00").expect("known");
    assert_ne!(text, "A");
    assert!(text.ends_with("A\u{0}"), "{text:?}");
    assert!(malformed);
    // GBK over a UTF-8 mark: the bytes are GBK, not UTF-8 ("ab").
    let (text, _) = mimeparts::decode_charset("gbk", b"\xef\xbb\xbfab").expect("known");
    assert_ne!(text, "ab");
}

/// RFC 2046 5.1.5: in a `multipart/digest` a part without a `Content-Type` is a
/// `message/rfc822`, not `text/plain`; a part with its own type keeps it. Outside a digest the
/// RFC 2045 default `text/plain` holds.
#[test]
fn digest_parts_default_to_a_mail() {
    let m = b"From: a@example.com\r\nSubject: Digest\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"M\"\r\n\r\n--M\r\n\r\nIntro\r\n--M\r\n\
Content-Type: multipart/digest; boundary=\"D\"\r\n\r\n--D\r\n\r\n\
From: b@example.com\r\nSubject: one\r\n\r\nfirst body\r\n--D\r\n\
Content-Type: text/plain\r\n\r\nnot a mail\r\n--D\r\n\r\n\
From: c@example.com\r\nSubject: two\r\n\r\nsecond body\r\n--D--\r\n--M--\r\n";
    let message = parse(m, &Caps::default()).expect("parses");
    let outer: Vec<(&str, &str)> = message
        .parts
        .iter()
        .filter(|p| p.in_message.is_none())
        .map(|p| (p.id.as_str(), p.media_type.as_str()))
        .collect();
    assert_eq!(
        outer,
        [
            ("1", "text/plain"),
            ("2.1", "message/rfc822"),
            ("2.2", "text/plain"),
            ("2.3", "message/rfc822"),
        ]
    );
}

/// RFC 2046 5.1.5: the `message/rfc822` default holds only for the direct parts of a digest. A
/// `multipart/mixed` inside a digest starts over with the RFC 2045 default, so its typeless
/// part is `text/plain`; the body of a typeless digest message is `text/plain` too.
#[test]
fn a_multipart_inside_a_digest_resets_the_default_type() {
    let m = b"From: a@example.com\r\nSubject: D\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/digest; boundary=\"D\"\r\n\r\n--D\r\n\r\n\
From: b@example.com\r\nSubject: one\r\n\r\nfirst body\r\n--D\r\n\
Content-Type: multipart/mixed; boundary=\"M\"\r\n\r\n--M\r\n\r\nplain in mixed\r\n\
--M--\r\n--D--\r\n";
    let message = parse(m, &Caps::default()).expect("parses");
    let parts: Vec<(&str, &str, Option<&str>)> = message
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.media_type.as_str(), p.multipart.as_deref()))
        .collect();
    assert_eq!(
        parts,
        [
            ("1", "message/rfc822", Some("multipart/digest")),
            ("1.1", "text/plain", None),
            ("2.1", "text/plain", Some("multipart/mixed")),
        ]
    );
}

#[test]
fn a_cut_header_without_content_fields_past_the_cap_keeps_its_body() {
    // The Content fields come first, the long field after them: only that one is cut, so the
    // body reads as the fields that were read say.
    let m = format!(
        "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\
         X-Pad: {}\r\n\r\naGVsbG8=\r\n",
        "p".repeat(300)
    )
    .into_bytes();
    let caps = Caps {
        max_header_bytes: 120,
        ..Caps::default()
    };
    let read = parse(&m, &caps).expect("parses");
    assert!(
        matches!(
            read.problems.as_slice(),
            [Problem::HeaderTooLarge { part, .. }] if part == "0"
        ),
        "{:?}",
        read.problems
    );
    let part = &read.parts[0];
    assert!(part.header_cut && !part.content_cut);
    assert_eq!(part.bytes(), Some(&b"hello"[..]));
    assert_eq!(part.charset.as_deref(), Some("utf-8"));
    // The same block with a Content field past the cap: the body is withheld.
    for field in [
        "Content-Disposition: attachment",
        "content-transfer-encoding : base64",
    ] {
        let m = format!(
            "Content-Type: text/plain\r\nX-Pad: {}\r\n{field}\r\n\r\naGVsbG8=\r\n",
            "p".repeat(300)
        )
        .into_bytes();
        let read = parse(&m, &caps).expect("parses");
        let part = &read.parts[0];
        assert!(part.header_cut && part.content_cut, "{field}");
        assert_eq!(part.bytes(), None, "{field}");
    }
}

/// Each leaf names the multiparts it is inside, outermost first, with their ids and types:
/// a part two levels below a `multipart/alternative` still knows it is in one. A forward's
/// multipart is named by the forward's id.
#[test]
fn leaves_name_their_containers() {
    let mail = b"From: a@example.com\r\n\
Content-Type: multipart/alternative; boundary=A\r\n\r\n\
--A\r\nContent-Type: multipart/mixed; boundary=T\r\n\r\n\
--T\r\nContent-Type: text/plain\r\n\r\nOne.\r\n\
--T\r\nContent-Type: message/rfc822\r\n\r\n\
From: z@example.org\r\nContent-Type: multipart/related; boundary=R\r\n\r\n\
--R\r\nContent-Type: text/html\r\n\r\n<p>In</p>\r\n--R--\r\n\
--T--\r\n\
--A\r\nContent-Type: text/html\r\n\r\n<p>Two.</p>\r\n--A--\r\n";
    let message = parse(mail, &Caps::default()).expect("a message");
    let chain = |id: &str| -> Vec<(String, String)> {
        message
            .parts
            .iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("part {id}"))
            .containers
            .clone()
    };
    let c = |id: &str, t: &str| (id.to_string(), t.to_string());
    assert_eq!(
        chain("1.1"),
        vec![c("", "multipart/alternative"), c("1", "multipart/mixed")]
    );
    assert_eq!(
        chain("1.2.1"),
        vec![
            c("", "multipart/alternative"),
            c("1", "multipart/mixed"),
            c("1.2", "multipart/related"),
        ]
    );
    assert_eq!(chain("2"), vec![c("", "multipart/alternative")]);
}
