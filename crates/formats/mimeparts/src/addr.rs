// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Address lists and Message-ID lists, read from the raw field value with own code
//! (RFC 5322 sections 3.4 and 3.6.4, with the obsolete forms of 4.4 and 4.5.4), so
//! mail-parser's address and id parsers never run on a raw field. One pass, no recursion:
//! comments nest by a counter, so `((((` cannot grow the stack. Display names are decoded
//! (RFC 2047) only after the list is split, so an encoded comma cannot split it.

use mail_parser::HeaderForm;

/// One mailbox of an address field.
///
/// - `address` is the addr-spec as written without comments and folding white space (an
///   obsolete route `@a,@b:` is dropped); `None` when the item is not an address. Then
///   `name` holds the item as written (trimmed), so nothing is guessed and nothing is lost:
///   `<Saved by Blink>`, `just words`, an unclosed quote or bracket.
/// - `name` is the display name with RFC 2047 encoded words decoded (also inside a quoted
///   name, as mail clients write them), comments dropped, white space runs as one space;
///   `None` when there is none. A comment after a bare address is not taken as a name.
/// - `group` is the name of the group the mailbox is in. An empty group
///   (`Undisclosed recipients:;`) is one entry with only `group` set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub name: Option<String>,
    pub address: Option<String>,
    pub group: Option<String>,
}

/// Skips a comment that starts at `at` (`(`), nested comments and quoted pairs included.
/// Returns the index after it, or `None` when it is not closed.
pub(crate) fn skip_comment(bytes: &[u8], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = at;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Skips a quoted string (or a domain literal when `close` is `]`) that starts at `at`.
/// Returns the index after it, or `None` when it is not closed.
fn skip_quoted(bytes: &[u8], at: usize, close: u8) -> Option<usize> {
    let mut i = at + 1;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\\' => i += 1,
            _ if byte == close => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Skips an angle-addr that starts at `at` (`<`), quoted strings and comments inside
/// included. Returns the index after `>`, or `None` when it is not closed.
fn skip_angle(bytes: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while let Some(&byte) = bytes.get(i) {
        i = match byte {
            b'"' => skip_quoted(bytes, i, b'"')?,
            b'(' => skip_comment(bytes, i)?,
            b'>' => return Some(i + 1),
            _ => i + 1,
        };
    }
    None
}

/// Parses an address field into its mailboxes, at most `max` of them; the second value
/// counts the mailboxes past `max`, which are not built.
pub fn parse_mailboxes(raw: &str, max: usize) -> (Vec<Mailbox>, u64) {
    crate::work::add(raw.len() as u64);
    let mut list = List {
        out: Vec::new(),
        cut: 0,
        max,
        group: None,
        members: 0,
    };
    let bytes = raw.as_bytes();
    let mut start = 0;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let next = match byte {
            b'"' => skip_quoted(bytes, at, b'"'),
            b'[' => skip_quoted(bytes, at, b']'),
            b'(' => skip_comment(bytes, at),
            b'<' => skip_angle(bytes, at),
            b',' => {
                list.item(raw.get(start..at).unwrap_or_default(), false);
                start = at + 1;
                Some(at + 1)
            }
            b':' if list.group.is_none() => {
                list.group = Some(phrase(raw.get(start..at).unwrap_or_default()));
                list.members = 0;
                start = at + 1;
                Some(at + 1)
            }
            b';' if list.group.is_some() => {
                list.item(raw.get(start..at).unwrap_or_default(), false);
                list.end_group();
                start = at + 1;
                Some(at + 1)
            }
            _ => Some(at + 1),
        };
        match next {
            Some(next) => at = next,
            None => {
                // An unclosed quote, comment or bracket: the rest is one item, as written.
                list.item(raw.get(start..).unwrap_or_default(), true);
                return (list.out, list.cut);
            }
        }
    }
    list.item(raw.get(start..).unwrap_or_default(), false);
    (list.out, list.cut)
}

struct List {
    out: Vec<Mailbox>,
    cut: u64,
    max: usize,
    /// The open group's name; `Some("")` for a group without a name.
    group: Option<String>,
    /// The items met in the open group, cut ones included.
    members: usize,
}

impl List {
    fn push(&mut self, build: impl FnOnce(Option<String>) -> Mailbox) {
        if self.out.len() < self.max {
            let mailbox = build(self.group.clone());
            self.out.push(mailbox);
        } else {
            self.cut += 1;
        }
    }

    fn item(&mut self, text: &str, broken: bool) {
        let item = if broken { None } else { Item::of(text) };
        let item = match item {
            Some(Item::Empty) => return,
            Some(item) => item,
            None if text.trim().is_empty() => return,
            None => Item::Unread,
        };
        self.members += 1;
        self.push(|group| match item {
            Item::Empty | Item::Unread => Mailbox {
                name: Some(text.trim().to_string()),
                address: None,
                group,
            },
            Item::Mailbox { name, address } => Mailbox {
                name: name.map(|name| decode(&name)),
                address: Some(address),
                group,
            },
        });
    }

    fn end_group(&mut self) {
        if self.members == 0 {
            self.push(|group| Mailbox {
                name: None,
                address: None,
                group,
            });
        }
        self.group = None;
        self.members = 0;
    }
}

enum Item {
    /// Only white space and comments: skipped (RFC 5322 4.4 allows empty list items).
    Empty,
    /// Not an address.
    Unread,
    Mailbox {
        name: Option<String>,
        address: String,
    },
}

impl Item {
    /// Reads one list item: `phrase <addr-spec>` or a bare addr-spec. `None` when it is
    /// neither.
    fn of(text: &str) -> Option<Item> {
        let bytes = text.as_bytes();
        let mut at = 0;
        let mut angle = None;
        let mut content = false;
        while let Some(&byte) = bytes.get(at) {
            at = match byte {
                b'(' => skip_comment(bytes, at)?,
                b'"' => {
                    content = true;
                    skip_quoted(bytes, at, b'"')?
                }
                b'[' => {
                    content = true;
                    skip_quoted(bytes, at, b']')?
                }
                b'<' => {
                    if angle.is_some() {
                        return None;
                    }
                    let end = skip_angle(bytes, at)?;
                    angle = Some((at, end));
                    end
                }
                b' ' | b'\t' | b'\r' | b'\n' => at + 1,
                _ => {
                    if angle.is_some() {
                        // Words after the angle-addr.
                        return None;
                    }
                    content = true;
                    at + 1
                }
            };
        }
        match angle {
            Some((open, close)) => {
                let inner = text.get(open + 1..close - 1)?;
                let address = addr_spec(strip_route(inner)?)?;
                let name = phrase(text.get(..open)?);
                Some(Item::Mailbox {
                    name: (!name.is_empty()).then_some(name),
                    address,
                })
            }
            None if !content => Some(Item::Empty),
            None => Some(Item::Mailbox {
                name: None,
                address: addr_spec(text)?,
            }),
        }
    }
}

/// Drops an obsolete route (`@a.example,@b.example:`) before an addr-spec.
fn strip_route(inner: &str) -> Option<&str> {
    let bytes = inner.as_bytes();
    let mut at = 0;
    // The first character that is not white space or a comment.
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => at += 1,
            b'(' => at = skip_comment(bytes, at)?,
            b'@' => {
                let colon = bytes.get(at..)?.iter().position(|&b| b == b':')?;
                return inner.get(at + colon + 1..);
            }
            _ => return Some(inner),
        }
    }
    Some(inner)
}

/// RFC 5322 atext, and any non-ASCII character (RFC 6532).
fn is_atext(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&byte) || byte >= 0x80
}

/// Reads an addr-spec: words and dots, one `@`, then atoms and dots or a domain literal.
/// Comments and white space between the tokens are dropped; quoted strings and literals are
/// kept as written. `None` when the text is not exactly that.
fn addr_spec(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    // Tokens of the local part, of the domain; whether the domain is a literal.
    let (mut local, mut domain, mut literal) = (0usize, 0usize, false);
    let mut seen_at = false;
    while let Some(&byte) = bytes.get(at) {
        let end = match byte {
            b' ' | b'\t' | b'\r' | b'\n' => {
                at += 1;
                continue;
            }
            b'(' => {
                at = skip_comment(bytes, at)?;
                continue;
            }
            b'@' if !seen_at => {
                seen_at = true;
                at + 1
            }
            b'"' if !seen_at => {
                local += 1;
                skip_quoted(bytes, at, b'"')?
            }
            b'[' if seen_at && domain == 0 => {
                literal = true;
                domain += 1;
                skip_quoted(bytes, at, b']')?
            }
            b'.' if !literal => at + 1,
            _ if is_atext(byte) && !literal => {
                if seen_at {
                    domain += 1;
                } else {
                    local += 1;
                }
                at + bytes
                    .get(at..)?
                    .iter()
                    .take_while(|&&b| is_atext(b))
                    .count()
            }
            _ => return None,
        };
        out.push_str(text.get(at..end)?);
        at = end;
    }
    (seen_at && local > 0 && domain > 0).then_some(out)
}

/// The text of a phrase: comments dropped, quoted strings unquoted, white space runs as one
/// space, trimmed. Not decoded.
fn phrase(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => {
                space = true;
                at += 1;
            }
            b'(' => {
                // A comment separates words like white space.
                space = true;
                at = skip_comment(bytes, at).unwrap_or(bytes.len());
            }
            _ => {
                if space && !out.is_empty() {
                    out.push(' ');
                }
                space = false;
                if byte == b'"' {
                    let end = skip_quoted(bytes, at, b'"').unwrap_or(bytes.len());
                    let inner = text.get(at + 1..end.saturating_sub(1).max(at + 1));
                    unescape(inner.unwrap_or_default(), &mut out);
                    at = end;
                } else {
                    let end = at
                        + 1
                        + bytes.get(at + 1..).map_or(0, |rest| {
                            rest.iter()
                                .take_while(|&&b| {
                                    !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'(' | b'"')
                                })
                                .count()
                        });
                    out.push_str(text.get(at..end).unwrap_or_default());
                    at = end;
                }
            }
        }
    }
    out
}

/// Appends a quoted string's content with its quoted pairs resolved.
fn unescape(inner: &str, out: &mut String) {
    let mut escaped = false;
    for c in inner.chars() {
        if c == '\\' && !escaped {
            escaped = true;
        } else {
            out.push(c);
            escaped = false;
        }
    }
}

/// Decodes RFC 2047 encoded words in a name through mail-parser's unstructured text decoder
/// (the form of `Subject`, not an address parser).
fn decode(name: &str) -> String {
    if !name.contains("=?") {
        return name.to_string();
    }
    HeaderForm::Text
        .parse(name.as_bytes())
        .value()
        .as_text()
        .map_or_else(|| name.to_string(), str::to_string)
}

/// Parses a list of Message-IDs (`<id>`), at most `max` of them; the second value counts
/// the ids past `max`, which are not built. Each id is given without its brackets, with
/// comments and white space inside dropped. Text outside brackets (the obsolete phrases of
/// In-Reply-To, comments, quoted strings) is skipped; an id without brackets is not
/// guessed; an unclosed bracket, quote or comment ends the list.
pub fn parse_ids(raw: &str, max: usize) -> (Vec<String>, u64) {
    crate::work::add(raw.len() as u64);
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut cut = 0u64;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let next = match byte {
            b'"' => skip_quoted(bytes, at, b'"'),
            b'(' => skip_comment(bytes, at),
            b'<' => skip_angle(bytes, at).inspect(|&end| {
                let inner = raw.get(at + 1..end - 1).unwrap_or_default();
                if out.len() < max {
                    let id = id_text(inner);
                    if !id.is_empty() {
                        out.push(id);
                    }
                } else if !id_text(inner).is_empty() {
                    cut += 1;
                }
            }),
            _ => Some(at + 1),
        };
        match next {
            Some(next) => at = next,
            None => break,
        }
    }
    (out, cut)
}

/// The text of an id: comments and white space dropped, quoted strings kept as written.
fn id_text(inner: &str) -> String {
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let end = match byte {
            b' ' | b'\t' | b'\r' | b'\n' => {
                at += 1;
                continue;
            }
            b'(' => {
                at = skip_comment(bytes, at).unwrap_or(bytes.len());
                continue;
            }
            b'"' => skip_quoted(bytes, at, b'"').unwrap_or(bytes.len()),
            _ => at + 1,
        };
        // Only ASCII bytes end a step outside a quoted string; multi-byte characters are
        // copied whole by extending to the next char boundary.
        let end = (end..=bytes.len())
            .find(|&e| inner.is_char_boundary(e))
            .unwrap_or(bytes.len());
        out.push_str(inner.get(at..end).unwrap_or_default());
        at = end;
    }
    out
}
