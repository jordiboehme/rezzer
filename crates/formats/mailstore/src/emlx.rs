// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Framing of Apple Mail `.emlx` files.
//!
//! An `.emlx` file is a line with the byte count of the message in ASCII digits, the RFC 5322
//! message of exactly that many bytes, then an XML property list with Apple Mail's flags. The
//! plist is never read here: its bytes change when a flag changes, the message does not. A
//! `.partial.emlx` holds the message without the bodies of its large attachments; Apple Mail
//! keeps those in `Attachments/<stem>/<part>/` next to the `Messages/` folder
//! ([`partial_part_path`]).

use crate::layout::is_safe_segment;
use std::ops::Range;

/// Where the parts of one `.emlx` file are in its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emlx {
    /// The RFC 5322 message: the bytes after the count line, as many as the count says.
    pub message: Range<usize>,
    /// The bytes after the message (Apple Mail's plist), `None` when the message ends at the
    /// end of the file. Never interpreted.
    pub plist: Option<Range<usize>>,
    /// The file name ends in `.partial.emlx`: attachment bodies are stored outside the file.
    pub partial: bool,
}

/// Why the bytes are no `.emlx` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmlxError {
    /// The first line is not a byte count: no line end, no digits, a sign, another character,
    /// or more digits than a `u64` holds.
    NoCountLine,
    /// The count asks for more bytes than follow the count line. The message is not cut to fit:
    /// a cut message is a wrong value.
    CountPastEnd {
        /// The count as written.
        declared: u64,
        /// The bytes after the count line.
        available: u64,
    },
}

/// The most bytes a count line takes, its LF included. Apple Mail pads the count to about ten
/// characters; a longer line is no count line Apple Mail writes. One bound for every caller,
/// so a reader that looks only at a file's first bytes for the count (the walk of a folder)
/// and one that has the whole file frame the same files.
pub const EMLX_COUNT_LINE_BYTES: usize = 64;

/// The suffix Apple Mail gives a message whose attachment bodies are stored outside it.
const PARTIAL_SUFFIX: &str = ".partial.emlx";

/// Frames an `.emlx` file. `file_name` is the name from the folder listing; only its suffix is
/// looked at (ASCII case is ignored, since APFS ignores it too).
///
/// The count line is optional spaces, ASCII digits, optional spaces and CRs, then LF, in at
/// most [`EMLX_COUNT_LINE_BYTES`] bytes. Apple Mail pads the count with spaces. A leading `+` or `-` is no count.
pub fn parse_emlx(bytes: &[u8], file_name: &str) -> Result<Emlx, EmlxError> {
    let (declared, start) = count_line(bytes).ok_or(EmlxError::NoCountLine)?;
    let left = bytes.len() - start;
    let available = u64::try_from(left).unwrap_or(u64::MAX);
    let len = match usize::try_from(declared) {
        Ok(len) if declared <= available => len,
        _ => {
            return Err(EmlxError::CountPastEnd {
                declared,
                available,
            });
        }
    };
    // len <= left, so start + len <= bytes.len() and cannot overflow.
    let end = start + len;
    let plist = (end < bytes.len()).then_some(end..bytes.len());
    Ok(Emlx {
        message: start..end,
        plist,
        partial: has_partial_suffix(file_name),
    })
}

/// The byte count of the count line `bytes` start with, and the offset of the first byte
/// after its LF: `None` when `bytes` do not start with a count line (digits, after optional
/// spaces, before optional spaces or CR and an LF). What [`parse_emlx`] frames by; a caller
/// that reads the file in pieces finds the count with it first.
pub fn emlx_count_line(bytes: &[u8]) -> Option<(u64, usize)> {
    count_line(bytes)
}

/// True when `after` (what follows a counted message) starts like Apple Mail's property list:
/// XML (`<?xml`, `<!DOCTYPE plist`, `<plist`) or `bplist00`, after any white space. Only
/// white space is no cut either: a line end after the message.
pub fn plist_follows(after: &[u8]) -> bool {
    let start = after
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(after.len());
    let rest = &after[start..];
    rest.is_empty()
        || [&b"<?xml"[..], b"<!DOCTYPE plist", b"<plist", b"bplist00"]
            .iter()
            .any(|p| rest.starts_with(p))
}

/// The count and the offset of the first byte after the count line's LF.
fn count_line(bytes: &[u8]) -> Option<(u64, usize)> {
    let bytes = &bytes[..bytes.len().min(EMLX_COUNT_LINE_BYTES)];
    let mut i = 0;
    while bytes.get(i) == Some(&b' ') {
        i += 1;
    }
    let digits_start = i;
    let mut count: u64 = 0;
    while let Some(b) = bytes.get(i).filter(|b| b.is_ascii_digit()) {
        count = count.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    while matches!(bytes.get(i), Some(b' ' | b'\r')) {
        i += 1;
    }
    (bytes.get(i) == Some(&b'\n')).then_some((count, i + 1))
}

fn has_partial_suffix(file_name: &str) -> bool {
    let name = file_name.as_bytes();
    let suffix = PARTIAL_SUFFIX.as_bytes();
    // A name that is only the suffix has no stem: no message of Apple Mail is named so.
    name.len() > suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The folder where Apple Mail keeps the body of part `part_id` of the partial message
/// `message_stem` (the file name without `.partial.emlx`), relative to the folder that holds
/// `Messages/`: `["Attachments", stem, part_id]`.
///
/// Both names come from a listing or a MIME part number, and a caller joins the result to a
/// path. A name that is empty, only dots (`.`, `..`, `...`), or holds `/`, `\` or NUL is
/// rejected: `None`, which the caller reports as a missing attachment.
pub fn partial_part_path(message_stem: &str, part_id: &str) -> Option<[String; 3]> {
    (is_safe_segment(message_stem) && is_safe_segment(part_id)).then(|| {
        [
            "Attachments".to_string(),
            message_stem.to_string(),
            part_id.to_string(),
        ]
    })
}
