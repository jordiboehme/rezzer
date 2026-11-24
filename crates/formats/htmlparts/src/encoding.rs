// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finds the encoding of a page by the WHATWG rules and decodes it.
//!
//! Order of the evidence (the encoding sniffing algorithm of the HTML standard): a byte order
//! mark, the charset of the transport (the MIME type the page came with), the `<meta>`
//! declaration found by the prescan of the first 1,024 bytes (for XML also the XML
//! declaration), then the bytes themselves: valid UTF-8, else the statistical guess of
//! [`textenc::detect`]. Every decision is named by [`EncodingFrom`], and what could not be
//! used is named by [`EncodingNote`]; nothing is guessed silently.

use crate::Caps;
use encoding_rs::{Encoding, REPLACEMENT, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252, X_USER_DEFINED};

/// The prescan reads this many bytes (the HTML standard's number). Reason: the same as the
/// standard's, so a page reads the same here as in a browser.
const PRESCAN_BYTES: usize = 1024;

/// Bytes handed to the decoder at once. Reason: bounds the buffer reserved per piece; the
/// decoder keeps its state between pieces, so the result does not depend on it.
const DECODE_PIECE: usize = 64 << 10;

/// Where the encoding of a page came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingFrom {
    /// A byte order mark.
    Bom,
    /// The charset of the MIME type the page came with.
    Transport,
    /// A `<meta>` element in the first 1,024 bytes.
    Meta,
    /// The `encoding` of an XML declaration (XML only).
    XmlDeclaration,
    /// An XML page in UTF-16 with no byte order mark, known by the byte pattern of `<?xml`
    /// (XML only).
    XmlUtf16,
    /// The bytes are valid UTF-8, pure ASCII included, or were read as UTF-8 although a
    /// legacy label was declared (named in a note).
    Utf8,
    /// A statistical guess.
    Detected,
}

impl EncodingFrom {
    /// The token written to the output: `bom`, `transport`, `meta`, `xml-declaration`,
    /// `xml-utf-16`, `utf-8` or `detected`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Bom => "bom",
            Self::Transport => "transport",
            Self::Meta => "meta",
            Self::XmlDeclaration => "xml-declaration",
            Self::XmlUtf16 => "xml-utf-16",
            Self::Utf8 => "utf-8",
            Self::Detected => "detected",
        }
    }
}

/// Something about the encoding that the reader should say. A label is cut at
/// [`Caps::max_label_bytes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodingNote {
    /// A label that names no encoding Rezzer can read (unknown, or one of the "replacement"
    /// encodings such as `iso-2022-kr` and `hz-gb-2312`). The next evidence was used.
    UnknownLabel(String),
    /// The page declares a legacy encoding but its bytes are valid UTF-8 with non-ASCII
    /// text: a page saved again in UTF-8. The bytes were read as UTF-8.
    DeclaredButUtf8 {
        /// The label as written.
        declared: String,
    },
}

/// The result of [`sniff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sniffed {
    /// The encoding to decode with.
    pub encoding: &'static Encoding,
    /// The evidence that decided.
    pub from: EncodingFrom,
    /// The label the page or transport declared, as written (compare it without case), when
    /// one was used or overridden by UTF-8 bytes. `None` for a byte order mark and the guess.
    pub declared: Option<String>,
    /// What was skipped or overridden on the way.
    pub notes: Vec<EncodingNote>,
}

/// The text of a page and how its decoding went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// The text as UTF-8, without a byte order mark.
    pub text: String,
    /// Byte sequences that could not be decoded and became U+FFFD. A U+FFFD that the page
    /// itself holds is not counted.
    pub replaced: usize,
    /// Characters in `text`.
    pub chars: usize,
}

fn is_space(b: u8) -> bool {
    matches!(b, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

/// The encoding a label names, if Rezzer can read it. The "replacement" encodings are not
/// readable: they decode to one error character.
fn lookup(label: &[u8]) -> Option<&'static Encoding> {
    Encoding::for_label(label).filter(|e| *e != REPLACEMENT)
}

/// Cuts a label for a note or a record at `max` bytes, on a character boundary.
fn cut(label: &str, max: usize) -> String {
    let mut end = label.len().min(max);
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    label[..end].to_owned()
}

/// The `charset` parameter of a MIME type, as written (no quotes), or `None` when there is
/// none or it is empty. The parameter name is compared without case; a quoted value may hold
/// a `;`.
pub fn charset_param(mime: &str) -> Option<&str> {
    let b = mime.as_bytes();
    let mut i = 0;
    let mut first = true;
    while i <= b.len() {
        // One piece up to the next `;` outside quotes.
        let start = i;
        let mut quoted = false;
        while i < b.len() && (quoted || b[i] != b';') {
            if b[i] == b'"' {
                quoted = !quoted;
            }
            i += 1;
        }
        let piece = &mime[start..i];
        i += 1;
        if std::mem::take(&mut first) {
            continue;
        }
        let Some((name, value)) = piece.split_once('=') else {
            continue;
        };
        if name.trim_ascii().eq_ignore_ascii_case("charset") {
            let v = value.trim_ascii();
            let v = v
                .strip_prefix('"')
                .map_or(v, |r| r.strip_suffix('"').unwrap_or(r))
                .trim_ascii();
            return (!v.is_empty()).then_some(v);
        }
    }
    None
}

/// The encoding label of the page's own declaration in the first 1,024 bytes (the HTML
/// standard's prescan of `<meta charset>` and `<meta http-equiv=content-type content>`), as
/// written. Comments and the attributes of other tags are skipped. The first label that names
/// a readable encoding counts; a `meta` the input ends inside of is not read. The label is
/// not remapped: a UTF-16 or `x-user-defined` label comes back as written, while [`sniff`]
/// turns it into UTF-8 or windows-1252.
pub fn prescan(bytes: &[u8]) -> Option<String> {
    let mut hit = None;
    scan_meta(bytes, |label| {
        let label = label.trim_ascii();
        if lookup(label).is_some() {
            hit = Some(String::from_utf8_lossy(label).into_owned());
            true
        } else {
            false
        }
    });
    hit
}

/// Walks the first 1,024 bytes like the standard's prescan and hands each declared label to
/// `found`; stops when it returns true.
fn scan_meta<'a>(bytes: &'a [u8], mut found: impl FnMut(&'a [u8]) -> bool) {
    let b = &bytes[..bytes.len().min(PRESCAN_BYTES)];
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            // The end may share the dashes of the start: `<!-->` is a whole comment.
            match find(&b[i + 2..], b"-->") {
                Some(n) => i += 2 + n + 3,
                None => return,
            }
        } else if rest.len() > 5
            && rest[..5].eq_ignore_ascii_case(b"<meta")
            && (is_space(rest[5]) || rest[5] == b'/')
        {
            i += 5;
            match meta_label(b, &mut i) {
                Err(Eof) => return,
                Ok(Some(label)) => {
                    if found(label) {
                        return;
                    }
                }
                Ok(None) => {}
            }
        } else if rest.get(1).is_some_and(u8::is_ascii_alphabetic)
            || (rest.get(1) == Some(&b'/') && rest.get(2).is_some_and(u8::is_ascii_alphabetic))
        {
            i += 1;
            if b[i] == b'/' {
                i += 1;
            }
            while i < b.len() && !is_space(b[i]) && b[i] != b'>' {
                i += 1;
            }
            loop {
                match attribute(b, &mut i) {
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(Eof) => return,
                }
            }
        } else if matches!(rest.get(1), Some(b'!' | b'/' | b'?')) {
            match b[i..].iter().position(|&c| c == b'>') {
                Some(n) => i += n + 1,
                None => return,
            }
        } else {
            i += 1;
        }
    }
}

/// An attribute: the name in lower case and the value as written.
type Attr<'a> = (Vec<u8>, &'a [u8]);

/// The input ended inside a tag.
struct Eof;

/// Reads the attributes of a `meta` tag and gives the label it declares, if it declares one
/// (a `charset`, or a `content` with a charset next to `http-equiv=content-type`).
fn meta_label<'a>(b: &'a [u8], i: &mut usize) -> Result<Option<&'a [u8]>, Eof> {
    let mut got_pragma = false;
    let mut need_pragma: Option<bool> = None;
    let mut charset: Option<&[u8]> = None;
    // Only these three names matter; the first of each counts.
    let mut seen = [false; 3];
    while let Some((name, value)) = attribute(b, i)? {
        let slot = match name.as_slice() {
            b"http-equiv" => 0,
            b"content" => 1,
            b"charset" => 2,
            _ => continue,
        };
        if std::mem::replace(&mut seen[slot], true) {
            continue;
        }
        match slot {
            0 if value.eq_ignore_ascii_case(b"content-type") => got_pragma = true,
            1 if charset.is_none() => {
                if let Some(l) = charset_in_content(value) {
                    charset = Some(l);
                    need_pragma = Some(true);
                }
            }
            2 => {
                charset = Some(value);
                need_pragma = Some(false);
            }
            _ => {}
        }
    }
    Ok(match (need_pragma, charset) {
        (Some(true), _) if !got_pragma => None,
        (Some(_), Some(label)) => Some(label),
        _ => None,
    })
}

/// One attribute of a tag, as the standard's "get an attribute": the name in lower case, the
/// value as written. `None` at the closing `>`; the position stays on it.
fn attribute<'a>(b: &'a [u8], i: &mut usize) -> Result<Option<Attr<'a>>, Eof> {
    while *i < b.len() && (is_space(b[*i]) || b[*i] == b'/') {
        *i += 1;
    }
    match b.get(*i) {
        None => return Err(Eof),
        Some(b'>') => return Ok(None),
        Some(_) => {}
    }
    let mut name = Vec::new();
    loop {
        match *b.get(*i).ok_or(Eof)? {
            b'=' if !name.is_empty() => {
                *i += 1;
                break;
            }
            c if is_space(c) => {
                while b.get(*i).is_some_and(|&c| is_space(c)) {
                    *i += 1;
                }
                if *b.get(*i).ok_or(Eof)? != b'=' {
                    return Ok(Some((name, &[])));
                }
                *i += 1;
                break;
            }
            b'/' | b'>' => return Ok(Some((name, &[]))),
            c => name.push(c.to_ascii_lowercase()),
        }
        *i += 1;
    }
    while b.get(*i).is_some_and(|&c| is_space(c)) {
        *i += 1;
    }
    match *b.get(*i).ok_or(Eof)? {
        b'>' => Ok(Some((name, &[]))),
        q @ (b'"' | b'\'') => {
            let start = *i + 1;
            let n = b[start..].iter().position(|&c| c == q).ok_or(Eof)?;
            *i = start + n + 1;
            Ok(Some((name, &b[start..start + n])))
        }
        _ => {
            let start = *i;
            while b.get(*i).is_some_and(|&c| !is_space(c) && c != b'>') {
                *i += 1;
            }
            if *i >= b.len() {
                return Err(Eof);
            }
            Ok(Some((name, &b[start..*i])))
        }
    }
}

/// The standard's "extracting a character encoding from a meta element" on a `content` value.
fn charset_in_content(v: &[u8]) -> Option<&[u8]> {
    let mut pos = 0;
    loop {
        pos += find_ci(&v[pos..], b"charset")? + 7;
        while v.get(pos).is_some_and(|&c| is_space(c)) {
            pos += 1;
        }
        if v.get(pos) != Some(&b'=') {
            continue;
        }
        pos += 1;
        while v.get(pos).is_some_and(|&c| is_space(c)) {
            pos += 1;
        }
        return match *v.get(pos)? {
            q @ (b'"' | b'\'') => {
                let start = pos + 1;
                let n = v[start..].iter().position(|&c| c == q)?;
                Some(&v[start..start + n])
            }
            _ => {
                let n = v[pos..]
                    .iter()
                    .position(|&c| is_space(c) || c == b';')
                    .unwrap_or(v.len() - pos);
                Some(&v[pos..pos + n])
            }
        };
    }
}

/// The `encoding` of an XML declaration at the very start (after the byte order mark, which
/// the caller has handled), within the first 1,024 bytes.
fn xml_encoding(bytes: &[u8]) -> Option<&[u8]> {
    let b = &bytes[..bytes.len().min(PRESCAN_BYTES)];
    if !b.starts_with(b"<?xml") || !b.get(5).is_some_and(|&c| is_space(c)) {
        return None;
    }
    let end = find(b, b"?>")?;
    let d = &b[5..end];
    let mut i = 0;
    loop {
        while d.get(i).is_some_and(|&c| is_space(c)) {
            i += 1;
        }
        let start = i;
        while d.get(i).is_some_and(|&c| !is_space(c) && c != b'=') {
            i += 1;
        }
        let name = &d[start..i];
        while d.get(i).is_some_and(|&c| is_space(c)) {
            i += 1;
        }
        if name.is_empty() || d.get(i) != Some(&b'=') {
            return None;
        }
        i += 1;
        while d.get(i).is_some_and(|&c| is_space(c)) {
            i += 1;
        }
        let q = *d.get(i).filter(|&&c| c == b'"' || c == b'\'')?;
        let vs = i + 1;
        let n = d[vs..].iter().position(|&c| c == q)?;
        if name == b"encoding" {
            return Some(&d[vs..vs + n]);
        }
        i = vs + n + 1;
    }
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// Finds the encoding of a page, in the order of the standard and of spec section 5: a byte
/// order mark; `transport_charset` (the charset of the MIME type, see [`charset_param`]); the
/// `meta` declaration; for `xml` the XML declaration, or the UTF-16 byte pattern of an XML
/// declaration without a mark (appendix F of the XML standard); valid UTF-8; the statistical
/// guess.
///
/// A label that names no readable encoding is skipped with a note (once per label). A `meta`
/// or XML label of UTF-16 means UTF-8 (a page that can be read as ASCII up to the `meta` is
/// not UTF-16), and `x-user-defined` means windows-1252; a transport charset is never
/// remapped. Rezzer's call 10: when the encoding came from the transport charset or a `meta`,
/// is a single-byte legacy encoding, and the bytes are valid UTF-8 with at least one
/// multi-byte sequence, the page reads as UTF-8 with a note (it was saved again). An XML
/// declaration and a multi-byte legacy encoding are not overridden.
pub fn sniff(bytes: &[u8], transport_charset: Option<&str>, xml: bool, caps: &Caps) -> Sniffed {
    let mut notes = Vec::new();
    if let Some((encoding, _)) = Encoding::for_bom(bytes) {
        return Sniffed {
            encoding,
            from: EncodingFrom::Bom,
            declared: None,
            notes,
        };
    }
    let max = caps.max_label_bytes;
    let unknown = |notes: &mut Vec<EncodingNote>, label: String| {
        let note = EncodingNote::UnknownLabel(label);
        if !notes.contains(&note) {
            notes.push(note);
        }
    };
    // The label that decided: (label as written, encoding after the remap, evidence).
    let mut declared: Option<(String, &'static Encoding, EncodingFrom)> = None;
    if let Some(label) = transport_charset.map(str::trim_ascii)
        && !label.is_empty()
    {
        match lookup(label.as_bytes()) {
            Some(e) => declared = Some((label.to_owned(), e, EncodingFrom::Transport)),
            None => unknown(&mut notes, cut(label, max)),
        }
    }
    if declared.is_none() {
        scan_meta(bytes, |raw| match resolve(raw, max) {
            Ok((label, e)) => {
                declared = Some((label, e, EncodingFrom::Meta));
                true
            }
            Err(label) => {
                unknown(&mut notes, label);
                false
            }
        });
    }
    if declared.is_none() && xml {
        if let Some(encoding) = xml_utf16(bytes) {
            return Sniffed {
                encoding,
                from: EncodingFrom::XmlUtf16,
                declared: None,
                notes,
            };
        }
        if let Some(raw) = xml_encoding(bytes) {
            match resolve(raw, max) {
                Ok((label, e)) => declared = Some((label, e, EncodingFrom::XmlDeclaration)),
                Err(label) => unknown(&mut notes, label),
            }
        }
    }
    if let Some((label, encoding, from)) = declared {
        if from != EncodingFrom::XmlDeclaration
            && is_single_byte(encoding)
            && !bytes.is_ascii()
            && std::str::from_utf8(bytes).is_ok()
        {
            notes.push(EncodingNote::DeclaredButUtf8 {
                declared: cut(&label, max),
            });
            return Sniffed {
                encoding: UTF_8,
                from: EncodingFrom::Utf8,
                declared: Some(label),
                notes,
            };
        }
        return Sniffed {
            encoding,
            from,
            declared: Some(label),
            notes,
        };
    }
    let (encoding, _) = textenc::detect(bytes);
    Sniffed {
        encoding,
        from: if encoding == UTF_8 {
            EncodingFrom::Utf8
        } else {
            EncodingFrom::Detected
        },
        declared: None,
        notes,
    }
}

/// True for the single-byte legacy encodings of the Encoding standard (windows-125x,
/// windows-874, ISO-8859-x, IBM866, KOI8-R, KOI8-U, macintosh, x-mac-cyrillic). Reason for
/// the names: encoding_rs has no such query, and the list of the standard is closed.
fn is_single_byte(e: &'static Encoding) -> bool {
    let n = e.name();
    n.starts_with("windows-")
        || n.starts_with("ISO-8859-")
        || n.starts_with("KOI8-")
        || matches!(n, "IBM866" | "macintosh" | "x-mac-cyrillic")
}

/// The byte pattern of `<?xml` in UTF-16 without a mark (appendix F of the XML standard):
/// `3C 00 3F 00 78 00 6D 00 6C 00` is little endian, `00 3C 00 3F 00 78 00 6D 00 6C` big.
fn xml_utf16(bytes: &[u8]) -> Option<&'static Encoding> {
    if bytes.starts_with(b"<\0?\0x\0m\0l\0") {
        Some(UTF_16LE)
    } else if bytes.starts_with(b"\0<\0?\0x\0m\0l") {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// A label of the page as an encoding after the remaps, or the label cut for a note.
fn resolve(raw: &[u8], max: usize) -> Result<(String, &'static Encoding), String> {
    let raw = raw.trim_ascii();
    let label = String::from_utf8_lossy(raw);
    match lookup(raw) {
        Some(e) if e == UTF_16LE || e == UTF_16BE => Ok((label.into_owned(), UTF_8)),
        Some(e) if e == X_USER_DEFINED => Ok((label.into_owned(), WINDOWS_1252)),
        Some(e) => Ok((label.into_owned(), e)),
        None => Err(cut(&label, max)),
    }
}

/// Decodes `bytes` with the encoding `sniffed` chose. A byte order mark is removed when it
/// decided. It never fails: each byte sequence that cannot be decoded becomes U+FFFD and is
/// counted in [`Decoded::replaced`].
pub fn decode(bytes: &[u8], sniffed: &Sniffed) -> Decoded {
    let body = match (sniffed.from, Encoding::for_bom(bytes)) {
        (EncodingFrom::Bom, Some((_, n))) => &bytes[n..],
        _ => bytes,
    };
    let mut decoder = sniffed.encoding.new_decoder_without_bom_handling();
    let mut text = String::new();
    let mut replaced = 0;
    let mut rest = body;
    loop {
        let (mut piece, tail) = rest.split_at(rest.len().min(DECODE_PIECE));
        let last = tail.is_empty();
        loop {
            let need = decoder
                .max_utf8_buffer_length_without_replacement(piece.len())
                .unwrap_or_else(|| piece.len().saturating_mul(3).saturating_add(16));
            text.reserve(need);
            let (result, read) =
                decoder.decode_to_string_without_replacement(piece, &mut text, last);
            piece = &piece[read..];
            match result {
                encoding_rs::DecoderResult::InputEmpty => break,
                encoding_rs::DecoderResult::OutputFull => {}
                encoding_rs::DecoderResult::Malformed(..) => {
                    replaced += 1;
                    text.push('\u{FFFD}');
                }
            }
        }
        if last {
            break;
        }
        rest = tail;
    }
    let chars = text.chars().count();
    Decoded {
        text,
        replaced,
        chars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs as e;

    /// Pins `is_single_byte` over every encoding of encoding_rs, each named.
    #[test]
    fn single_byte_set_is_pinned_over_every_encoding() {
        let single = [
            e::IBM866,
            e::ISO_8859_2,
            e::ISO_8859_3,
            e::ISO_8859_4,
            e::ISO_8859_5,
            e::ISO_8859_6,
            e::ISO_8859_7,
            e::ISO_8859_8,
            e::ISO_8859_8_I,
            e::ISO_8859_10,
            e::ISO_8859_13,
            e::ISO_8859_14,
            e::ISO_8859_15,
            e::ISO_8859_16,
            e::KOI8_R,
            e::KOI8_U,
            e::MACINTOSH,
            e::WINDOWS_874,
            e::WINDOWS_1250,
            e::WINDOWS_1251,
            e::WINDOWS_1252,
            e::WINDOWS_1253,
            e::WINDOWS_1254,
            e::WINDOWS_1255,
            e::WINDOWS_1256,
            e::WINDOWS_1257,
            e::WINDOWS_1258,
            e::X_MAC_CYRILLIC,
        ];
        for enc in single {
            assert!(is_single_byte(enc), "{} is single-byte", enc.name());
        }
        // Not single-byte: the CJK multi-byte encodings, ISO-2022-JP, the Unicode ones,
        // `replacement` and `x-user-defined` (it only becomes windows-1252 for a meta label).
        let other = [
            e::BIG5,
            e::EUC_JP,
            e::EUC_KR,
            e::GB18030,
            e::GBK,
            e::ISO_2022_JP,
            e::SHIFT_JIS,
            e::UTF_16BE,
            e::UTF_16LE,
            e::UTF_8,
            e::REPLACEMENT,
            e::X_USER_DEFINED,
        ];
        for enc in other {
            assert!(!is_single_byte(enc), "{} is not single-byte", enc.name());
        }
    }
}
