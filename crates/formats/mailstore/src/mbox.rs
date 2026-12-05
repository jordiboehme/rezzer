// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A bounded splitter for mbox files.
//!
//! A message starts at a separator: a line that begins with `From `, a sender and an asctime
//! date that parses ([`parse_separator`]). A `From ` line without such a date stays body text
//! of the message it is in and is reported as [`MboxEvent::UndatedFrom`]: a wrong split is a
//! wrong value, a merge that is said out loud is not. mail-parser's own iterator splits at
//! every `From ` line; this is the one place where the two differ.
//!
//! Every byte of the file ends in exactly one [`MboxEvent::Preamble`], [`MboxEvent::Message`]
//! or [`MboxEvent::TooLarge`] span; the spans follow each other and their lengths sum to the
//! file length. The hash and the head of a message are over its unquoted contents
//! ([`unquote`]), which are shorter than the span by the separator line and one byte per
//! quoted `>From ` line.
//!
//! Memory stays bounded: the splitter holds one line piece of at most [`LINE_PIECE_BYTES`]
//! and the head of the current message of at most [`MboxCaps::max_head_bytes`]. A longer line
//! is read and hashed piece by piece and never held whole. The rest of a message is hashed
//! and dropped.

use sha2::{Digest, Sha256};
use std::io::{self, BufRead, Read};

/// The most bytes of one line the splitter holds at a time, its line end included. A longer
/// line is read in pieces of this size; only the first piece is looked at for a separator or
/// a `>From ` quote. 1000 bytes is the line limit of RFC 5322 (998 characters and CRLF): a
/// separator is `From `, an address (at most 256 bytes as a path in RFC 5321) and a date of
/// about 30 bytes, so every real one fits. A `From ` line longer than this is not taken as a
/// separator and is reported as [`MboxEvent::UndatedFrom`].
pub const LINE_PIECE_BYTES: usize = 1000;

const FROM: &[u8] = b"From ";

/// The limits of one split. There is no `Default` on purpose: the caller passes its own
/// limits, so this crate needs neither `mimeparts` nor `rezzer-limits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MboxCaps {
    /// The most unquoted content bytes of one message (the bytes a reader of the message
    /// would get; the separator line not counted). A larger message is reported as
    /// [`MboxEvent::TooLarge`] and its bytes are dropped. The caller passes its per-unit
    /// file limit (`Limits::max_file_bytes`): a message is one unit.
    pub max_message_bytes: u64,
    /// The most bytes of a message's header block kept in [`MboxEntry::head`]. Bytes past it
    /// are hashed, never stored. The caller passes the header cap of its MIME reader
    /// (`mimeparts::Caps::default().max_header_bytes`, 256 KiB), so a head that fits is a
    /// whole header block for it.
    pub max_head_bytes: usize,
}

/// The sender and the date of a separator line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Separator {
    /// The envelope sender as written (`-` from Thunderbird); bytes that are not UTF-8 are
    /// replaced.
    pub sender: String,
    /// The date as written, its spacing kept, the line end removed.
    pub date: String,
}

/// Reads a separator line: `From `, a sender with no whitespace, then an asctime date
/// (`Wed Jan  1 12:00:00 2020`) with an optional numeric (`+0000`) or alphabetic (`UTC`)
/// zone right before or right after the year. Names are matched without case. The date must
/// exist (Feb 29 only in a leap year), the time needs seconds and the year four digits.
/// Anything else on the line makes it no separator.
pub fn parse_separator(line: &[u8]) -> Option<Separator> {
    let rest = line.strip_prefix(FROM)?;
    let rest = trim_end(rest);
    if rest.first().is_none_or(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let sender_end = rest
        .iter()
        .position(|b| b.is_ascii_whitespace())
        .unwrap_or(rest.len());
    let (sender, date) = rest.split_at(sender_end);
    let date = trim_start(date);
    if !asctime(date) {
        return None;
    }
    Some(Separator {
        sender: String::from_utf8_lossy(sender).into_owned(),
        date: String::from_utf8_lossy(date).into_owned(),
    })
}

fn trim_end(mut s: &[u8]) -> &[u8] {
    while let [head @ .., last] = s
        && last.is_ascii_whitespace()
    {
        s = head;
    }
    s
}

fn trim_start(mut s: &[u8]) -> &[u8] {
    while let [first, tail @ ..] = s
        && first.is_ascii_whitespace()
    {
        s = tail;
    }
    s
}

fn asctime(date: &[u8]) -> bool {
    let tokens: Vec<&[u8]> = date
        .split(|b| *b == b' ' || *b == b'\t')
        .filter(|t| !t.is_empty())
        .collect();
    let (wday, month, day, time, year) = match tokens.as_slice() {
        [w, m, d, t, y] => (*w, *m, *d, *t, *y),
        [w, m, d, t, z, y] | [w, m, d, t, y, z] if zone(z) => (*w, *m, *d, *t, *y),
        _ => return false,
    };
    const WDAYS: [&[u8]; 7] = [b"mon", b"tue", b"wed", b"thu", b"fri", b"sat", b"sun"];
    const MONTHS: [&[u8]; 12] = [
        b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov",
        b"dec",
    ];
    if !WDAYS.iter().any(|w| w.eq_ignore_ascii_case(wday)) {
        return false;
    }
    let Some(month) = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(month)) else {
        return false;
    };
    let (Some(day), Some(year)) = (number(day, 1, 2), number(year, 4, 4)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day == 0 || day > days[month] {
        return false;
    }
    let mut hms = time.split(|b| *b == b':');
    let (Some(h), Some(m), Some(s), None) = (hms.next(), hms.next(), hms.next(), hms.next()) else {
        return false;
    };
    // Second 60 is a leap second.
    matches!(
        (number(h, 2, 2), number(m, 2, 2), number(s, 2, 2)),
        (Some(h), Some(m), Some(s)) if h < 24 && m < 60 && s <= 60
    )
}

/// A zone: `+hhmm` or `-hhmm`, or a name of one to five ASCII letters (`Z`, `UTC`, `CEST`).
fn zone(z: &[u8]) -> bool {
    match z {
        [b'+' | b'-', digits @ ..] => number(digits, 4, 4).is_some(),
        _ => (1..=5).contains(&z.len()) && z.iter().all(u8::is_ascii_alphabetic),
    }
}

/// The value of `min..=max` ASCII digits.
fn number(s: &[u8], min: usize, max: usize) -> Option<usize> {
    if s.len() < min || s.len() > max || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(s.iter().fold(0, |n, d| n * 10 + usize::from(d - b'0')))
}

/// True for a line that starts with one or more `>` and then `From `.
fn is_quoted_from(line: &[u8]) -> bool {
    let quotes = line.iter().take_while(|b| **b == b'>').count();
    quotes > 0 && line[quotes..].starts_with(FROM)
}

/// Undoes the mbox quoting of message contents: a line that starts with `>From `, `>>From `
/// and so on loses one `>`, as mail-parser's iterator does (the mboxrd rule).
pub fn unquote(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if is_quoted_from(line) {
            out.extend_from_slice(&line[1..]);
        } else {
            out.extend_from_slice(line);
        }
    }
    out
}

/// One message of an mbox file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MboxEntry {
    /// Its place among the separators of the file, from 0; [`MboxEvent::TooLarge`] spans
    /// count too.
    pub index: u64,
    /// The file offset of its separator line.
    pub offset: u64,
    /// The bytes of its span in the file: the separator line and the quoted contents, up to
    /// the next separator or the end of the file.
    pub len: u64,
    /// Its separator line.
    pub separator: Separator,
    /// SHA-256 in lowercase hex of the unquoted contents (what mail-parser's
    /// `MessageIterator` gives as `contents()`).
    pub sha256: String,
    /// The unquoted header block, its closing empty line included, at most
    /// [`MboxCaps::max_head_bytes`]. A head that does not end in an empty line was cut by
    /// the cap or the message has no body.
    pub head: Vec<u8>,
}

/// What the splitter met, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MboxEvent {
    /// A message within the caps.
    Message(MboxEntry),
    /// A message whose unquoted contents pass [`MboxCaps::max_message_bytes`]: its span,
    /// as for [`MboxEntry`]; its bytes were dropped.
    TooLarge { index: u64, offset: u64, len: u64 },
    /// The bytes before the first separator (only when there are any). A file with no
    /// separator is all preamble.
    Preamble { len: u64 },
    /// A `From ` line that is no separator, at file line `line` (counted from 1). It stays
    /// body text of message `index`; in the preamble, `index` is that of the first message
    /// to come. Reported before the event of the span it is in.
    UndatedFrom { index: u64, line: u64 },
}

struct Current {
    index: u64,
    offset: u64,
    /// The span so far, separator line included.
    len: u64,
    separator: Separator,
    /// Unquoted content bytes so far.
    contents: u64,
    /// `None` once the message is too large.
    hasher: Option<Sha256>,
    head: Vec<u8>,
    in_head: bool,
}

enum State {
    Preamble { len: u64 },
    Message(Box<Current>),
    Done,
}

/// Splits an mbox read from `reader` into [`MboxEvent`]s.
pub struct Splitter<R: BufRead> {
    reader: R,
    caps: MboxCaps,
    state: State,
    /// The current line piece, at most [`LINE_PIECE_BYTES`].
    piece: Vec<u8>,
    /// The next piece starts a line.
    at_line_start: bool,
    /// File offset of the next piece.
    pos: u64,
    next_index: u64,
    line_no: u64,
    pieces: u64,
}

impl<R: BufRead> Splitter<R> {
    pub fn new(reader: R, caps: MboxCaps) -> Self {
        Splitter {
            reader,
            caps,
            state: State::Preamble { len: 0 },
            piece: Vec::with_capacity(LINE_PIECE_BYTES),
            at_line_start: true,
            pos: 0,
            next_index: 0,
            line_no: 0,
            pieces: 0,
        }
    }

    /// Work done so far: line pieces read. A line counts once, a line longer than
    /// [`LINE_PIECE_BYTES`] once per piece, so the count grows with the file size.
    pub fn lines_read(&self) -> u64 {
        self.pieces
    }

    /// Ends the current span and gives its event, if it has one.
    fn finish(&mut self, next: State) -> Option<MboxEvent> {
        match std::mem::replace(&mut self.state, next) {
            State::Preamble { len } => (len > 0).then_some(MboxEvent::Preamble { len }),
            State::Message(m) => Some(match m.hasher {
                None => MboxEvent::TooLarge {
                    index: m.index,
                    offset: m.offset,
                    len: m.len,
                },
                Some(hasher) => MboxEvent::Message(MboxEntry {
                    index: m.index,
                    offset: m.offset,
                    len: m.len,
                    separator: m.separator,
                    sha256: hasher
                        .finalize()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect(),
                    head: m.head,
                }),
            }),
            State::Done => None,
        }
    }

    /// Adds the current piece as contents (or preamble).
    fn feed(&mut self, line_start: bool, complete: bool) {
        let n = self.piece.len() as u64;
        self.pos += n;
        match &mut self.state {
            State::Preamble { len } => *len += n,
            State::Message(m) => {
                m.len += n;
                let bytes = if line_start && is_quoted_from(&self.piece) {
                    &self.piece[1..]
                } else {
                    &self.piece[..]
                };
                m.contents += bytes.len() as u64;
                if m.contents > self.caps.max_message_bytes {
                    m.hasher = None;
                    m.head = Vec::new();
                    m.in_head = false;
                }
                if let Some(hasher) = &mut m.hasher {
                    hasher.update(bytes);
                }
                if m.in_head {
                    let cap = self.caps.max_head_bytes;
                    let take = cap.saturating_sub(m.head.len()).min(bytes.len());
                    let needed = m.head.len() + take;
                    if needed > m.head.capacity() {
                        // Doubling, but never past the cap: a plain extend could leave a
                        // buffer of nearly twice the cap.
                        let target = needed.max(m.head.capacity() * 2).min(cap);
                        m.head.reserve_exact(target - m.head.len());
                    }
                    m.head.extend_from_slice(&bytes[..take]);
                    if line_start && complete && (bytes == b"\n" || bytes == b"\r\n") {
                        m.in_head = false;
                    }
                }
            }
            State::Done => {}
        }
    }

    fn read_piece(&mut self) -> io::Result<usize> {
        self.piece.clear();
        (&mut self.reader)
            .take(LINE_PIECE_BYTES as u64)
            .read_until(b'\n', &mut self.piece)
    }
}

impl<R: BufRead> Iterator for Splitter<R> {
    type Item = io::Result<MboxEvent>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if matches!(self.state, State::Done) {
                return None;
            }
            let n = match self.read_piece() {
                Ok(n) => n,
                Err(err) => {
                    self.state = State::Done;
                    return Some(Err(err));
                }
            };
            if n == 0 {
                if let Some(event) = self.finish(State::Done) {
                    return Some(Ok(event));
                }
                continue;
            }
            self.pieces += 1;
            let line_start = self.at_line_start;
            let ends_line = self.piece.last() == Some(&b'\n');
            // A piece shorter than the window without a newline is the end of the file.
            let complete = ends_line || n < LINE_PIECE_BYTES;
            self.at_line_start = ends_line;
            if !line_start {
                self.feed(false, complete);
                continue;
            }
            self.line_no += 1;
            if !self.piece.starts_with(FROM) {
                self.feed(true, complete);
                continue;
            }
            let separator = if complete {
                parse_separator(&self.piece)
            } else {
                None
            };
            let Some(separator) = separator else {
                let index = match &self.state {
                    State::Message(m) => m.index,
                    _ => self.next_index,
                };
                let line = self.line_no;
                self.feed(true, complete);
                return Some(Ok(MboxEvent::UndatedFrom { index, line }));
            };
            let current = Current {
                index: self.next_index,
                offset: self.pos,
                len: n as u64,
                separator,
                contents: 0,
                hasher: Some(Sha256::new()),
                head: Vec::new(),
                in_head: true,
            };
            self.next_index += 1;
            self.pos += n as u64;
            let finished = self.finish(State::Message(Box::new(current)));
            if let Some(event) = finished {
                return Some(Ok(event));
            }
        }
    }
}
