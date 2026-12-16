// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Quoted-printable bodies (RFC 2045 section 6.7).
//!
//! One walk serves both the length and the bytes, so the length checked against the part
//! cap before decoding is the length of what decoding writes.
//!
//! - `=` and two hex digits is one byte; lowercase digits are read too (RFC 2045 6.7 (1)
//!   asks a robust decoder to accept them).
//! - `=` at the end of a line, after any trailing white space, is a soft line break: the
//!   `=` and the line break go.
//! - White space at the end of a line is removed (rule 3: a gateway may have added it).
//! - `=` followed by anything else is kept as written and marks the body as malformed.
//! - Line breaks (`\r\n` or `\n`) are kept as written.

/// Walks `input` and hands each piece of decoded output to `out`. Returns whether the
/// body was malformed (an `=` that starts no escape and no soft line break).
fn walk(input: &[u8], mut out: impl FnMut(&[u8])) -> bool {
    let mut malformed = false;
    let mut rest = input;
    while !rest.is_empty() {
        let (line, ending, tail) = match memchr(b'\n', rest) {
            Some(at) => {
                let (line, tail) = rest.split_at(at + 1);
                let body = &line[..at];
                match body.strip_suffix(b"\r") {
                    Some(body) => (body, &line[at - 1..], tail),
                    None => (body, &line[at..], tail),
                }
            }
            None => (rest, &rest[rest.len()..], &rest[rest.len()..]),
        };
        rest = tail;
        crate::work::add(line.len() as u64 + ending.len() as u64);
        let line = trim_end_blank(line);
        let (line, soft) = match line.strip_suffix(b"=") {
            Some(line) => (line, true),
            None => (line, false),
        };
        malformed |= decode_line(line, &mut out);
        if !soft {
            out(ending);
        }
    }
    malformed
}

fn trim_end_blank(line: &[u8]) -> &[u8] {
    let keep = line
        .iter()
        .rposition(|&b| b != b' ' && b != b'\t')
        .map_or(0, |at| at + 1);
    &line[..keep]
}

fn decode_line(line: &[u8], out: &mut impl FnMut(&[u8])) -> bool {
    let mut malformed = false;
    let mut rest = line;
    while let Some(at) = memchr(b'=', rest) {
        out(&rest[..at]);
        let after = &rest[at + 1..];
        match (
            after.first().copied().and_then(hex),
            after.get(1).copied().and_then(hex),
        ) {
            (Some(high), Some(low)) => {
                out(&[high << 4 | low]);
                rest = &after[2..];
            }
            _ => {
                out(b"=");
                malformed = true;
                rest = after;
            }
        }
    }
    out(rest);
    malformed
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

/// The decoded length of `input` and whether it is malformed, without decoding it.
pub(crate) fn measure(input: &[u8]) -> (u64, bool) {
    let mut len = 0u64;
    let malformed = walk(input, |piece| len += piece.len() as u64);
    (len, malformed)
}

/// Decodes `input` into a buffer of `len` bytes, the length [`measure`] gave.
pub(crate) fn decode(input: &[u8], len: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    walk(input, |piece| out.extend_from_slice(piece));
    out
}

#[cfg(test)]
mod tests {
    use super::{decode, measure};

    fn qp(input: &[u8]) -> (Vec<u8>, bool) {
        let (len, malformed) = measure(input);
        let out = decode(input, len);
        assert_eq!(out.len() as u64, len, "measure and decode agree");
        (out, malformed)
    }

    #[test]
    fn escapes_decode() {
        assert_eq!(qp(b"caf=C3=A9"), (b"caf\xc3\xa9".to_vec(), false));
        assert_eq!(qp(b"caf=c3=a9"), (b"caf\xc3\xa9".to_vec(), false));
        assert_eq!(qp(b"a=3D=3Db"), (b"a==b".to_vec(), false));
    }

    #[test]
    fn soft_line_breaks_join_lines() {
        assert_eq!(
            qp(b"long =\r\nline\r\n"),
            (b"long line\r\n".to_vec(), false)
        );
        assert_eq!(qp(b"long =\nline"), (b"long line".to_vec(), false));
        assert_eq!(qp(b"tail= \t\nnext"), (b"tailnext".to_vec(), false));
        assert_eq!(qp(b"end="), (b"end".to_vec(), false));
    }

    #[test]
    fn hard_line_breaks_stay_as_written() {
        assert_eq!(qp(b"a\r\nb\nc"), (b"a\r\nb\nc".to_vec(), false));
    }

    #[test]
    fn trailing_white_space_is_removed() {
        assert_eq!(
            qp(b"word  \t\r\nnext \n"),
            (b"word\r\nnext\n".to_vec(), false)
        );
        assert_eq!(qp(b"keep=20\n"), (b"keep \n".to_vec(), false));
    }

    #[test]
    fn a_bad_escape_is_kept_and_marked() {
        assert_eq!(qp(b"a=G1b"), (b"a=G1b".to_vec(), true));
        assert_eq!(qp(b"a=4"), (b"a=4".to_vec(), true));
        assert_eq!(qp(b"x=\xffy"), (b"x=\xffy".to_vec(), true));
        assert_eq!(qp(b"=4\n"), (b"=4\n".to_vec(), true));
    }

    #[test]
    fn empty_and_bare_cr() {
        assert_eq!(qp(b""), (Vec::new(), false));
        assert_eq!(qp(b"a\rb"), (b"a\rb".to_vec(), false));
    }
}
