// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `file` input: a `data:` URI parsed into a name, a declared type and the bytes.

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use rezzer_limits::MAX_MIME_BYTES;

use super::MCP_FILE_NOT_SUPPORTED;

/// The file name used for a data: URI without `;name=`.
pub(super) const DEFAULT_NAME: &str = "file";

/// Splits a data: header at `;`, but not inside a quoted string (RFC 2045): a backslash
/// escapes the next character inside quotes. The pieces are kept as written. The flag is
/// false when a quote is never closed: the header is then split at every `;` instead, so a
/// later `;base64` or `;name=` is still seen, and the declared type is not valid.
fn split_parameters(header: &str) -> (Vec<&str>, bool) {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (at, c) in header.char_indices() {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == ';' && !quoted {
            parts.push(&header[start..at]);
            start = at + 1;
        }
    }
    if quoted {
        return (header.split(';').collect(), false);
    }
    parts.push(&header[start..]);
    (parts, true)
}

/// A file sent inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileData {
    /// The name in the URI, else [`DEFAULT_NAME`].
    pub name: String,
    /// True when the URI gave a name (`;name=` with a value).
    pub named: bool,
    /// The type the sender declared, a detection hint and the transport charset: the first
    /// token (type and subtype lowercased) plus every parameter except `name` and `base64`,
    /// as written, in order, joined by `;`.
    pub mime: Option<String>,
    /// Why a declared type was dropped here (an unclosed quote, or longer than
    /// [`MAX_MIME_BYTES`]); the read names it in a note.
    pub refused: Option<rezzer_pipeline::MimeRefused>,
    pub bytes: Vec<u8>,
}

/// Parses the `file` input: `data:[<type>][;name=<percent-encoded name>][;<other>=<value>]
/// [;base64],<data>`. The data is base64 or percent-encoded. The URI is consumed: the
/// decoded bytes are the only copy left. The decoded size is counted before anything is
/// copied, so a file larger than `max` bytes is refused without decoding it, and the
/// output buffer is allocated once at that size.
pub fn parse_file_uri(uri: String, max: u64) -> Result<FileData, String> {
    let trimmed = uri.trim();
    if starts_with_ignore_case(trimmed, "mcp-file:") {
        return Err(MCP_FILE_NOT_SUPPORTED.to_string());
    }
    // Never a request: a web address is answered with how to give the page.
    if rezzer_pipeline::is_web_address(trimmed.as_bytes()) {
        return Err(rezzer_pipeline::NO_FETCH_TEXT.to_string());
    }
    if !starts_with_ignore_case(trimmed, "data:") {
        return Err(
            "file must be a data: URI, for example data:text/csv;name=a.csv;base64,<data>"
                .to_string(),
        );
    }
    let Some((header, data)) = trimmed["data:".len()..].split_once(',') else {
        return Err("the data: URI has no comma before the data".to_string());
    };
    let (pieces, balanced) = split_parameters(header);
    let tokens: Vec<&str> = pieces.into_iter().map(str::trim).collect();
    let mut mime: Option<String> = None;
    // Set once the type is past the cap: the rest of a huge header is not copied.
    let mut too_long = false;
    let mut name = None;
    let mut base64 = false;
    for (i, token) in tokens.iter().enumerate() {
        if i + 1 == tokens.len() && i > 0 && token.eq_ignore_ascii_case("base64") {
            base64 = true;
        } else if i == 0 {
            // The length is checked before the token is copied.
            if token.len() > MAX_MIME_BYTES {
                too_long = true;
            } else if token.contains('/') {
                mime = Some(token.to_ascii_lowercase());
            }
        } else if let Some((key, value)) = token.split_once('=') {
            if key.trim().is_empty() {
                continue;
            }
            if key.trim().eq_ignore_ascii_case("name") {
                let decoded = percent_encoding::percent_decode_str(value.trim())
                    .decode_utf8()
                    .map_err(|_| "the name in the data: URI is not valid UTF-8".to_string())?;
                name = Some(file_name(&decoded));
            } else if let Some(m) = mime.as_mut() {
                if m.len() + token.len() < MAX_MIME_BYTES {
                    m.push(';');
                    m.push_str(token);
                } else {
                    too_long = true;
                }
            }
        }
    }
    // The detector applies the same cap and shape check again for every caller; here the
    // value is dropped early so that it never grows past the cap: a long type token is not
    // copied and later parameters stop being added.
    let refused = if too_long || mime.as_ref().is_some_and(|m| m.len() > MAX_MIME_BYTES) {
        Some(rezzer_pipeline::MimeRefused::TooLong)
    } else if !balanced && mime.is_some() {
        Some(rezzer_pipeline::MimeRefused::UnclosedQuote)
    } else {
        None
    };
    let mime = mime.filter(|_| refused.is_none());
    let size = if base64 {
        base64_decoded_len(data.as_bytes())
    } else {
        percent_decoded_len(data.as_bytes())
    };
    if size as u64 > max {
        return Err(format!(
            "file is too large to send inline: {size} bytes, the limit is {max} bytes; give it by path"
        ));
    }
    let bytes = if base64 {
        decode_base64(data.as_bytes(), size)?
    } else {
        let mut bytes = Vec::with_capacity(size);
        bytes.extend(percent_encoding::percent_decode(data.as_bytes()));
        bytes
    };
    drop(uri);
    let name = name.filter(|n| !n.is_empty());
    Ok(FileData {
        named: name.is_some(),
        name: name.unwrap_or_else(|| DEFAULT_NAME.to_string()),
        mime,
        refused,
        bytes,
    })
}

/// The size base64 text decodes to, counted without copying: whitespace and padding are
/// not symbols, every four symbols are three bytes. Exact for valid input.
pub(super) fn base64_decoded_len(data: &[u8]) -> usize {
    let symbols = data
        .iter()
        .filter(|b| !b.is_ascii_whitespace() && **b != b'=')
        .count();
    symbols / 4 * 3 + (symbols % 4).saturating_sub(1)
}

/// The size percent-encoded text decodes to: every valid `%XX` escape is one byte, all
/// else stays as it is.
pub(super) fn percent_decoded_len(data: &[u8]) -> usize {
    let mut len = 0;
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'%'
            && data.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
            && data.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
        {
            i += 3;
        } else {
            i += 1;
        }
        len += 1;
    }
    len
}

/// Symbols per decode step; a multiple of 4, so every step but the last is whole quads.
pub(super) const BASE64_CHUNK: usize = 64 * 1024;

/// Decodes base64 into one buffer of `size` bytes (plus the decoder's small slack). Text
/// without whitespace is decoded in place; wrapped text goes through a small chunk buffer
/// that skips the whitespace, so the encoded text is never copied as a whole.
fn decode_base64(data: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let invalid = |e: base64::DecodeError, offset: usize| {
        let detail = match e {
            base64::DecodeError::InvalidByte(at, byte) => format!(
                "the character {:?} at symbol {} is not base64",
                char::from(byte),
                offset + at + 1
            ),
            base64::DecodeError::InvalidLength(_) => {
                "the length is not valid, the data may be cut off".to_string()
            }
            base64::DecodeError::InvalidLastSymbol { .. } => {
                "the last symbol is not valid, the data may be cut off".to_string()
            }
            base64::DecodeError::InvalidPadding => "the padding is not valid".to_string(),
        };
        format!("the base64 data in the data: URI is not valid: {detail}")
    };
    // decode_vec reserves its estimate, at most two bytes over the exact size.
    let mut out = Vec::with_capacity(size + 3);
    if !data.iter().any(u8::is_ascii_whitespace) {
        BASE64
            .decode_vec(data, &mut out)
            .map_err(|e| invalid(e, 0))?;
        return Ok(out);
    }
    let mut chunk = Vec::with_capacity(BASE64_CHUNK);
    let mut offset = 0;
    for &b in data {
        if b.is_ascii_whitespace() {
            continue;
        }
        chunk.push(b);
        if chunk.len() == BASE64_CHUNK {
            BASE64
                .decode_vec(&chunk, &mut out)
                .map_err(|e| invalid(e, offset))?;
            offset += chunk.len();
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        BASE64
            .decode_vec(&chunk, &mut out)
            .map_err(|e| invalid(e, offset))?;
    }
    Ok(out)
}

/// Standard base64; padding may be there or not.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The last component of a sent name, so a name like `../x/a.csv` is only `a.csv`.
fn file_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(uri: &str) -> FileData {
        parse_file_uri(uri.to_string(), 1 << 20).unwrap()
    }

    #[test]
    fn charset_parameter_is_kept() {
        let f = parse("data:text/html;charset=windows-1252;name=a.html;base64,PGh0bWw+");
        assert_eq!(f.mime.as_deref(), Some("text/html;charset=windows-1252"));
        assert_eq!(f.name, "a.html");
        assert_eq!(f.bytes, b"<html>");
    }

    #[test]
    fn the_name_and_base64_parameters_are_not_part_of_the_mime() {
        let f = parse("data:Text/CSV;name=a.csv;base64,YSxi");
        assert_eq!(f.mime.as_deref(), Some("text/csv"));
        let g = parse("data:text/html;name=a.html;charset=Shift_JIS;format=x,%3Chtml%3E");
        assert_eq!(
            g.mime.as_deref(),
            Some("text/html;charset=Shift_JIS;format=x")
        );
        // A data: URI without a type has no MIME, whatever the parameters.
        assert_eq!(parse("data:;charset=utf-8,abc").mime, None);
    }

    #[test]
    fn a_quoted_semicolon_does_not_split_a_parameter() {
        let f = parse("data:text/html;charset=\"a;b\";name=x.html,abc");
        assert_eq!(f.mime.as_deref(), Some("text/html;charset=\"a;b\""));
        assert_eq!(f.name, "x.html");
        // A quoted name that holds `;base64` is not the encoding flag.
        let g = parse("data:text/plain;name=\"x;base64\",abc");
        assert_eq!(g.bytes, b"abc");
        // A backslash escapes a quote inside a quoted string.
        let h = parse("data:text/plain;a=\"x\\\";y\";charset=utf-8,abc");
        assert_eq!(
            h.mime.as_deref(),
            Some("text/plain;a=\"x\\\";y\";charset=utf-8")
        );
    }

    #[test]
    fn a_token_with_an_empty_key_is_dropped() {
        let f = parse("data:text/html;=x;charset=utf-8,abc");
        assert_eq!(f.mime.as_deref(), Some("text/html;charset=utf-8"));
    }

    #[test]
    fn a_huge_header_is_cut_by_the_cap_and_the_data_still_reads() {
        let long = "a".repeat(2 * 1024 * 1024);
        let f = parse(&format!("data:text/html;charset={long};name=a.html,abc"));
        assert_eq!(f.mime, None);
        assert_eq!(f.name, "a.html");
        assert_eq!(f.bytes, b"abc");
        // Many small parameters add up to the same cap.
        let many = "x=1;".repeat(200_000);
        assert_eq!(
            parse(&format!("data:text/html;{many}charset=a,abc")).mime,
            None
        );
        // The cap moves both ways: 256 bytes are kept, 257 are not.
        let at = |n: usize| {
            let head = "text/html;charset=";
            format!("data:{head}{},abc", "a".repeat(n - head.len()))
        };
        assert_eq!(parse(&at(256)).mime.map(|m| m.len()), Some(256));
        assert_eq!(parse(&at(256)).refused, None);
        assert_eq!(parse(&at(257)).mime, None);
        // The dropped type is named for the read.
        assert_eq!(
            parse(&at(257)).refused,
            Some(rezzer_pipeline::MimeRefused::TooLong)
        );
        assert_eq!(f.refused, Some(rezzer_pipeline::MimeRefused::TooLong));
    }

    #[test]
    fn an_unbalanced_quote_drops_the_type_but_not_the_encoding() {
        let f = parse("data:text/html;charset=\"x;name=a.html;base64,PGh0bWw+");
        assert_eq!(f.mime, None);
        assert_eq!(f.name, "a.html");
        assert_eq!(f.bytes, b"<html>");
        let g = parse("data:text/html;charset=\"x;base64,PGh0bWw+");
        assert_eq!(g.mime, None);
        assert_eq!(g.bytes, b"<html>");
        assert_eq!(f.refused, Some(rezzer_pipeline::MimeRefused::UnclosedQuote));
        // Without a type there is no type to drop.
        assert_eq!(parse("data:;x=\"a,abc").refused, None);
    }

    #[test]
    fn a_huge_type_token_gives_no_type() {
        let long = "a".repeat(2 * 1024 * 1024);
        assert_eq!(parse(&format!("data:{long}/html,abc")).mime, None);
        assert_eq!(
            parse(&format!("data:{long}/html,abc")).refused,
            Some(rezzer_pipeline::MimeRefused::TooLong)
        );
    }
}
