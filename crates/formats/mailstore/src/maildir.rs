// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Maildir file and folder names.
//!
//! A Maildir is a folder with `cur/`, `new/` and `tmp/`. A message file is named
//! `<unique>:2,<flags>` in `cur/` and `<unique>` in `new/`; the unique name stays when the
//! flags change or the file moves from `new/` to `cur/` (the Maildir spec). Maildir++ keeps
//! the other mailboxes of an account as `.Name.Child` folders in the Maildir root.

use crate::layout::{DirEntry, is_safe_segment};

/// The separators that start the info part of a Maildir file name: `:2,` from the Maildir
/// spec, and `!2,` as tools write it on file systems that forbid `:`.
const INFO_SEPARATORS: [&str; 2] = [":2,", "!2,"];

/// The unique name of a Maildir message file: the name before the first `:2,` or `!2,`, so a
/// flag change or a move from `new/` to `cur/` keeps it. A name with neither is its own unique
/// name. The first separator counts, so adding flags to any name never changes its unique name.
/// When the part before it would be empty, `.` or `..` (no Maildir writer names a file so), the
/// whole file name is the unique name, so a caller never gets a name that steps out of a folder.
pub fn unique_name(file_name: &str) -> &str {
    let cut = INFO_SEPARATORS
        .iter()
        .filter_map(|sep| file_name.find(sep))
        .min()
        .unwrap_or(file_name.len());
    match &file_name[..cut] {
        "" | "." | ".." => file_name,
        stem => stem,
    }
}

/// A folder is a Maildir when it holds the folders `cur` and `new` (the Maildir spec; `tmp`
/// holds mail still being written, so it is neither needed nor read). Names are compared
/// exactly: Maildir writers use these lowercase names.
pub fn is_maildir(entries: &[DirEntry]) -> bool {
    let has = |name: &str| entries.iter().any(|e| e.dir && e.name == name);
    has("cur") && has("new")
}

/// The mailbox path of a Maildir++ folder: `.Archive.2019` is `["Archive", "2019"]`.
///
/// `None` when the name does not start with `.` or a part is not a safe name: empty (`.`,
/// `..`, `.Archive..2019`, `.Archive.`), only dots, or holding `/`, `\` or NUL. The caller
/// keeps such a folder's name as text instead of guessing a split.
///
/// Dovecot and Courier write names outside printable ASCII in IMAP's modified UTF-7 (RFC 3501
/// section 5.1.3): `.Entw&APw-rfe` is `["Entwürfe"]`, `&-` is `&`. A part is decoded only when
/// it is strictly valid; else it is kept as written, so a UTF-8 name or `R&D-Team` stays.
pub fn maildirpp_path(dir_name: &str) -> Option<Vec<String>> {
    let rest = dir_name.strip_prefix('.')?;
    let parts: Vec<&str> = rest.split('.').collect();
    if !parts.iter().all(|p| is_safe_segment(p)) {
        return None;
    }
    Some(
        parts
            .into_iter()
            .map(|p| decode_modified_utf7(p).unwrap_or_else(|| p.to_string()))
            .collect(),
    )
}

/// Strict IMAP modified UTF-7 (RFC 3501 section 5.1.3). `None` when `s` is not valid: a byte
/// outside printable ASCII, a shift (`&`) without its closing `-`, a letter outside the
/// modified base64 alphabet, bits that do not end in whole UTF-16 units with zero pad bits, a
/// surrogate without its pair, or a decoded printable ASCII or control character (printable
/// ASCII is always written as itself; a control character is no part of a mailbox name).
fn decode_modified_utf7(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c != b'&' {
            if !(0x20..=0x7e).contains(&c) {
                return None;
            }
            out.push(char::from(c));
            i += 1;
            continue;
        }
        let close = i + 1 + b[i + 1..].iter().position(|&x| x == b'-')?;
        let run = &b[i + 1..close];
        if run.is_empty() {
            out.push('&');
        } else {
            decode_shifted(run, &mut out)?;
        }
        i = close + 1;
    }
    Some(out)
}

/// The modified base64 between `&` and `-`, as UTF-16, appended to `out`.
fn decode_shifted(run: &[u8], out: &mut String) -> Option<()> {
    let mut units: Vec<u16> = Vec::with_capacity(run.len() * 6 / 16);
    // Fewer than 16 bits wait in `acc`, so the shift by 6 never overflows a u32.
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &c in run {
        acc = (acc << 6) | modified_base64(c)?;
        bits += 6;
        if bits >= 16 {
            bits -= 16;
            units.push(u16::try_from(acc >> bits).ok()?);
            acc &= (1 << bits) - 1;
        }
    }
    // What is left must be pad: fewer than 6 bits, all zero.
    if bits >= 6 || acc != 0 || units.is_empty() {
        return None;
    }
    for ch in char::decode_utf16(units) {
        let ch = ch.ok()?;
        if (' '..='~').contains(&ch) || ch.is_control() {
            return None;
        }
        out.push(ch);
    }
    Some(())
}

/// The value of one letter of modified base64: RFC 2045's alphabet with `,` for `/`.
fn modified_base64(c: u8) -> Option<u32> {
    let v = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b',' => 63,
        _ => return None,
    };
    Some(u32::from(v))
}
