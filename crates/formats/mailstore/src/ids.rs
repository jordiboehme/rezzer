// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

/// Length of every key in lowercase hex digits (96 bits, see the crate docs).
pub const KEY_HEX: usize = 24;

const ID_PREFIX: &[u8] = b"rezzer-mail-id\0";
const CONTENT_PREFIX: &[u8] = b"rezzer-mail-content\0";
const RAW_CONTENT_PREFIX: &[u8] = b"rezzer-mail-content-raw\0";

/// The key of one mail: [`KEY_HEX`] lowercase hex digits. Only this crate makes one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MailKey(String);

impl MailKey {
    /// The key as text, safe in a file name, a wikilink and a table cell ([`is_key_safe`]).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hex_prefix(hasher: Sha256) -> MailKey {
    let digest = hasher.finalize();
    let mut out = String::with_capacity(KEY_HEX);
    for byte in digest.iter().take(KEY_HEX / 2) {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 15), 16).unwrap_or('0'));
    }
    MailKey(out)
}

/// Normalizes the raw value of a Message-ID, In-Reply-To or References entry, by this rule
/// (the plan's decision 2): "Unfold, drop CFWS comments outside quoted strings, take the text
/// between the first `<` and the next `>` when there is one (else the trimmed value), remove
/// whitespace outside quoted strings; split at the last `@` and lowercase only the part after
/// it (Unicode lowercase, then NFC); the local part stays exactly as written (RFC 5322 makes
/// it case-sensitive). An empty result or `<>` is no Message-ID (content key)."
///
/// Rulings on top:
/// - A `<` with no `>` reads as if closed at the end (`<abc@x` is `abc@x`), and a bare value
///   without brackets is its trimmed value (`abc@x`). Further `<` inside the bracket text are
///   dropped (`<<a@x>` is `a@x`).
/// - Comments are dropped only outside the angle brackets (RFC 5322 allows none inside); a
///   `(` or `)` between the brackets is text as written. Reason: two different mails sharing
///   a key is a wrong value, and a comment eating the rest of `<a(b@x>` would do that.
/// - Whitespace inside the brackets is removed as the rule says, so `<a b@x>` is `ab@x`.
/// - `<`, `>`, `(`, `)` and `@` inside a quoted string are text; the split is at the last `@`
///   outside quotes, and an id with an empty local part or an empty domain (`<@>`, `<a@>`,
///   `<@x>`) is no id.
///
/// Returns `None` for no usable id.
pub fn normalize_id(raw: &str) -> Option<String> {
    let mut bare = String::with_capacity(raw.len());
    let mut inner: Option<String> = None;
    let mut in_quote = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for c in raw.chars() {
        if let Some(inner) = inner.as_mut() {
            if in_quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_quote = false;
                }
                // A line break inside a quote is folding, not text.
                if c != '\r' && c != '\n' {
                    inner.push(c);
                }
            } else {
                match c {
                    '>' => break,
                    '<' => {}
                    '"' => {
                        in_quote = true;
                        inner.push(c);
                    }
                    _ if c.is_whitespace() => {}
                    _ => inner.push(c),
                }
            }
            continue;
        }
        if depth > 0 {
            // Inside a comment: a quoted pair is skipped, nesting counts.
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
            }
            continue;
        }
        if in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quote = false;
            }
            if c != '\r' && c != '\n' {
                bare.push(c);
            }
            continue;
        }
        match c {
            '(' => {
                depth = 1;
                // A comment separates like a space.
                bare.push(' ');
            }
            '"' => {
                in_quote = true;
                bare.push(c);
            }
            '<' => inner = Some(String::new()),
            '\r' | '\n' => bare.push(' '),
            _ => bare.push(c),
        }
    }
    let flat = match inner {
        Some(inner) => inner,
        None => remove_space_outside_quotes(bare.trim()),
    };
    if flat.is_empty() {
        return None;
    }
    // The last `@` outside quotes splits local part and domain.
    let mut at = None;
    let mut in_quote = false;
    let mut escaped = false;
    for (i, c) in flat.char_indices() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quote = false;
            }
        } else if c == '"' {
            in_quote = true;
        } else if c == '@' {
            at = Some(i);
        }
    }
    match at {
        Some(at) if at == 0 || at + 1 == flat.len() => None,
        Some(at) => {
            let domain: String = flat[at + 1..].to_lowercase().nfc().collect();
            Some(format!("{}{domain}", &flat[..=at]))
        }
        None => Some(flat),
    }
}

fn remove_space_outside_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_quote = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_quote = false;
            }
            out.push(c);
        } else if c == '"' {
            in_quote = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// The key of a mail with a Message-ID: SHA-256 over `rezzer-mail-id\0` and the id, which
/// must come from [`normalize_id`].
pub fn id_key(normalized: &str) -> MailKey {
    let mut h = Sha256::new();
    h.update(ID_PREFIX);
    h.update(normalized.as_bytes());
    hex_prefix(h)
}

/// What the key of a mail without a Message-ID is made of.
pub struct ContentKeyInput<'a> {
    /// The Date field value as written.
    pub date: &'a str,
    /// The From field value as written.
    pub from: &'a str,
    /// The To field value as written.
    pub to: &'a str,
    /// The Subject field value as written.
    pub subject: &'a str,
    /// The transfer-decoded bytes of the first leaf part.
    pub first_part: &'a [u8],
}

/// The key of a mail without a Message-ID: SHA-256 over `rezzer-mail-content\0`, the four
/// fields (unfolded, each with its length in front) and the bytes of the first leaf part. The prefix
/// differs from the id prefix, so this is never equal to an [`id_key`].
pub fn content_key(input: &ContentKeyInput<'_>) -> MailKey {
    content_hash(CONTENT_PREFIX, input)
}

/// The key of a mail without a Message-ID whose first leaf part has no decoded bytes (cut by
/// a cap, or in a transfer encoding no reader knows): as [`content_key`], with
/// `input.first_part` holding the whole message as written. Its own prefix keeps it apart
/// from a [`content_key`] whose first part happens to hold the same bytes, and from an
/// [`id_key`].
pub fn raw_content_key(input: &ContentKeyInput<'_>) -> MailKey {
    content_hash(RAW_CONTENT_PREFIX, input)
}

fn content_hash(prefix: &[u8], input: &ContentKeyInput<'_>) -> MailKey {
    let mut h = Sha256::new();
    h.update(prefix);
    for field in [input.date, input.from, input.to, input.subject] {
        // Unfolding: a line break only carries the fold, the white space after it stays.
        let unfolded: String = field.chars().filter(|c| *c != '\r' && *c != '\n').collect();
        // A length in front, so no byte (a NUL included) can move a field boundary.
        h.update((unfolded.len() as u64).to_le_bytes());
        h.update(unfolded.as_bytes());
    }
    h.update(input.first_part);
    hex_prefix(h)
}

/// The key of the thread of a mail: the first References id that normalizes, else the first
/// In-Reply-To id that does, else the mail's own key. The ids are raw header values.
/// Threads are never joined by subject: a wrong link is worse than a missing one.
pub fn thread_key(references: &[String], in_reply_to: &[String], own: &MailKey) -> MailKey {
    references
        .iter()
        .chain(in_reply_to)
        .find_map(|raw| normalize_id(raw))
        .map_or_else(|| own.clone(), |id| id_key(&id))
}

/// The key of an attachment: the first [`KEY_HEX`] digits of the SHA-256 of its decoded
/// bytes, given as hex text (any case; the key is lowercase).
///
/// The input is the 64 hex digits of a SHA-256 (checked by a `debug_assert`); [`is_key_safe`]
/// is the guard for anything else.
pub fn attachment_key(sha256_hex: &str) -> String {
    debug_assert!(
        sha256_hex.len() == 64 && sha256_hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "attachment_key wants 64 hex digits"
    );
    sha256_hex
        .chars()
        .take(KEY_HEX)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether `s` is a key: exactly [`KEY_HEX`] characters of `[0-9a-f]`. Only such text may
/// become a file name or a link target.
pub fn is_key_safe(s: &str) -> bool {
    s.len() == KEY_HEX
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
