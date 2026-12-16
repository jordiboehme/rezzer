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
/// spec, and the forms tools write on file systems that forbid `:`: `!2,`, and `;2,` (the
/// `FieldDelimiter` default of mbsync on Windows, mbsync(1)).
pub const INFO_SEPARATORS: [&str; 3] = [":2,", "!2,", ";2,"];

/// The unique name of a Maildir message file: the name before the first separator of
/// [`INFO_SEPARATORS`], so a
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

/// A folder may be a Maildir when it holds the folders `cur`, `new` and `tmp` (the Maildir
/// spec: every writer makes all three, `tmp` for mail still being written). Two folders named
/// `cur` and `new` alone are no evidence: a project can have them. Names are compared exactly
/// (Maildir writers use these lowercase names), and only folders count: the caller lists a
/// symbolic link as no folder. This looks at names only; a caller that can read the files
/// checks them too (most should have [`is_maildir_name`]'s form or a mail header).
pub fn is_maildir(entries: &[DirEntry]) -> bool {
    let has = |name: &str| entries.iter().any(|e| e.dir && e.name == name);
    has("cur") && has("new") && has("tmp")
}

/// Whether `file_name` has the form Maildir writers give message files: `<time>.<unique>.<host>`
/// (the Maildir spec: a decimal Unix time of 9 to 11 digits, then at least two more non-empty
/// parts), with or without
/// the info part, or any name with an info part (one of [`INFO_SEPARATORS`] after a non-empty
/// stem), as
/// writers differ in the unique part but all add the info part in `cur/`. A file name of a
/// project (`notes.txt`, `2024.csv`) has neither.
pub fn is_maildir_name(file_name: &str) -> bool {
    let stem = unique_name(file_name);
    let has_info = stem.len() < file_name.len();
    let parts: Vec<&str> = stem.split('.').collect();
    // The time is a Unix time in seconds: 9 digits from 1973 on (10 today, 11 from the year
    // 2286 to 5138). A date or a version (`2024.01.csv`, `1.2.3`) has fewer, and a date-time
    // stamp (`20240101123456`, 14 digits) has more.
    let form = parts.len() >= 3
        && (9..=11).contains(&parts[0].len())
        && parts[0].bytes().all(|b| b.is_ascii_digit())
        && parts.iter().all(|p| !p.is_empty());
    form || has_info
}

/// Whether `name`, a file at the top of a Maildir, is one the mail programs write there and
/// no message: Dovecot's index, cache, log, uid and keyword files (`dovecot.*`, `dovecot-*`),
/// Courier's (`courierimap*`, `courierpop3d*`), Maildir++'s `maildirfolder` and `maildirsize`,
/// the `subscriptions` list, and mbsync's (isync's) state files. Any other file is no file of
/// a mail program.
pub fn is_maildir_program_file(name: &str) -> bool {
    const EXACT: [&str; 5] = [
        "maildirfolder",
        "maildirsize",
        "subscriptions",
        ".uidvalidity",
        ".isyncuidmap.db",
    ];
    const PREFIXES: [&str; 5] = [
        "dovecot.",
        "dovecot-",
        "courierimap",
        "courierpop3d",
        ".mbsyncstate",
    ];
    EXACT.contains(&name) || PREFIXES.iter().any(|p| name.starts_with(p))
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
