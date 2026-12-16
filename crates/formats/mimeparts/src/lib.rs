// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded reading of the parts of MIME messages and web archives, for untrusted files.
//!
//! [`parse`] reads the part tree of a MIME message (an MHTML file, later a mail) with
//! mail-parser and gives each leaf part its header facts and its transfer-decoded bytes,
//! never charset-decoded. Every cap is a field of [`Caps`] and is checked before the work
//! it bounds; every cut and every damage found is named in [`Message::problems`].
//!
//! Part ids follow IMAP (RFC 3501 section 6.4.5): the parts of the top multipart are `1`,
//! `2`, ..., the parts of a multipart at `2` are `2.1`, `2.2`, ..., and a message whose body
//! is not a multipart has the one part `1`. A `message/rfc822` part is listed itself, and
//! the parts of the message inside it follow with its id as their prefix. Multipart
//! containers are not listed. `0` names the message's own header block in a problem.

#![forbid(unsafe_code)]

mod b64;
mod cid;
mod mhtml;
mod qp;
mod work;

pub use cid::cid_matches;
pub use mhtml::{Found, MAX_HOST_LABEL_CHARS, location_key};
pub use work::work_steps;

use std::collections::HashSet;

use mail_parser::{Encoding, HeaderForm, MessageParser, MessagePart, PartFlags, PartKind};

/// The caps of one parse. MHTML uses the defaults; the mail reader passes its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// The most body parts read below the message's own body, nested multiparts and the
    /// parts of nested messages included (the message's own body, listed as part `1` when
    /// it is not a multipart, is not counted). 10,000: a saved page with every picture, font and
    /// frame of a large site has a few hundred; the parts after the cap are counted in
    /// [`Problem::PartsCut`], not read. It also bounds what the scans of multiparts that were
    /// not opened keep: the part names in all ([`Problem::InnerNamesCut`]) and the boundaries
    /// one scan learns ([`Problem::InnerBoundariesCut`]), each a part or more.
    pub max_parts: usize,
    /// The deepest nesting of containers (multiparts and nested messages) read below the
    /// message's own body. 4: MHTML writers nest one `multipart/related` (two with frames
    /// saved as their own archives); deeper ones are named in [`Problem::DepthCut`]. This
    /// plus one is the factor of mail-parser's boundary search budget
    /// ([`Caps::min_search_bytes`]).
    pub max_depth: u32,
    /// The largest transfer-decoded part. 64 MiB, the largest single file the reader
    /// accepts; the decoded length is measured before decoding, and a larger part is named
    /// in [`Problem::PartTooLarge`] without its bytes.
    pub max_part_bytes: u64,
    /// The largest header block parsed, in bytes. 256 KiB: Postfix cuts header blocks at
    /// 100 KiB (`header_size_limit`), the largest block in mail-parser's own test corpus is
    /// 10 KiB and Chrome writes MHTML headers well under 1 KiB, so this leaves a margin of
    /// 2.5 over what a mail server passes on. Header fields that end past the cap are not
    /// parsed (mail-parser's parameter parser spends about 150 ns per byte on hostile
    /// values) and the block is named in [`Problem::HeaderTooLarge`].
    pub max_header_bytes: usize,
    /// The floor of mail-parser's boundary search budget, in bytes read; the budget is
    /// this plus `max_depth + 1` times the input length. The budget is checked before each
    /// multipart is opened, so it is not the whole bound: the open that crosses it may
    /// read the rest of the input up to twice more, and the searches outside an open are
    /// not budgeted but consumed by the parse (each byte is read by them a few times at
    /// most). All boundary searches together read at most this floor plus
    /// `(max_depth + 1 + c)` times the input length, with `c` measured at most 1.94 on
    /// crafted inputs up to 64 MiB (the A8a review measured 1.1) and the searches of
    /// normal mail at most 3.2 bytes per input byte in all; `c = 4` is the stated
    /// allowance. 4 MiB: the most any input of
    /// mail-parser's test corpus or of 300,000 generated messages read was 10,655 bytes, a
    /// margin of about 390, so a small message is never cut; a hostile one can cost 4 MiB
    /// of scanning more, a few milliseconds. Past the budget a multipart is named in
    /// [`Problem::SearchCut`].
    pub min_search_bytes: u64,
    /// The most header bytes parsed over the whole message, every header block counted.
    /// 4 MiB: the largest sum in mail-parser's test corpus is 11 KiB, and Chrome writes
    /// about 300 bytes of headers per MHTML part, so a page with 1,000 resources has about
    /// 300 KiB (a margin of 13) and even 10,000 parts (the part cap) fit. It bounds the
    /// slowest linear path left, encoded-word attempts in parameter values at about 144 ns
    /// per byte, to about 0.6 s per message. Fields past it are not parsed; the first part
    /// cut and the count are named in [`Problem::HeadersTotalCut`].
    pub max_total_header_bytes: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            max_parts: 10_000,
            max_depth: 4,
            max_part_bytes: 64 << 20,
            max_header_bytes: 256 << 10,
            min_search_bytes: 4 << 20,
            max_total_header_bytes: 4 << 20,
        }
    }
}

/// Why the input could not be read as a MIME message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MimeError {
    /// No header field before the body: not a MIME message.
    NotMime,
    /// The input cannot be read at all (for example, 4 GiB or larger).
    Damaged(String),
}

/// The most part ids one [`Problem::HeadersTotalCut`] lists. 64: enough to name every cut
/// part of a page with a few dozen resources, while a message cut at thousands of parts
/// keeps one short problem (the count says how many more).
pub const MAX_LISTED_CUTS: usize = 64;

/// A cut made by a cap, or damage found in the input. A part is named by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// A container deeper than [`Caps::max_depth`]: listed as a part without bytes.
    DepthCut { part: String },
    /// Parts after [`Caps::max_parts`] were not read; `more` is a lower bound of how many.
    PartsCut { more: u64 },
    /// A part whose decoded length passes [`Caps::max_part_bytes`]: listed without bytes.
    PartTooLarge { part: String, size: u64 },
    /// The transfer encoding is unknown (no bytes) or malformed (bytes decoded by the RFC
    /// 2045 rules: characters outside the base64 alphabet ignored, bad quoted-printable
    /// escapes kept as written).
    BadTransferEncoding { part: String },
    /// A multipart without its close delimiter.
    Unterminated,
    /// A header block longer than [`Caps::max_header_bytes`]: the fields past the cap were
    /// not read. `size` is the length of the whole block.
    HeaderTooLarge { part: String, size: u64 },
    /// mail-parser's boundary search budget was spent: this multipart was not opened and is
    /// listed as a part without bytes. `offset` is the byte offset of its header block in
    /// the input, where the cut happened.
    SearchCut { part: String, offset: u64 },
    /// The header bytes of the message passed [`Caps::max_total_header_bytes`]: from
    /// `part` (its header block at byte `offset`; `0` is the message's own block) on, the
    /// fields past the cap were not read, and `parts` blocks were cut in all. Those parts
    /// are listed without bytes. Blocks that still fit the rest of the budget are read, so
    /// the cut parts need not be a tail: `ids` names them in document order, the first
    /// [`MAX_LISTED_CUTS`] of them (`parts` counts them all).
    HeadersTotalCut {
        part: String,
        offset: u64,
        parts: u64,
        ids: Vec<String>,
    },
    /// The structure of a part is damaged and mail-parser read it leniently. `what` is
    /// `missing_delimiter` (no delimiter ended the part), `fallback_delimiter` (a delimiter
    /// in the middle of a line ended it) or `no_blank_line` (its header block did not end
    /// with a blank line).
    Malformed { part: String, what: &'static str },
    /// The Content-ID and Content-Location names inside multiparts that were not opened
    /// (cut by depth or by the search budget) passed [`Caps::max_parts`] in all: `kept`
    /// names were indexed for lookup, `more` past them were not.
    InnerNamesCut { kept: u64, more: u64 },
    /// A scan of a multipart that was not opened learns the boundaries its header blocks
    /// declare, to find the header blocks of the parts nested in them; it keeps at most
    /// [`Caps::max_parts`] of them (`kept`, its own boundary included). `more` were not
    /// learned (in all scans together), so the names under them are not indexed.
    InnerBoundariesCut { kept: u64, more: u64 },
}

/// A parsed message: its top header fields, its leaf parts in document order, and what was
/// cut or damaged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The top header fields in order: the name as written, the value unfolded and trimmed
    /// (encoded words decoded in `Subject`, `Comments` and `Content-Description`).
    pub headers: Vec<(String, String)>,
    pub parts: Vec<Part>,
    pub problems: Vec<Problem>,
    /// Built once from the parts, for [`Message::root_html`] and the lookups.
    index: mhtml::Index,
}

impl Message {
    /// How many Content-ID and Content-Location names from inside unopened multiparts are
    /// indexed for lookup (at most [`Caps::max_parts`]).
    pub fn inner_names(&self) -> usize {
        self.parts.iter().map(|p| p.inner.len()).sum()
    }

    /// The value of the first top header field with this name (ASCII case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// One leaf part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The IMAP-style id: `1`, `1.2`.
    pub id: String,
    /// The containers above the part, below the message's own body.
    pub depth: u32,
    /// `type/subtype`, lowercase; `text/plain` when the part has no `Content-Type`.
    pub media_type: String,
    /// The `Content-Type` parameters in order, names lowercase, RFC 2231 continuations
    /// joined.
    pub params: Vec<(String, String)>,
    /// The `charset` parameter as written; reported, never applied to the bytes.
    pub charset: Option<String>,
    /// `Content-ID` without angle brackets.
    pub content_id: Option<String>,
    pub content_location: Option<String>,
    pub content_language: Option<String>,
    /// `Content-Transfer-Encoding`, lowercase.
    pub transfer_encoding: Option<String>,
    /// The transfer-decoded length, measured before decoding; 0 when the part was cut by
    /// depth or search budget, or its transfer encoding is unknown.
    pub decoded_len: u64,
    /// Why the part has no bytes; `None` when it has them.
    pub cut: Option<Cut>,
    bytes: Option<Vec<u8>>,
    /// For a multipart that was not opened (nested too deep, or past the search budget): the
    /// Content-ID and Content-Location values of the header lines inside it, so a lookup
    /// for one of its parts finds it and says why it was not read.
    inner: Vec<Inner>,
}

/// Why a part has no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cut {
    /// The decoded part passes [`Caps::max_part_bytes`] ([`Part::decoded_len`] is its size).
    TooLarge,
    /// Its transfer encoding is unknown, or it does not decode.
    Undecodable,
    /// A multipart that was not opened: the boundary search reached its budget.
    NotOpened,
    /// Its header block passed the header limit, so its body is not given.
    HeaderOver,
    /// A multipart nested deeper than [`Caps::max_depth`]; not opened.
    TooDeep,
}

/// A header value found inside a multipart that was not opened, with the header block that
/// holds it, counted from 1 in that multipart: the names of one block name one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Inner {
    Id(String, u32),
    Location(String, u32),
}

impl Part {
    /// The Content-ID values of the header lines inside a multipart that was not opened.
    pub(crate) fn inner(&self) -> &[Inner] {
        &self.inner
    }

    /// The transfer-decoded bytes (never charset-decoded); `None` when the part was cut or
    /// its transfer encoding is unknown.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.bytes.as_deref()
    }
}

/// Header names whose structured forms Rezzer does not use; kept raw, so mail-parser's
/// address, date, id and trace parsers never run on hostile input.
const RAW_HEADERS: [&str; 30] = [
    "From",
    "To",
    "Cc",
    "Bcc",
    "Reply-To",
    "Sender",
    "Date",
    "In-Reply-To",
    "Keywords",
    "Received",
    "Message-ID",
    "References",
    "Return-Path",
    "Content-ID",
    "Content-Language",
    "Content-Location",
    "Resent-To",
    "Resent-From",
    "Resent-Bcc",
    "Resent-Cc",
    "Resent-Sender",
    "Resent-Date",
    "Resent-Message-ID",
    "List-Archive",
    "List-Help",
    "List-ID",
    "List-Owner",
    "List-Post",
    "List-Subscribe",
    "List-Unsubscribe",
];

fn parser(caps: &Caps) -> MessageParser {
    let depth = usize::try_from(caps.max_depth).unwrap_or(usize::MAX);
    let mut parser = MessageParser::new()
        .unknown_headers(HeaderForm::Raw)
        // The root message is mail-parser's first container.
        .max_depth(depth.saturating_add(1))
        // The root body, the parts within the cap, and one more, so that the last part
        // within the cap ends at its own delimiter and a cut is seen.
        .max_parts(caps.max_parts.saturating_add(2))
        // RFC 2046 5.2.1 forbids base64 and quoted-printable on message/rfc822; decoding
        // one would allocate before the part size cap is checked.
        .max_encoded_nesting(0)
        .boundary_search_factor(depth.saturating_add(1))
        .boundary_search_floor(caps.min_search_bytes)
        .max_header_bytes(caps.max_header_bytes)
        .max_total_header_bytes(caps.max_total_header_bytes);
    for name in RAW_HEADERS {
        parser = parser.header(name, HeaderForm::Raw);
    }
    parser
}

/// Reads the part tree of `bytes` within `caps`.
pub fn parse(bytes: &[u8], caps: &Caps) -> Result<Message, MimeError> {
    if u32::try_from(bytes.len()).is_err() {
        return Err(MimeError::Damaged(
            "a MIME message of 4 GiB or more is not read".to_string(),
        ));
    }
    let before = mail_parser::work::work_steps();
    let parsed = parser(caps).parse(bytes);
    work::add(mail_parser::work::work_steps().saturating_sub(before));
    let message = parsed.ok_or(MimeError::NotMime)?;
    let root = message.root_part();
    let root_cut = root.flags().contains(PartFlags::HEADER_LIMIT);
    if root.headers().is_empty() && !root_cut {
        return Err(MimeError::NotMime);
    }
    let headers = root
        .headers()
        .iter()
        .map(|header| {
            let value = match header.value().as_text() {
                Some(text) => unfold(text),
                None => unfold(&String::from_utf8_lossy(header.raw_value())),
            };
            (header.raw_name().to_string(), value)
        })
        .collect();
    let mut walk = Walk {
        caps,
        bytes,
        parts: Vec::new(),
        problems: Vec::new(),
        unterminated: false,
        total_cut: None,
        inner_left: caps.max_parts,
        inner_dropped: 0,
        boundaries_dropped: 0,
    };
    if root_cut {
        walk.header_cut("0", &root);
    }
    if root.is_multipart() {
        walk.container(root, "", 1);
    } else {
        // The root header block is named "0" above.
        walk.visit(root, "1".to_string(), 0, true);
    }
    let total = message.parts().len();
    if total > caps.max_parts.saturating_add(1) {
        let more = walk.more_after(message.parts().last(), total);
        walk.problems.push(Problem::PartsCut { more });
    }
    if let Some((part, offset, parts, ids)) = walk.total_cut.take() {
        walk.problems.push(Problem::HeadersTotalCut {
            part,
            offset,
            parts,
            ids,
        });
    }
    if walk.unterminated {
        walk.problems.push(Problem::Unterminated);
    }
    if walk.inner_dropped > 0 {
        walk.problems.push(Problem::InnerNamesCut {
            kept: caps.max_parts as u64,
            more: walk.inner_dropped,
        });
    }
    if walk.boundaries_dropped > 0 {
        walk.problems.push(Problem::InnerBoundariesCut {
            kept: caps.max_parts as u64,
            more: walk.boundaries_dropped,
        });
    }
    let root_param = |name: &str| {
        root.is_multipart()
            .then(|| root.content_type())
            .flatten()
            .and_then(|ct| ct.attribute(name))
    };
    let index = mhtml::Index::build(&walk.parts, root_param("start"), root_param("type"));
    Ok(Message {
        headers,
        parts: walk.parts,
        problems: walk.problems,
        index,
    })
}

/// The Content-ID and Content-Location values in the header blocks inside the body of a
/// multipart that was not opened. A header block starts after a delimiter line of a known
/// boundary (`boundary`, the multipart's own, and the boundaries the blocks inside declare
/// in their Content-Type) and ends at the first empty line, so a line in a part's body is
/// never taken for a field. Folded fields are unfolded. At most `left` names are kept, and at
/// most `max_boundaries` boundaries (the own one included) are learned: the set grows with the
/// input otherwise. The return value is the names, how many names were dropped past `left`
/// and how many boundaries were not learned. One pass over the body;
/// the bodies of the parts cut this way do not overlap, so all the passes together read each
/// byte of the input once at most.
fn inner_fields(
    body: &[u8],
    boundary: Option<&str>,
    left: usize,
    max_boundaries: usize,
) -> (Vec<Inner>, u64, u64) {
    work::add(body.len() as u64);
    let mut boundaries: HashSet<Vec<u8>> = boundary
        .map(|b| b.as_bytes().to_vec())
        .into_iter()
        .collect();
    let mut out = Vec::new();
    let mut dropped = 0u64;
    let mut unlearned = 0u64;
    let mut in_header = false;
    // The header block being read, counted from 1.
    let mut block = 0u32;
    // The header block's current field, joined over its fold lines.
    let mut field: Vec<u8> = Vec::new();
    let mut take =
        |field: &[u8], block: u32, boundaries: &mut HashSet<Vec<u8>>, out: &mut Vec<Inner>| {
            let value = |name: &[u8]| {
                field
                    .get(..name.len())
                    .filter(|n| n.eq_ignore_ascii_case(name))
                    .map(|_| {
                        String::from_utf8_lossy(&field[name.len()..])
                            .trim()
                            .to_string()
                    })
                    .filter(|v| !v.is_empty())
            };
            let name = if let Some(v) = value(b"content-id:") {
                Some(Inner::Id(
                    v.strip_prefix('<')
                        .and_then(|v| v.strip_suffix('>'))
                        .map_or_else(|| v.clone(), str::to_string),
                    block,
                ))
            } else if let Some(v) = value(b"content-location:") {
                Some(Inner::Location(v, block))
            } else {
                if let Some(b) = value(b"content-type:").and_then(|v| boundary_param(&v)) {
                    let b = b.into_bytes();
                    if boundaries.len() < max_boundaries || boundaries.contains(&b) {
                        boundaries.insert(b);
                    } else {
                        unlearned += 1;
                    }
                }
                None
            };
            if let Some(name) = name {
                if out.len() < left {
                    out.push(name);
                } else {
                    dropped += 1;
                }
            }
        };
    for line in body.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if in_header {
            if line.first().is_some_and(|&b| b == b' ' || b == b'\t') {
                field.extend_from_slice(line);
                continue;
            }
            take(&field, block, &mut boundaries, &mut out);
            field.clear();
            if line.iter().all(u8::is_ascii_whitespace) {
                in_header = false;
            } else {
                field.extend_from_slice(line);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(b"--") {
            let rest = trim_end(rest);
            if boundaries.contains(rest) {
                in_header = true;
                block = block.saturating_add(1);
            }
        }
    }
    if in_header {
        take(&field, block, &mut boundaries, &mut out);
    }
    (out, dropped, unlearned)
}

/// The bytes without trailing spaces and tabs (a delimiter line may end in them).
fn trim_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|&b| b != b' ' && b != b'\t')
        .map_or(0, |i| i + 1);
    &bytes[..end]
}

/// The `boundary` parameter of a Content-Type value, without its quotes.
fn boundary_param(value: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|param| {
        let (name, v) = param.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("boundary")
            .then(|| v.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    })
}

/// Unfolds a header value: line breaks go (a field holds them only as folds), the ends
/// are trimmed.
fn unfold(value: &str) -> String {
    let unfolded: String = value.chars().filter(|&c| c != '\r' && c != '\n').collect();
    unfolded.trim().to_string()
}

struct Walk<'c> {
    caps: &'c Caps,
    bytes: &'c [u8],
    parts: Vec<Part>,
    problems: Vec<Problem>,
    unterminated: bool,
    /// The first part whose header block the total header cap cut, its offset, how many
    /// blocks it cut, and the first [`MAX_LISTED_CUTS`] ids.
    total_cut: Option<(String, u64, u64, Vec<String>)>,
    /// How many names from inside unopened multiparts may still be kept; the cap is
    /// [`Caps::max_parts`] for all of them together.
    inner_left: usize,
    /// How many such names were dropped past the cap.
    inner_dropped: u64,
    /// How many boundaries the scans of those multiparts did not learn past the cap.
    boundaries_dropped: u64,
}

fn child_id(prefix: &str, index: usize) -> String {
    if prefix.is_empty() {
        index.to_string()
    } else {
        format!("{prefix}.{index}")
    }
}

impl Walk<'_> {
    /// Whether mail-parser's part is past the part cap (the root body is part 0).
    fn over_cap(&self, part: &MessagePart<'_>) -> bool {
        usize::try_from(part.id()).map_or(true, |id| id > self.caps.max_parts)
    }

    /// Names a header block mail-parser cut: by the block cap when the block is longer
    /// than it, else by the total cap.
    fn header_cut(&mut self, id: &str, part: &MessagePart<'_>) {
        let size = part.raw_headers().len();
        if size > self.caps.max_header_bytes {
            self.problems.push(Problem::HeaderTooLarge {
                part: id.to_string(),
                size: size as u64,
            });
        } else if let Some((_, _, parts, ids)) = &mut self.total_cut {
            *parts += 1;
            if ids.len() < MAX_LISTED_CUTS {
                ids.push(id.to_string());
            }
        } else {
            self.total_cut = Some((
                id.to_string(),
                u64::from(part.offset_header()),
                1,
                vec![id.to_string()],
            ));
        }
    }

    /// The names inside an unopened multipart, within what is left of the cap.
    fn inner_names(&mut self, part: &MessagePart<'_>) -> Vec<Inner> {
        let boundary = part.content_type().and_then(|ct| ct.attribute("boundary"));
        let (names, dropped, unlearned) = inner_fields(
            part.raw_body(),
            boundary,
            self.inner_left,
            self.caps.max_parts,
        );
        self.inner_left -= names.len();
        self.inner_dropped += dropped;
        self.boundaries_dropped += unlearned;
        names
    }

    /// The children of a multipart, at `depth`, with ids under `prefix`.
    fn container(&mut self, part: MessagePart<'_>, prefix: &str, depth: u32) {
        if part.flags().contains(PartFlags::UNTERMINATED) {
            self.unterminated = true;
        }
        for (index, child) in part.children().enumerate() {
            self.visit(child, child_id(prefix, index + 1), depth, false);
        }
    }

    fn visit(&mut self, part: MessagePart<'_>, id: String, depth: u32, nested_root: bool) {
        if self.over_cap(&part) {
            return;
        }
        if !nested_root && part.flags().contains(PartFlags::HEADER_LIMIT) {
            self.header_cut(&id, &part);
        }
        match part.kind() {
            PartKind::Multipart => {
                self.container(part, &id, depth.saturating_add(1));
            }
            PartKind::Message(nested) => {
                self.leaf(part, id.clone(), depth);
                let root = nested.root_part();
                if self.over_cap(&root) {
                    return;
                }
                if root.flags().contains(PartFlags::HEADER_LIMIT) {
                    self.header_cut(&id, &root);
                }
                if root.is_multipart() {
                    self.container(root, &id, depth.saturating_add(2));
                } else {
                    self.visit(root, child_id(&id, 1), depth.saturating_add(1), true);
                }
            }
            _ => self.leaf(part, id, depth),
        }
    }

    fn leaf(&mut self, part: MessagePart<'_>, id: String, depth: u32) {
        let flags = part.flags();
        let content_type = part.content_type();
        let media_type = content_type.map_or_else(
            || "text/plain".to_string(),
            |ct| match ct.subtype() {
                Some(subtype) => format!("{}/{}", ct.ctype(), subtype),
                None => ct.ctype().to_string(),
            },
        );
        let params: Vec<(String, String)> = content_type
            .map(|ct| {
                ct.attributes()
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let charset = params
            .iter()
            .find(|(n, _)| n == "charset")
            .map(|(_, v)| v.clone());
        let text = |name: &str| {
            part.headers()
                .value(name)
                .and_then(|v| v.as_text().map(unfold))
                .filter(|v| !v.is_empty())
        };
        let content_id = text("Content-ID").map(|id| {
            id.strip_prefix('<')
                .and_then(|id| id.strip_suffix('>'))
                .map_or_else(|| id.clone(), str::to_string)
        });
        let transfer_encoding = text("Content-Transfer-Encoding").map(|te| te.to_ascii_lowercase());
        for (flag, what) in [
            (PartFlags::MISSING_DELIMITER, "missing_delimiter"),
            (PartFlags::FALLBACK_DELIMITER, "fallback_delimiter"),
            (PartFlags::NO_BLANK_LINE, "no_blank_line"),
        ] {
            if flags.contains(flag) {
                self.problems.push(Problem::Malformed {
                    part: id.clone(),
                    what,
                });
            }
        }
        let mut inner = Vec::new();
        let (decoded_len, bytes, cut) = if flags.contains(PartFlags::SEARCH_LIMIT) {
            // Encoded nested messages are off, so every part's offsets are in the input.
            self.problems.push(Problem::SearchCut {
                part: id.clone(),
                offset: u64::from(part.offset_header()),
            });
            inner = self.inner_names(&part);
            (0, None, Some(Cut::NotOpened))
        } else if flags.contains(PartFlags::HEADER_LIMIT) {
            // The fields past the header cap may have named the transfer encoding or a
            // multipart type: the body is not given as if it were decoded. The cut block
            // is named where the part is visited.
            (0, None, Some(Cut::HeaderOver))
        } else if flags.contains(PartFlags::LIMIT_REACHED) {
            // The part cap lets one part more through, so a part within the cap is
            // flagged only by the depth cap.
            self.problems.push(Problem::DepthCut { part: id.clone() });
            inner = self.inner_names(&part);
            (0, None, Some(Cut::TooDeep))
        } else {
            let (len, bytes) = self.decode(&part, &id);
            let cut = match &bytes {
                Some(_) => None,
                None if len > self.caps.max_part_bytes => Some(Cut::TooLarge),
                None => Some(Cut::Undecodable),
            };
            (len, bytes, cut)
        };
        self.parts.push(Part {
            id,
            depth,
            media_type,
            params,
            charset,
            content_id,
            content_location: text("Content-Location"),
            content_language: text("Content-Language"),
            transfer_encoding,
            decoded_len,
            cut,
            bytes,
            inner,
        });
    }

    /// The decoded length and bytes of a part; the length is checked against the cap
    /// before any byte is decoded.
    fn decode(&mut self, part: &MessagePart<'_>, id: &str) -> (u64, Option<Vec<u8>>) {
        let raw = part.raw_body();
        if !part.has_known_transfer_encoding() {
            self.problems.push(Problem::BadTransferEncoding {
                part: id.to_string(),
            });
            return (0, None);
        }
        let encoding = part.encoding();
        let measured = (encoding == Encoding::Base64).then(|| b64::measure(raw));
        let (len, malformed) = match (&measured, encoding) {
            (Some(measured), _) => (measured.len, measured.malformed),
            (None, Encoding::QuotedPrintable) => qp::measure(raw),
            (None, _) => (raw.len() as u64, false),
        };
        if malformed {
            self.problems.push(Problem::BadTransferEncoding {
                part: id.to_string(),
            });
        }
        if len > self.caps.max_part_bytes {
            self.problems.push(Problem::PartTooLarge {
                part: id.to_string(),
                size: len,
            });
            return (len, None);
        }
        let bytes = match (&measured, encoding) {
            (Some(measured), _) => b64::decode(raw, measured),
            (None, Encoding::QuotedPrintable) => Some(qp::decode(raw, len)),
            (None, _) => {
                work::add(raw.len() as u64);
                Some(raw.to_vec())
            }
        };
        if bytes.is_none() && !malformed {
            self.problems.push(Problem::BadTransferEncoding {
                part: id.to_string(),
            });
        }
        (len, bytes)
    }

    /// A lower bound of the parts after the cap: the parts mail-parser read past it, and
    /// the delimiter lines of the multipart around the last one that follow it.
    fn more_after(&self, last: Option<MessagePart<'_>>, total: usize) -> u64 {
        let read_past = total.saturating_sub(self.caps.max_parts.saturating_add(1)) as u64;
        let Some(boundary) = last.as_ref().and_then(MessagePart::delimiter) else {
            return read_past;
        };
        let from = last.map_or(usize::MAX, |last| last.offset_header() as usize);
        let rest = self.bytes.get(from..).unwrap_or_default();
        work::add(rest.len() as u64);
        let more = rest
            .split(|&b| b == b'\n')
            .filter(|line| {
                line.strip_prefix(b"--")
                    .and_then(|l| l.strip_prefix(boundary.as_bytes()))
                    // mail-parser's delimiter rule: the boundary ends the line or is
                    // followed by white space; `--` after it closes the multipart.
                    .is_some_and(|tail| matches!(tail, [] | [b'\r' | b' ' | b'\t', ..]))
            })
            .count() as u64;
        read_past + more
    }
}
