// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The save records a page carries in its first bytes: the `saved from url` comment of a
//! browser save and the SingleFile banner.
//!
//! The scan reads bytes before the page is decoded, so it works on ASCII-compatible bytes
//! only. A page in UTF-16 says nothing here (its comments do not show as `<!--` bytes); the
//! caller decodes first when it wants them. The window is counted from the first byte, a
//! byte order mark included.

use crate::encoding::find;

/// Bytes scanned for comments. Reason: the SingleFile banner follows the doctype and the
/// `html` start tag, a few hundred bytes in; 4 KiB leaves room for a long license comment
/// before it and keeps the scan far below the cost of parsing.
const WINDOW: usize = 4096;

/// A `saved from url` comment counts only when it starts before this byte. Reason: Microsoft's
/// rule for the Mark of the Web; a later comment is page content, not a save record.
const SAVED_FROM_START: usize = 2048;

/// Longest address kept. Reason: 2,048 bytes is the limit older browsers set for an address
/// (2,083 in Internet Explorer) and above what real page addresses with tracking queries reach;
/// a longer one is dropped, not cut, because a cut address is a wrong address.
const MAX_URL_BYTES: usize = 2048;

/// Longest save date kept, as written. Reason: the date SingleFile writes is JavaScript's
/// `Date.toString()`, about 70 bytes even with a long time zone name; 128 leaves room.
const MAX_DATE_BYTES: usize = 128;

/// What the first bytes of a page say about how it was saved.
///
/// The strings are data from the file, raw: quotes, `<`, `>`, `\`, Unicode line separators and
/// bidirectional controls can be in an address, so every writer escapes them. The digits of
/// `(NNNN)` in a saved-from comment are not checked: many tools write a wrong number, and a
/// mismatch is no sign the address is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Provenance {
    /// The address of a `<!-- saved from url=(NNNN)https://... -->` comment (`http` or
    /// `https` only, userinfo removed, otherwise as written). Only the first such comment
    /// counts, and only when it starts in the first 2,048 bytes.
    pub saved_from: Option<String>,
    /// The SingleFile banner comment, when one starts in the first 4 KiB and ends there.
    pub singlefile: Option<SingleFile>,
}

/// The lines of a SingleFile banner (`Page saved with SingleFile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleFile {
    /// The `url:` line (`http` or `https` only, userinfo removed).
    pub url: Option<String>,
    /// The `saved date:` line as written (no date parsing).
    pub date: Option<String>,
}

/// Scans the first 4 KiB of `bytes` for the save records. Never panics.
pub fn provenance(bytes: &[u8]) -> Provenance {
    let mut out = Provenance::default();
    // UTF-16 with a mark: the comments are not ASCII bytes. Without a mark the `<!--` bytes
    // do not occur at all (a NUL sits between the characters).
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return out;
    }
    let w = &bytes[..bytes.len().min(WINDOW)];
    let mut saved_seen = false;
    let mut pos = 0;
    while let Some(n) = find(&w[pos..], b"<!--") {
        let start = pos + n;
        let body_start = start + 4;
        // The HTML tokenizer ends `<!-->` and `<!--->` at once (an empty comment) and a
        // comment at `-->` or `--!>`.
        let (body, next) = if w[body_start..].starts_with(b">") {
            (&w[..0], body_start + 1)
        } else if w[body_start..].starts_with(b"->") {
            (&w[..0], body_start + 2)
        } else {
            let end = match (
                find(&w[body_start..], b"-->"),
                find(&w[body_start..], b"--!>"),
            ) {
                (Some(a), Some(b)) if b < a => Some((b, 4)),
                (Some(a), _) => Some((a, 3)),
                (None, Some(b)) => Some((b, 4)),
                (None, None) => None,
            };
            let Some((len, close)) = end else {
                break;
            };
            (&w[body_start..body_start + len], body_start + len + close)
        };
        pos = next;
        if !saved_seen
            && start < SAVED_FROM_START
            && let Some(rest) = saved_from_body(body)
        {
            saved_seen = true;
            out.saved_from = clean_url(rest);
        } else if out.singlefile.is_none() && contains_ci(body, b"Page saved with SingleFile") {
            out.singlefile = Some(banner(body));
        }
        if saved_seen && out.singlefile.is_some() {
            break;
        }
    }
    out
}

/// The text after `saved from url=(digits)` in a comment body, if it is that comment.
fn saved_from_body(body: &[u8]) -> Option<&[u8]> {
    let b = body.trim_ascii_start();
    let key = b"saved from url=(";
    if b.len() < key.len() || !b[..key.len()].eq_ignore_ascii_case(key) {
        return None;
    }
    let b = &b[key.len()..];
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || b.get(digits) != Some(&b')') {
        return None;
    }
    Some(&b[digits + 1..])
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn banner(body: &[u8]) -> SingleFile {
    let mut f = SingleFile {
        url: None,
        date: None,
    };
    for line in body.split(|&c| c == b'\n') {
        let line = line.trim_ascii();
        if let Some(v) = line.strip_prefix(b"url:") {
            if f.url.is_none() {
                f.url = clean_url(v);
            }
        } else if let Some(v) = line.strip_prefix(b"saved date:")
            && f.date.is_none()
        {
            let v = v.trim_ascii();
            if v.len() <= MAX_DATE_BYTES && !v.iter().any(|c| c.is_ascii_control()) {
                f.date = std::str::from_utf8(v)
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
        }
    }
    f
}

/// An `http` or `https` address from file bytes, ending at the first white space, with the
/// userinfo removed and nothing else changed. `None` for any other scheme, an empty host, a
/// control or non-UTF-8 byte, or an address over [`MAX_URL_BYTES`].
fn clean_url(raw: &[u8]) -> Option<String> {
    let raw = raw.trim_ascii_start();
    let end = raw
        .iter()
        .position(|c| c.is_ascii_whitespace())
        .unwrap_or(raw.len());
    let raw = &raw[..end];
    if raw.len() > MAX_URL_BYTES || raw.iter().any(|c| c.is_ascii_control()) {
        return None;
    }
    let s = std::str::from_utf8(raw).ok()?;
    // Compared as bytes: a multi-byte character may sit at any offset of the address.
    let scheme_len = if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return None;
    };
    // The scheme is ASCII, so `scheme_len` is a character boundary.
    let rest = &s[scheme_len..];
    let auth_end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(auth_end);
    // A browser reads `\` as `/` in an http(s) address, so the host it uses is not the one a
    // plain read gives: such an address is dropped.
    if tail.starts_with('\\') {
        return None;
    }
    let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    if host.is_empty() || host.starts_with(':') {
        return None;
    }
    Some(format!("{}{host}{tail}", &s[..scheme_len]))
}
