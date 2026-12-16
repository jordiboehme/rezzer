// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! emlx framing and the partial attachment path. Every file is built in code.

use mailstore::{
    EMLX_COUNT_LINE_BYTES, Emlx, EmlxError, emlx_count_line, parse_emlx, partial_part_path,
};

const MESSAGE: &[u8] = b"From: a@example.com\r\nSubject: Hi\r\n\r\nBody\r\n";
const PLIST: &[u8] = b"<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict/></plist>\n";

fn emlx(count_line: &str, message: &[u8], tail: &[u8]) -> Vec<u8> {
    let mut out = count_line.as_bytes().to_vec();
    out.extend_from_slice(message);
    out.extend_from_slice(tail);
    out
}

#[test]
fn emlx_count_line_frames_the_message() {
    let mut message = MESSAGE.to_vec();
    message.resize(1234, b'x');
    let bytes = emlx("1234\n", &message, PLIST);
    let got = parse_emlx(&bytes, "1234.emlx").expect("framed");
    assert_eq!(
        got,
        Emlx {
            message: 5..1239,
            plist: Some(1239..1239 + PLIST.len()),
            partial: false,
        }
    );
    assert_eq!(&bytes[got.message.clone()], &message[..]);
    assert_eq!(&bytes[got.plist.expect("tail")], PLIST);
}

#[test]
fn apple_padding_and_crlf_around_the_count_are_allowed() {
    let n = MESSAGE.len();
    for line in [
        format!("{n}        \n"),
        format!("  {n}\n"),
        format!("{n}\r\n"),
        format!("{n}   \r\n"),
    ] {
        let bytes = emlx(&line, MESSAGE, PLIST);
        let got = parse_emlx(&bytes, "1.emlx").expect(&line);
        assert_eq!(&bytes[got.message], MESSAGE, "{line:?}");
    }
}

#[test]
fn message_up_to_the_end_has_no_plist() {
    let n = MESSAGE.len();
    let bytes = emlx(&format!("{n}\n"), MESSAGE, b"");
    let got = parse_emlx(&bytes, "1.emlx").expect("framed");
    assert_eq!(got.message.end, bytes.len());
    assert_eq!(got.plist, None);
}

#[test]
fn zero_count_gives_an_empty_message() {
    let bytes = emlx("0\n", b"", PLIST);
    let got = parse_emlx(&bytes, "1.emlx").expect("framed");
    assert_eq!(got.message, 2..2);
    assert_eq!(got.plist, Some(2..2 + PLIST.len()));
}

#[test]
fn emlx_count_past_end_is_an_error() {
    let n = MESSAGE.len();
    // Exactly the bytes left is fine, one more is an error: never a silent cut.
    let exact = emlx(&format!("{n}\n"), MESSAGE, b"");
    assert!(parse_emlx(&exact, "1.emlx").is_ok());
    let over = emlx(&format!("{}\n", n + 1), MESSAGE, b"");
    assert_eq!(
        parse_emlx(&over, "1.emlx"),
        Err(EmlxError::CountPastEnd {
            declared: n as u64 + 1,
            available: n as u64,
        })
    );
    let huge = emlx("18446744073709551615\n", MESSAGE, b"");
    assert_eq!(
        parse_emlx(&huge, "1.emlx"),
        Err(EmlxError::CountPastEnd {
            declared: u64::MAX,
            available: n as u64,
        })
    );
}

#[test]
fn a_line_that_is_no_count_is_an_error() {
    for bytes in [
        &b""[..],
        b"1234",
        b"\nFrom: a@example.com\r\n",
        b"   \n",
        b"+12\nab",
        b"-1\nab",
        b"12a\nab",
        b"1 2\nab",
        b"From: a@example.com\r\n\r\nBody\r\n",
        // 25 digits: more than u64 holds.
        b"1234567890123456789012345\nab",
        "\u{0661}\nab".as_bytes(),
    ] {
        assert_eq!(
            parse_emlx(bytes, "1.emlx"),
            Err(EmlxError::NoCountLine),
            "{:?}",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn partial_emlx_is_marked_by_name() {
    let n = MESSAGE.len();
    let bytes = emlx(&format!("{n}\n"), MESSAGE, PLIST);
    assert!(
        parse_emlx(&bytes, "77.partial.emlx")
            .expect("framed")
            .partial
    );
    assert!(
        parse_emlx(&bytes, "77.PARTIAL.EMLX")
            .expect("framed")
            .partial
    );
    assert!(!parse_emlx(&bytes, "77.emlx").expect("framed").partial);
    assert!(!parse_emlx(&bytes, "partial.emlx").expect("framed").partial);
}

#[test]
fn partial_part_path_names_the_attachment_folder() {
    assert_eq!(
        partial_part_path("77", "2"),
        Some(["Attachments".to_string(), "77".to_string(), "2".to_string()])
    );
    assert_eq!(
        partial_part_path("77", "1.2"),
        Some([
            "Attachments".to_string(),
            "77".to_string(),
            "1.2".to_string()
        ])
    );
}

#[test]
fn partial_part_path_rejects_unsafe_segments() {
    for bad in ["", ".", "..", "...", "a/b", "a\\b", "a\0b", "/", "../x"] {
        assert_eq!(partial_part_path(bad, "2"), None, "stem {bad:?}");
        assert_eq!(partial_part_path("77", bad), None, "part {bad:?}");
    }
    // Dots inside a name are text, not a step up.
    assert!(partial_part_path("a..b", ".2").is_some());
}

/// A count line, its LF included, fits in [`EMLX_COUNT_LINE_BYTES`]: one byte more of padding
/// and it is no count line, for every caller (the walk reads only that many bytes for it).
#[test]
fn a_count_line_past_its_bound_is_no_count_line() {
    let n = MESSAGE.len();
    let digits = n.to_string().len();
    let fits = format!("{}{n}\n", " ".repeat(EMLX_COUNT_LINE_BYTES - 1 - digits));
    assert_eq!(fits.len(), EMLX_COUNT_LINE_BYTES);
    let bytes = emlx(&fits, MESSAGE, PLIST);
    let got = parse_emlx(&bytes, "1.emlx").expect("framed");
    assert_eq!(&bytes[got.message], MESSAGE);
    assert_eq!(
        emlx_count_line(&bytes[..EMLX_COUNT_LINE_BYTES]),
        emlx_count_line(&bytes)
    );
    let wide = format!(" {fits}");
    let bytes = emlx(&wide, MESSAGE, PLIST);
    assert_eq!(parse_emlx(&bytes, "1.emlx"), Err(EmlxError::NoCountLine));
    assert_eq!(emlx_count_line(&bytes), None);
    // Padding after the digits counts too.
    let wide = format!("{n}{}\n", " ".repeat(EMLX_COUNT_LINE_BYTES));
    assert_eq!(emlx_count_line(wide.as_bytes()), None);
}
