// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Charset labels in header fields that mail-parser cannot decode. mail-parser reads an
//! encoded word or an RFC 2231 value with an unknown label as UTF-8, and one with a label
//! that WHATWG maps to the replacement encoding as a single U+FFFD. Neither is said in its
//! result, so the raw field values are scanned for their labels here.

use mail_parser::Charset;

/// The longest label kept in a problem, in bytes. 64: the longest IANA charset name has 45
/// characters (mail-parser looks labels up by their first 45 bytes), so a longer label is
/// crafted, and the problem that names it stays short.
const MAX_LABEL: usize = 64;

/// What [`scan`] found in one raw field value.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// The first label that cannot be decoded, cut to [`MAX_LABEL`] bytes.
    pub first: Option<String>,
    /// Whether a label maps to the replacement encoding: decoded, its text would be lost.
    pub replacement: bool,
}

/// A byte of a charset label as senders write it (RFC 2978 names, MIME token characters
/// without the delimiters of encoded words and RFC 2231 values).
fn label_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'+')
}

/// The end of the label that starts at `from`.
fn label_end(raw: &[u8], from: usize) -> usize {
    let mut end = from;
    while raw.get(end).copied().is_some_and(label_byte) {
        end += 1;
    }
    end
}

/// Finds the charset labels of RFC 2047 encoded words (`=?label?B?` or `=?label*lang?Q?`)
/// and RFC 2231 values (`param*=label'lang'...`, `param*0*=label'...`) in a raw field
/// value. Each byte is read a bounded number of times: labels hold neither `=`, `?` nor
/// `*`, so no two labels overlap.
pub(crate) fn scan(raw: &[u8]) -> Scan {
    let mut found = Scan::default();
    let mut at = 0;
    while at + 1 < raw.len() {
        let start = at + 2;
        let label = match (raw[at], raw[at + 1]) {
            (b'=', b'?') => {
                let end = label_end(raw, start);
                // An RFC 2231 language after `*`, then `?B?` or `?Q?`.
                let mut tail = end;
                if raw.get(tail) == Some(&b'*') {
                    tail = label_end(raw, tail + 1);
                }
                let word = raw.get(tail) == Some(&b'?')
                    && matches!(raw.get(tail + 1), Some(b'B' | b'b' | b'Q' | b'q'))
                    && raw.get(tail + 2) == Some(&b'?');
                at = end.max(at + 1);
                word.then(|| &raw[start..end])
            }
            (b'*', b'=') => {
                let mut from = start;
                while matches!(raw.get(from), Some(b' ' | b'\t' | b'"')) {
                    from += 1;
                }
                let end = label_end(raw, from);
                at = end.max(at + 1);
                (raw.get(end) == Some(&b'\'')).then(|| &raw[from..end])
            }
            _ => {
                at += 1;
                None
            }
        };
        let Some(label) = label.filter(|l| !l.is_empty()) else {
            continue;
        };
        let replacement = match Charset::from_label(label) {
            Some(Charset::Replacement) => true,
            Some(_) => continue,
            None => false,
        };
        found.replacement |= replacement;
        if found.first.is_none() {
            let kept = &label[..label.len().min(MAX_LABEL)];
            found.first = Some(String::from_utf8_lossy(kept).into_owned());
        }
    }
    found
}

/// The value of parameter `name` in a raw `Content-Type` or `Content-Disposition` value,
/// as written: unquoted, RFC 2231 pieces joined in their order, nothing decoded. Each
/// written form is a candidate (`name=`, `name*=`, the joined `name*0*=`...); the first
/// that `keep` accepts is given.
pub(crate) fn raw_param(raw: &str, name: &str, keep: impl Fn(&str) -> bool) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    let mut pieces: Vec<(u32, String)> = Vec::new();
    for segment in split_params(raw).into_iter().skip(1) {
        let Some((key, value)) = segment.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = unquote(value.trim());
        let Some(rest) = key.strip_prefix(name) else {
            continue;
        };
        match rest {
            "" => plain = plain.or(Some(value)),
            "*" => extended = extended.or(Some(value)),
            _ => {
                let index = rest
                    .strip_prefix('*')
                    .map(|r| r.strip_suffix('*').unwrap_or(r));
                if let Some(index) = index.and_then(|i| i.parse::<u32>().ok()) {
                    pieces.push((index, value));
                }
            }
        }
    }
    pieces.sort_by_key(|(index, _)| *index);
    let joined = (!pieces.is_empty()).then(|| pieces.into_iter().map(|(_, v)| v).collect());
    [plain, extended, joined]
        .into_iter()
        .flatten()
        .find(|candidate| keep(candidate))
}

/// The `;`-separated pieces of a raw parameter list, `;` inside quotes not counted.
fn split_params(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (at, c) in raw.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&raw[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(&raw[start..]);
    out
}

/// A quoted string without its quotes and escapes; other values as they are.
fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut escaped = false;
    for c in inner.chars() {
        if c == '\\' && !escaped {
            escaped = true;
        } else {
            out.push(c);
            escaped = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{MAX_LABEL, raw_param, scan};

    #[test]
    fn labels_are_found_in_both_forms() {
        assert_eq!(scan(b"=?x-bogus?Q?a?=").first.as_deref(), Some("x-bogus"));
        assert_eq!(
            scan(b"=?x-bogus*en?Q?a?=").first.as_deref(),
            Some("x-bogus")
        );
        assert_eq!(
            scan(b"attachment; filename*=x-bogus''a").first.as_deref(),
            Some("x-bogus")
        );
        assert!(scan(b"=?iso-2022-kr?Q?a?=").replacement);
        // Known labels, an empty RFC 2231 charset and text that is no encoded word.
        assert!(scan(b"=?utf-8?B?YQ==?= =?ISO-8859-1?q?a?=").first.is_none());
        assert!(scan(b"filename*=''a; x*1*=%27").first.is_none());
        assert!(scan(b"=?x-bogus? not a word").first.is_none());
    }

    #[test]
    fn a_long_label_is_cut_in_the_problem() {
        let long = "x".repeat(MAX_LABEL + 1);
        let found = scan(format!("=?{long}?Q?a?=").as_bytes());
        assert_eq!(found.first.map(|l| l.len()), Some(MAX_LABEL));
        let fits = "x".repeat(MAX_LABEL);
        let found = scan(format!("=?{fits}?Q?a?=").as_bytes());
        assert_eq!(found.first.map(|l| l.len()), Some(MAX_LABEL));
    }

    #[test]
    fn raw_params_are_unquoted_and_joined() {
        let raw = r#"attachment; x="a;b"; filename*1*=.pdf; filename*0*=hz''abc"#;
        assert_eq!(
            raw_param(raw, "filename", |_| true).as_deref(),
            Some("hz''abc.pdf")
        );
        assert_eq!(raw_param(raw, "x", |_| true).as_deref(), Some("a;b"));
        assert_eq!(raw_param(raw, "name", |_| true), None);
        let raw = r#"application/pdf; name="=?iso-2022-kr?Q?a\"b?=""#;
        assert_eq!(
            raw_param(raw, "name", |_| true).as_deref(),
            Some(r#"=?iso-2022-kr?Q?a"b?="#)
        );
    }
}
