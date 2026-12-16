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
//! [`Message::envelope`] holds the typed mail headers (ids, addresses, dates), parsed by
//! own code from the raw field values: mail-parser keeps those fields raw.
//!
//! Each part has its role in its own message ([`PartRole`], the lists of RFC 8621 section
//! 4.1.4 as mail-parser classifies them), its disposition, file name and own header fields,
//! and the id of the nested message it belongs to. Only parts that are in the input are
//! listed: mail-parser's converted bodies (`body_text`, `body_html`, `text_bodies`,
//! `html_bodies`) are never used (`clippy.toml`). The envelope of a nested message is read
//! by parsing that part's bytes again.
//!
//! Part ids follow IMAP (RFC 3501 section 6.4.5): the parts of the top multipart are `1`,
//! `2`, ..., the parts of a multipart at `2` are `2.1`, `2.2`, ..., and a message whose body
//! is not a multipart has the one part `1`. A `message/rfc822` part is listed itself, and
//! the parts of the message inside it follow with its id as their prefix. Multipart
//! containers are not listed. `0` names the message's own header block in a problem.

#![forbid(unsafe_code)]

mod addr;
mod b64;
mod charset;
mod cid;
mod date;
mod envelope;
mod mhtml;
mod qp;
mod work;

pub use addr::{Mailbox, parse_ids, parse_mailboxes};
pub use cid::cid_matches;
pub use date::{MailDate, parse_date, rfc3339_utc_seconds};
pub use envelope::Envelope;
pub use mhtml::{Found, MAX_HOST_LABEL_CHARS, location_key};
pub use work::work_steps;

use std::collections::HashSet;

use mail_parser::{
    Encoding, HeaderForm, MessageParser, MessagePart, PartFlags, PartKind, PartRole as MpRole,
};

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
    /// The most Message-IDs or addresses kept from one header field (`References`,
    /// `In-Reply-To`, `To`, `Cc`, ...). 1,000: the longest References in mail-parser's test
    /// corpus and in RFC 5322 threads have under 100 ids, so this cuts only crafted fields
    /// while the frontmatter built from them stays bounded. The items past it are not built
    /// and are counted in [`Problem::ListCut`].
    pub max_list_items: usize,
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
            max_list_items: 1_000,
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
    /// A top header field with more Message-IDs or addresses than [`Caps::max_list_items`]:
    /// the first ones are in the envelope, `more` were not read. `field` is the field's
    /// name (`References`, `To`, ...).
    ListCut { field: String, more: u64 },
    /// A header field names a charset in an RFC 2047 encoded word or an RFC 2231 value that
    /// cannot be decoded: unknown to mail-parser (its text is read as UTF-8, with
    /// replacement characters where the bytes are not UTF-8), or one that WHATWG maps to the
    /// replacement encoding (ISO-2022-KR, ISO-2022-CN, HZ-GB-2312; the text is kept as
    /// written). `part` is `0` for the message's own header block; `field` is the field's
    /// name (`Subject`, `From`, `Content-Type`, ...); `label` the first such label in it.
    UnknownCharset {
        part: String,
        field: String,
        label: String,
    },
    /// A multipart holds text outside its parts that may be damage: after its close delimiter
    /// (`place` is `epilogue`) text that is not only white space, before its first delimiter
    /// (`preamble`) text that looks like damaged structure (a line starting with `--`, or a
    /// header field as its first line that is not blank). RFC 2046 section 5.1.1 says such
    /// text is to be ignored, so it is in no part; a garbled delimiter can leave a whole part
    /// there. `part` names the multipart: `None` for the message's own, else its id (the id of
    /// the `message/rfc822` part for the multipart of a nested message).
    TextOutside {
        part: Option<String>,
        place: &'static str,
    },
    /// A multipart's preamble holds a note that is not only white space and does not look
    /// like structure: the usual note for readers without MIME (RFC 2046 section 5.1.1, for
    /// example "This is a multi-part message in MIME format."). It is no damage, but it is in
    /// no part, so it is named. `part` as for [`Problem::TextOutside`]. `standard` is true when
    /// the note is one of the fixed notes that mail programs and saving tools write
    /// ([`STANDARD_NOTES`]), word for word with white space folded and case ignored: a reader
    /// may then leave it unnamed, since it says nothing about the content. Any other note is
    /// text in no part that a reader must name.
    PreambleNote {
        part: Option<String>,
        standard: bool,
    },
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
    /// The typed mail headers, parsed from the raw values in `headers` by own code.
    pub envelope: Envelope,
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

/// The role of a part in its own message: the lists of RFC 8621 section 4.1.4 (JMAP
/// `textBody`, `htmlBody`, `attachments`) as mail-parser's classifier builds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartRole {
    /// A text part of the body.
    TextBody,
    /// An HTML part of the body.
    HtmlBody,
    /// A body part of a `multipart/alternative` that has no version of the other type:
    /// the same part stands in the other body list too. It is listed once, as itself.
    Copied,
    /// An image, audio or video part shown in the body, for example an inline picture of a
    /// `multipart/mixed` (it may also be offered as an attachment). The `cid:` pictures of a
    /// `multipart/related` are [`PartRole::Attachment`].
    MediaBody,
    /// A part offered as an attachment and in no body list; a nested message too. The
    /// pictures of a `multipart/related` that its HTML refers to by `cid:` are here as well,
    /// whatever their disposition: RFC 8621 section 4.1.4 puts only the first part of a
    /// related in the body. A container cut by depth comes out here too, without bytes and
    /// named in [`Problem::DepthCut`].
    Attachment,
    /// A part in no list, for example the other parts of a `multipart/alternative` past
    /// the chosen ones.
    Dropped,
}

impl PartRole {
    fn of(part: &MessagePart<'_>) -> PartRole {
        match part.role() {
            MpRole::TextBody => PartRole::TextBody,
            MpRole::HtmlBody => PartRole::HtmlBody,
            MpRole::CopiedBody => PartRole::Copied,
            MpRole::MediaBody => PartRole::MediaBody,
            MpRole::Attachment => PartRole::Attachment,
            // Multiparts are walked, never listed. One cut by depth is not tagged a
            // multipart by mail-parser: it comes out as `Attachment`, without bytes (see
            // there). `Container` would be in no list of its own.
            MpRole::Container | MpRole::Dropped => PartRole::Dropped,
        }
    }
}

/// One leaf part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The IMAP-style id: `1`, `1.2`.
    pub id: String,
    /// The containers above the part, below the message's own body.
    pub depth: u32,
    /// `type/subtype`, lowercase; when the part has no `Content-Type`: `message/rfc822` in a
    /// `multipart/digest`, else `text/plain`.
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
    /// The transfer-decoded length, measured before decoding (for bytes set with
    /// [`Part::set_external_bytes`]: their length); 0 when the part was cut by
    /// depth or search budget, or its transfer encoding is unknown.
    pub decoded_len: u64,
    /// The role in the part's own message (a part of a nested message: in that message).
    pub role: PartRole,
    /// The `Content-Disposition` type (`attachment`, `inline`), lowercase.
    pub disposition: Option<String>,
    /// The `Content-Disposition` `filename`, else the `Content-Type` `name`, with RFC 2231
    /// continuations joined and RFC 2047 encoded words and RFC 2231 charsets decoded.
    pub filename: Option<String>,
    /// The part's own header fields in order, as [`Message::headers`]. For the root part of
    /// a nested message these are that message's header fields.
    pub headers: Vec<(String, String)>,
    /// The id of the nearest `message/rfc822` part this part is inside; `None` for the parts
    /// of the message itself (a `message/rfc822` part included).
    pub in_message: Option<String>,
    /// The type (`multipart/mixed`, `multipart/encrypted`, lowercase, without parameters) of
    /// the multipart the part is a direct child of; `None` for a body that is in no multipart
    /// (a message's own single part, the single part of a nested message). Multiparts are not
    /// listed, so this is how a reader knows, for example, that a part is encrypted (RFC 1847).
    pub multipart: Option<String>,
    /// The multiparts the part is inside, outermost first: the id of each (`""` for the
    /// message's own multipart; the id of its part, so `2` holds `2.1`) and its type
    /// (lowercase, without parameters). The multipart of a nested message is named by the
    /// forward's own id, as its children are. `multipart` is the type of the last one. A
    /// reader that must know whether a part lies in a `multipart/alternative` at any depth
    /// reads it here: multiparts are not listed as parts.
    pub containers: Vec<(String, String)>,
    /// True when the part's header block was cut by a cap ([`Problem::HeaderTooLarge`] or
    /// [`Problem::HeadersTotalCut`]): the fields past the cut are not read. The body is still
    /// read when every `Content-*` field of the block was read (see `content_cut`).
    pub header_cut: bool,
    /// True when a `Content-*` field of the part lies past the cut of its header block: the
    /// type, transfer encoding or disposition it may name is not known, so `media_type` is
    /// only the default type of its place (`text/plain` from RFC 2045, `message/rfc822` for a
    /// direct part of a `multipart/digest` from RFC 2046 5.1.5) and says nothing, and the
    /// part has no bytes. Never true when `header_cut` is false.
    pub content_cut: bool,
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
    /// Its header block passed the header limit and a `Content-*` field lies past the cut
    /// ([`Part::content_cut`]), so its body is not given.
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

    /// Sets the transfer-decoded bytes of a part whose body lives outside the message (a
    /// partial `.emlx`), and `decoded_len` with them; `None` leaves the part without bytes (a
    /// part that has an empty body here has none to take). The caller checks the size against
    /// its limit.
    pub fn set_external_bytes(&mut self, bytes: Option<Vec<u8>>) {
        self.decoded_len = bytes.as_ref().map_or(0, |b| b.len() as u64);
        self.bytes = bytes;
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

/// Decodes the bytes of a part (as [`Part::bytes`] gives them) in the charset `label` names,
/// with every charset mail-parser knows (its `full_encoding` set: the WHATWG encodings, UTF-7
/// and the others). Returns the text and whether a byte sequence was not valid in the charset
/// (it became U+FFFD); `None` for a label mail-parser does not know, or one WHATWG maps to the
/// replacement encoding (ISO-2022-KR, HZ-GB-2312: decoded, the text would be one U+FFFD).
///
/// The labelled charset is always the one used: a byte order mark never switches it (a
/// Shift_JIS part that starts with `FF FE` is not read as UTF-16), since a read in a charset
/// the part does not name would be a wrong value. Only the charset's own mark is dropped.
/// mail-parser's multi-byte decoders sniff a mark (encoding_rs `decode`), so those charsets
/// are decoded here with encoding_rs `decode_with_bom_removal`; its own decoders (UTF-8,
/// UTF-7, UTF-16, the single-byte tables) never switch.
pub fn decode_charset(label: &str, bytes: &[u8]) -> Option<(String, bool)> {
    use mail_parser::Charset;
    let charset = Charset::from_label(label.trim().as_bytes())?;
    let multi_byte = match charset {
        Charset::Replacement => return None,
        Charset::ShiftJis => encoding_rs::SHIFT_JIS,
        Charset::Big5 => encoding_rs::BIG5,
        Charset::EucJp => encoding_rs::EUC_JP,
        Charset::EucKr => encoding_rs::EUC_KR,
        Charset::Gb18030 => encoding_rs::GB18030,
        Charset::Gbk => encoding_rs::GBK,
        Charset::Iso2022Jp => encoding_rs::ISO_2022_JP,
        Charset::Ibm866 => encoding_rs::IBM866,
        Charset::XMacCyrillic => encoding_rs::X_MAC_CYRILLIC,
        Charset::XUserDefined => encoding_rs::X_USER_DEFINED,
        _ => {
            let (text, malformed) = charset.decode_checked(bytes);
            return Some((text.into_owned(), malformed));
        }
    };
    let (text, malformed) = multi_byte.decode_with_bom_removal(bytes);
    Some((text.into_owned(), malformed))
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
    let headers = header_fields(&root);
    let mut walk = Walk {
        caps,
        bytes,
        parts: Vec::new(),
        problems: Vec::new(),
        unterminated: false,
        multipart: None,
        containers: Vec::new(),
        total_cut: None,
        inner_left: caps.max_parts,
        inner_dropped: 0,
        boundaries_dropped: 0,
    };
    if root_cut {
        walk.header_cut("0", &root);
    }
    charset_problems("0", &root, &TOP_DECODED, &mut walk.problems);
    if root.is_multipart() {
        walk.container(root, "", 1, None);
    } else {
        // The root header block is named "0" above.
        walk.visit(root, "1".to_string(), 0, true, None);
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
    let envelope = Envelope::build(&headers, caps.max_list_items, &mut walk.problems);
    Ok(Message {
        envelope,
        headers,
        parts: walk.parts,
        problems: walk.problems,
        index,
    })
}

/// The header fields of a part in order: the name as written, the value unfolded and
/// trimmed (the text form where mail-parser has one, else the raw bytes read lossily). A
/// text that names a charset of the replacement encoding is kept as written: decoded, it
/// would be one U+FFFD.
fn header_fields(part: &MessagePart<'_>) -> Vec<(String, String)> {
    part.headers()
        .iter()
        .map(|header| {
            let value = match header.value().as_text() {
                Some(text) if !charset::scan(header.raw_value()).replacement => unfold(text),
                _ => unfold(&String::from_utf8_lossy(header.raw_value())),
            };
            (header.raw_name().to_string(), value)
        })
        .collect()
}

/// The fields of a message's own header block whose text mail-parser or `addr` decodes.
const TOP_DECODED: [&str; 8] = [
    "From", "Sender", "Reply-To", "To", "Cc", "Bcc", "Subject", "Comments",
];

/// The fields of a part whose text or parameters are decoded.
const PART_DECODED: [&str; 3] = ["Content-Type", "Content-Disposition", "Content-Description"];

/// Names each field of `fields` in `part`'s header block that holds a charset label which
/// cannot be decoded: one [`Problem::UnknownCharset`] per field, in header order, with the
/// first such label.
fn charset_problems(
    id: &str,
    part: &MessagePart<'_>,
    fields: &[&str],
    problems: &mut Vec<Problem>,
) {
    let mut named: Vec<&str> = Vec::new();
    for header in part.headers().iter() {
        let Some(field) = fields
            .iter()
            .find(|f| f.eq_ignore_ascii_case(header.raw_name()))
        else {
            continue;
        };
        if named.contains(field) {
            continue;
        }
        if let Some(label) = charset::scan(header.raw_value()).first {
            named.push(field);
            problems.push(Problem::UnknownCharset {
                part: id.to_string(),
                field: (*field).to_string(),
                label,
            });
        }
    }
}

/// The raw value of the last field `name` of a part (the one mail-parser reads), unfolded.
fn last_raw(part: &MessagePart<'_>, name: &str) -> Option<String> {
    part.headers()
        .iter()
        .rev()
        .find(|h| h.raw_name().eq_ignore_ascii_case(name))
        .map(|h| unfold(&String::from_utf8_lossy(h.raw_value())))
}

/// The parameter `param` of the raw field as written, when it names a charset of the
/// replacement encoding (decoded, it would be one U+FFFD).
fn kept_raw(raw: Option<&str>, param: &str) -> Option<String> {
    // An RFC 2231 value names its charset before its first `'`; read it as the value of
    // an extended parameter.
    charset::raw_param(raw?, param, |value| {
        charset::scan(value.as_bytes()).replacement
            || charset::scan(format!("*={value}").as_bytes()).replacement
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
    /// The type of the multipart whose children are being visited.
    multipart: Option<String>,
    /// The multiparts whose children are being visited, outermost first (see
    /// [`Part::containers`]).
    containers: Vec<(String, String)>,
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

/// Whether a preamble looks like damaged structure rather than a note for readers without
/// MIME (RFC 2046 section 5.1.1, for example "This is a multi-part message in MIME format."):
/// The fixed preamble notes for readers without MIME, folded (white space runs as one space,
/// ASCII lowercase). Each is written word for word by the programs named, and says nothing
/// about the content.
pub const STANDARD_NOTES: &[&str] = &[
    // Thunderbird, Outlook and many mail libraries (PHPMailer, JavaMail); RFC 5173's example
    // mail in the corpus has it too.
    "this is a multi-part message in mime format.",
    // The same sentence without the hyphen, as other mail libraries write it.
    "this is a multipart message in mime format.",
    // Microsoft Word and Internet Explorer before a Single File Web Page (.mht), as seen in
    // saved archives.
    "this document is a single file web page, also known as a web archive file. if you are \
     seeing this message, your browser or editor doesn't support web archive files. please \
     download a browser that supports web archive.",
];

/// The most bytes of a preamble compared with [`STANDARD_NOTES`]: longer than the longest note
/// with room for doubled white space. A longer preamble is no standard note, so the fold never
/// runs over a large text.
const STANDARD_NOTE_MAX: usize = 1024;

/// Whether `text`, a preamble, is one of [`STANDARD_NOTES`]: its words joined by one space and
/// in ASCII lowercase equal a note.
fn is_standard_note(text: &[u8]) -> bool {
    if text.len() > STANDARD_NOTE_MAX {
        return false;
    }
    let folded: Vec<u8> = text
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(&b' ')
        .to_ascii_lowercase();
    STANDARD_NOTES
        .iter()
        .any(|n| n.as_bytes() == folded.as_slice())
}

/// a line that starts with `--` (a delimiter of some kind), or a header field (`Name: value`,
/// the name of RFC 5322 section 2.2 characters) as its first line that is not blank.
fn looks_like_structure(text: &[u8]) -> bool {
    let mut lines = text.split(|&b| b == b'\n');
    if lines.clone().any(|line| line.starts_with(b"--")) {
        return true;
    }
    lines
        .find(|line| line.iter().any(|b| !b.is_ascii_whitespace()))
        .is_some_and(|line| {
            let name_len = line
                .iter()
                .take_while(|&&b| (33..=126).contains(&b) && b != b':')
                .count();
            name_len > 0 && line.get(name_len) == Some(&b':')
        })
}

/// The starts of the lines of `hay` (its start and each byte after a `\n`) where `needle`
/// begins, as a delimiter must (RFC 2046 section 5.1.1). Each line start compares at most
/// `needle.len()` bytes, which lie inside that line or the next, so the scan reads each byte
/// at most twice whatever the boundary's length.
fn line_starts<'a>(hay: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    std::iter::once(0)
        .chain(
            hay.iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| i + 1),
        )
        .filter(move |&i| hay.get(i..).is_some_and(|rest| rest.starts_with(needle)))
}

/// The first line of `hay` that starts with `needle`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    line_starts(hay, needle).next()
}

/// The last line of `hay` that starts with `needle`.
fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    line_starts(hay, needle).last()
}

/// Whether the header block of `part`, cut by a cap, holds more `Content-*` fields than were
/// read: a field past the cut may name the type, transfer encoding or disposition of the
/// body. Counted on the raw block (a line that starts with a field name, folds skipped)
/// against the fields mail-parser kept, so a field written in any case or with blanks
/// before its colon counts.
fn content_fields_cut(part: &MessagePart<'_>) -> bool {
    let raw = part.raw_headers();
    work::add(raw.len() as u64);
    let is_content = |name: &[u8]| {
        name.len() > CONTENT_PREFIX.len()
            && name[..CONTENT_PREFIX.len()].eq_ignore_ascii_case(CONTENT_PREFIX)
    };
    let written = raw
        .split(|&b| b == b'\n')
        .filter(|line| !line.first().is_some_and(|b| matches!(b, b' ' | b'\t')))
        .filter_map(|line| {
            let colon = line.iter().position(|&b| b == b':')?;
            let name = line[..colon].trim_ascii_end();
            Some(name)
        })
        .filter(|name| is_content(name))
        .count();
    let read = part
        .headers()
        .iter()
        .filter(|h| is_content(h.raw_name().trim().as_bytes()))
        .count();
    written > read
}

/// The start of the names of the MIME fields of a part (RFC 2045 section 9: `Content-Type`,
/// `Content-Transfer-Encoding`, `Content-Disposition` and the others).
const CONTENT_PREFIX: &[u8] = b"content-";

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

    /// The children of a multipart, at `depth`, with ids under `prefix`, inside the nested
    /// message `in_message` (`None`: the message itself).
    fn container(
        &mut self,
        part: MessagePart<'_>,
        prefix: &str,
        depth: u32,
        in_message: Option<&str>,
    ) {
        if part.flags().contains(PartFlags::UNTERMINATED) {
            self.unterminated = true;
        }
        let multipart = part.content_type().map(|ct| match ct.subtype() {
            Some(subtype) => format!("{}/{}", ct.ctype(), subtype).to_ascii_lowercase(),
            None => ct.ctype().to_ascii_lowercase(),
        });
        self.outside_text(&part, prefix, "preamble");
        self.containers
            .push((prefix.to_string(), multipart.clone().unwrap_or_default()));
        let outer = std::mem::replace(&mut self.multipart, multipart);
        for (index, child) in part.children().enumerate() {
            self.visit(child, child_id(prefix, index + 1), depth, false, in_message);
        }
        self.multipart = outer;
        self.containers.pop();
        self.outside_text(&part, prefix, "epilogue");
    }

    /// Names the preamble or the epilogue of the multipart `part` (id `prefix`, empty for the
    /// message's own) when it holds more than white space: a preamble that does not look like
    /// structure as a note ([`Problem::PreambleNote`]), else as text outside the parts. The preamble runs from the body's
    /// start to the first delimiter, the epilogue from the close delimiter to the part's end;
    /// a multipart without children or without its close delimiter is named by its own
    /// problems instead. Each byte is scanned once: the regions of a multipart lie between
    /// its children, never inside them.
    fn outside_text(&mut self, part: &MessagePart<'_>, prefix: &str, place: &'static str) {
        let Some(boundary) = part.boundary() else {
            return;
        };
        let (Some(first), Some(last)) = (part.children().next(), part.children().last()) else {
            return;
        };
        let at = |offset: u32| usize::try_from(offset).unwrap_or(usize::MAX);
        let delimiter = format!("--{boundary}");
        let text = if place == "preamble" {
            let Some(region) = self
                .bytes
                .get(at(part.offset_body())..at(first.offset_header()))
            else {
                return;
            };
            work::add(region.len() as u64);
            match rfind(region, delimiter.as_bytes()) {
                Some(end) => &region[..end],
                None => return,
            }
        } else {
            let Some(region) = self.bytes.get(at(last.offset_end())..at(part.offset_end())) else {
                return;
            };
            work::add(region.len() as u64);
            let close = format!("{delimiter}--");
            match find(region, close.as_bytes()) {
                Some(start) => &region[start + close.len()..],
                None => return,
            }
        };
        if text.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        let part = (!prefix.is_empty()).then(|| prefix.to_string());
        self.problems
            .push(if place == "preamble" && !looks_like_structure(text) {
                Problem::PreambleNote {
                    part,
                    standard: is_standard_note(text),
                }
            } else {
                Problem::TextOutside { part, place }
            });
    }

    fn visit(
        &mut self,
        part: MessagePart<'_>,
        id: String,
        depth: u32,
        nested_root: bool,
        in_message: Option<&str>,
    ) {
        if self.over_cap(&part) {
            return;
        }
        if !nested_root && part.flags().contains(PartFlags::HEADER_LIMIT) {
            self.header_cut(&id, &part);
        }
        match part.kind() {
            PartKind::Multipart => {
                self.container(part, &id, depth.saturating_add(1), in_message);
            }
            PartKind::Message(nested) => {
                self.leaf(part, id.clone(), depth, in_message);
                let root = nested.root_part();
                if self.over_cap(&root) {
                    return;
                }
                if root.flags().contains(PartFlags::HEADER_LIMIT) {
                    self.header_cut(&id, &root);
                }
                if root.is_multipart() {
                    self.container(root, &id, depth.saturating_add(2), Some(&id));
                } else {
                    let child = child_id(&id, 1);
                    // The body of a nested message is in no multipart.
                    let outer = self.multipart.take();
                    self.visit(root, child, depth.saturating_add(1), true, Some(&id));
                    self.multipart = outer;
                }
            }
            _ => self.leaf(part, id, depth, in_message),
        }
    }

    fn leaf(&mut self, part: MessagePart<'_>, id: String, depth: u32, in_message: Option<&str>) {
        let flags = part.flags();
        let content_type = part.content_type();
        // RFC 2045 5.2: a part without a type is `text/plain`; RFC 2046 5.1.5: in a
        // `multipart/digest` it is `message/rfc822` (mail-parser reads it as a message too).
        let default_type = if self.multipart.as_deref() == Some("multipart/digest") {
            "message/rfc822"
        } else {
            "text/plain"
        };
        let media_type = content_type.map_or_else(
            || default_type.to_string(),
            |ct| match ct.subtype() {
                Some(subtype) => format!("{}/{}", ct.ctype(), subtype),
                None => ct.ctype().to_string(),
            },
        );
        let raw_type = last_raw(&part, "Content-Type");
        let raw_disposition = last_raw(&part, "Content-Disposition");
        let params: Vec<(String, String)> = content_type
            .map(|ct| {
                ct.attributes()
                    .map(|(n, v)| {
                        let value =
                            kept_raw(raw_type.as_deref(), n).unwrap_or_else(|| v.to_string());
                        (n.to_string(), value)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // As mail-parser's `attachment_name`: the disposition's `filename`, else the type's
        // `name`; a replacement-encoding value as written.
        let disposition = part.content_disposition();
        let filename = disposition
            .and_then(|cd| cd.attribute("filename"))
            .map(|v| {
                kept_raw(raw_disposition.as_deref(), "filename").unwrap_or_else(|| v.to_string())
            })
            .or_else(|| {
                params
                    .iter()
                    .find(|(n, _)| n == "name")
                    .map(|(_, v)| v.clone())
            });
        charset_problems(&id, &part, &PART_DECODED, &mut self.problems);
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
        let content_cut = flags.contains(PartFlags::HEADER_LIMIT) && content_fields_cut(&part);
        let mut inner = Vec::new();
        let (decoded_len, bytes, cut) = if flags.contains(PartFlags::SEARCH_LIMIT) {
            // Encoded nested messages are off, so every part's offsets are in the input.
            self.problems.push(Problem::SearchCut {
                part: id.clone(),
                offset: u64::from(part.offset_header()),
            });
            inner = self.inner_names(&part);
            (0, None, Some(Cut::NotOpened))
        } else if content_cut {
            // A `Content-*` field past the header cap may have named the transfer encoding,
            // a multipart type or the disposition: the body is not given as if it were
            // decoded. The cut block is named where the part is visited.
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
            role: PartRole::of(&part),
            disposition: disposition.map(|cd| cd.ctype().to_ascii_lowercase()),
            filename,
            headers: header_fields(&part),
            in_message: in_message.map(str::to_string),
            multipart: self.multipart.clone(),
            containers: self.containers.clone(),
            header_cut: flags.contains(PartFlags::HEADER_LIMIT),
            content_cut,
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
