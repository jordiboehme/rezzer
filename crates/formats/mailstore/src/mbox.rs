// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A bounded splitter for mbox files.
//!
//! A message starts at a separator: a line that begins with `From `, a sender and an asctime
//! date that parses ([`parse_separator`]). The strict form splits anywhere; a relaxed legacy
//! form splits only on line 1 of the file or after an empty line (RFC 4155 places separators
//! so). A `From ` line that is no separator stays body text of the span it is in and is
//! reported: [`MboxEvent::PossibleSeparator`] when it ends in a date (messages may have been
//! merged), [`MboxEvent::UndatedFrom`] for prose. A wrong split is a wrong value, a merge that
//! is said out loud is not. mail-parser's own iterator splits at every `From ` line; this is
//! where the two differ in the split.
//!
//! The one empty line right before a separator, or right before the end of the file, belongs to
//! the separator, not to the message ([`MboxEntry::tail`]): writers put it either after each
//! message or before each new one, so a message has the same contents and hash whether or not
//! another one was appended after it. mail-parser keeps it in the contents. A UTF-8 byte order
//! mark at the start of the file is part of the first line, so it is no preamble.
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
/// line is read in pieces of this size; only the first piece is looked at for a separator (the
/// `>From ` quote check carries over pieces, see [`unquote`]). 1000 bytes is the line limit of RFC 5322 (998 characters and CRLF): a
/// separator is `From `, an address (at most 256 bytes as a path in RFC 5321) and a date of
/// about 30 bytes, so every real one fits. A `From ` line longer than this is not taken as a
/// separator and is reported as [`MboxEvent::UndatedFrom`].
pub const LINE_PIECE_BYTES: usize = 1000;

const FROM: &[u8] = b"From ";

/// The UTF-8 byte order mark, skipped before the first line of a file.
const BOM: &[u8] = b"\xEF\xBB\xBF";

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
    /// The date as written, its spacing kept, the line end and a `remote from` tail removed.
    pub date: String,
    /// One of the relaxed legacy shapes ([`parse_separator`]): it splits only on line 1 or
    /// after an empty line.
    pub relaxed: bool,
}

/// Reads a separator line: `From `, a sender, then an asctime date (`Wed Jan  1 12:00:00
/// 2020`). Names are matched without case; the date must exist (Feb 29 only in a leap year)
/// and the year has four digits. The weekday is not checked against the date (writers get it
/// wrong). The date is found from the end of the line, so the sender is everything between
/// `From ` and the date.
///
/// The strict form, [`Separator::relaxed`] false, splits anywhere: one sender token, seconds
/// in the time, at most one zone (`+0000` or a name such as `UTC`) right before or right
/// after the year, nothing after it. The relaxed forms are named legacy shapes, each one
/// alone or together:
/// - no seconds (`09:55`);
/// - a tail `remote from <one token>` after the year or its zone (UUCP);
/// - a sender of two or three tokens (pipermail `jdoe at example.com`, a quoted local part
///   with a space); three is the most these shapes need;
/// - two zones before the year (`PST -0800`).
///
/// Anything else on the line makes it no separator.
pub fn parse_separator(line: &[u8]) -> Option<Separator> {
    match classify(line) {
        Line::Separator(sep) => Some(sep),
        Line::Dated | Line::Text => None,
    }
}

/// What a line that starts with `From ` is.
enum Line {
    Separator(Separator),
    /// It ends in a date but its sender has no allowed shape (none, or more than three
    /// tokens).
    Dated,
    Text,
}

/// The most sender tokens of a relaxed separator (pipermail's `jdoe at example.com`).
const MAX_SENDER_TOKENS: usize = 3;

fn classify(line: &[u8]) -> Line {
    let Some(rest) = line.strip_prefix(FROM) else {
        return Line::Text;
    };
    let rest = trim_end(rest);
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, b) in rest.iter().enumerate() {
        match (b.is_ascii_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                tokens.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, rest.len()));
    }
    let words: Vec<&[u8]> = tokens.iter().map(|&(s, e)| &rest[s..e]).collect();
    let Some(date) = date_from_end(&words) else {
        return Line::Text;
    };
    let senders = date.wday;
    if senders == 0 || senders > MAX_SENDER_TOKENS {
        return Line::Dated;
    }
    let sender = &rest[tokens[0].0..tokens[senders - 1].1];
    let text = &rest[tokens[date.wday].0..tokens[date.end - 1].1];
    Line::Separator(Separator {
        sender: String::from_utf8_lossy(sender).into_owned(),
        date: String::from_utf8_lossy(text).into_owned(),
        relaxed: date.relaxed || senders > 1,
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

/// Where the date of a separator is among its words.
struct DateAt {
    /// Index of the weekday word, which is also the number of sender words.
    wday: usize,
    /// One past the last word of the date (the `remote from` tail is left out).
    end: usize,
    relaxed: bool,
}

fn date_from_end(words: &[&[u8]]) -> Option<DateAt> {
    let mut end = words.len();
    let mut remote = false;
    if end >= 3
        && words[end - 3].eq_ignore_ascii_case(b"remote")
        && words[end - 2].eq_ignore_ascii_case(b"from")
    {
        remote = true;
        end -= 3;
    }
    let date_end = end;
    let is_year = |w: &[u8]| number(w, 4, 4);
    let mut after = 0;
    if end >= 1 && is_year(words[end - 1]).is_none() && zone(words[end - 1]) {
        after = 1;
        end -= 1;
    }
    let year = is_year(words.get(end.checked_sub(1)?)?)?;
    end -= 1;
    let mut before = 0;
    while before < 2 && end >= 1 && zone(words[end - 1]) {
        before += 1;
        end -= 1;
    }
    // Allowed zones: none, one before or after the year (strict), two before it (relaxed).
    if before + after > 2 || (after == 1 && before > 0) {
        return None;
    }
    if end < 4 {
        return None;
    }
    let (wday, month, day, time) = (
        words[end - 4],
        words[end - 3],
        words[end - 2],
        words[end - 1],
    );
    const WDAYS: [&[u8]; 7] = [b"mon", b"tue", b"wed", b"thu", b"fri", b"sat", b"sun"];
    const MONTHS: [&[u8]; 12] = [
        b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov",
        b"dec",
    ];
    if !WDAYS.iter().any(|w| w.eq_ignore_ascii_case(wday)) {
        return None;
    }
    let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(month))?;
    let day = number(day, 1, 2)?;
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
        return None;
    }
    let mut hms = time.split(|b| *b == b':');
    let (h, m) = (number(hms.next()?, 2, 2)?, number(hms.next()?, 2, 2)?);
    let s = hms.next().map(|s| number(s, 2, 2));
    if hms.next().is_some() || h > 23 || m > 59 {
        return None;
    }
    let seconds = match s {
        None => false,
        // Second 60 is a leap second.
        Some(Some(s)) if s <= 60 => true,
        Some(_) => return None,
    };
    Some(DateAt {
        wday: end - 4,
        end: date_end,
        relaxed: !seconds || remote || before == 2,
    })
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
    /// SHA-256 in lowercase hex of the unquoted contents: what [`unquote`] gives for the span
    /// after the separator line without the [`MboxEntry::tail`] (mail-parser's
    /// `MessageIterator` gives the same as `contents()`, with the tail).
    pub sha256: String,
    /// The unquoted header block, its closing empty line included, at most
    /// [`MboxCaps::max_head_bytes`].
    pub head: Vec<u8>,
    /// True when header bytes past [`MboxCaps::max_head_bytes`] were left out of `head`.
    pub head_cut: bool,
    /// The bytes at the end of the span that belong to the next separator: the one empty line
    /// right before it, or right before the end of the file; 0 when there is none.
    pub tail: u64,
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
    /// A `From ` line without a date (prose), kept as text, at file line `line` (counted
    /// from 1). `index` is the span it is in: the [`MboxEntry::index`] of its message or the
    /// index of its [`MboxEvent::TooLarge`] span; `None` in the preamble. Reported before
    /// the event of that span.
    UndatedFrom { index: Option<u64>, line: u64 },
    /// A possible separator kept as text, messages may be merged: a `From ` line that ends
    /// in a date but has no allowed shape, or a relaxed shape without an empty line before
    /// it. `index` and `line` as for [`MboxEvent::UndatedFrom`].
    PossibleSeparator { index: Option<u64>, line: u64 },
}

/// The quote check at the start of a line, carried across pieces so that a run of `>` of
/// any length is unquoted as [`unquote`] does. Withheld bytes are only a count of `>` and at
/// most four bytes of `From `, so nothing grows with the run.
#[derive(Clone, Copy)]
enum Quote {
    Off,
    /// This many `>` seen, nothing else yet.
    Run(u64),
    /// This many `>`, then this many bytes of `From `.
    From(u64, usize),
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
    head_cut: bool,
    in_head: bool,
    quote: Quote,
    /// An empty line withheld from the contents: it belongs to the next separator when one
    /// follows it, or to the end of the file; any other line gives it back first.
    tail: Option<&'static [u8]>,
}

impl Current {
    /// Adds unquoted content bytes: counted, hashed and, in the header block, kept up to the
    /// cap.
    fn emit(&mut self, bytes: &[u8], caps: &MboxCaps) {
        self.count(bytes, caps);
        self.keep_head(bytes, caps);
    }

    /// Counts and hashes content bytes.
    fn count(&mut self, bytes: &[u8], caps: &MboxCaps) {
        self.contents += bytes.len() as u64;
        if self.contents > caps.max_message_bytes {
            self.hasher = None;
            self.head = Vec::new();
            self.in_head = false;
        }
        if let Some(hasher) = &mut self.hasher {
            hasher.update(bytes);
        }
    }

    /// Gives a withheld empty line back to the contents: another line follows it.
    fn release_tail(&mut self, caps: &MboxCaps) {
        if let Some(tail) = self.tail.take() {
            self.count(tail, caps);
        }
    }

    /// Keeps header block bytes in the head, up to the cap.
    fn keep_head(&mut self, bytes: &[u8], caps: &MboxCaps) {
        if self.in_head {
            let cap = caps.max_head_bytes;
            let take = cap.saturating_sub(self.head.len()).min(bytes.len());
            if take < bytes.len() {
                self.head_cut = true;
            }
            let needed = self.head.len() + take;
            if needed > self.head.capacity() {
                // Doubling, but never past the cap: a plain extend could leave a buffer of
                // nearly twice the cap.
                let target = needed.max(self.head.capacity() * 2).min(cap);
                self.head.reserve_exact(target - self.head.len());
            }
            self.head.extend_from_slice(&bytes[..take]);
        }
    }

    /// Emits `count` withheld `>` bytes.
    fn emit_quotes(&mut self, mut count: u64, caps: &MboxCaps) {
        const QUOTES: [u8; 64] = [b'>'; 64];
        while count > 0 {
            let n = count.min(QUOTES.len() as u64);
            self.emit(&QUOTES[..n as usize], caps);
            count -= n;
        }
    }

    /// Runs the line-start quote check over `bytes` and gives the number of bytes it took.
    fn quote_step(&mut self, bytes: &[u8], caps: &MboxCaps) -> usize {
        let mut i = 0;
        loop {
            match self.quote {
                Quote::Off => return i,
                Quote::Run(count) => match bytes.get(i) {
                    None => return i,
                    Some(b'>') => {
                        self.quote = Quote::Run(count + 1);
                        i += 1;
                    }
                    Some(_) if count == 0 => self.quote = Quote::Off,
                    Some(_) => self.quote = Quote::From(count, 0),
                },
                Quote::From(count, matched) if matched == FROM.len() => {
                    // `>From ` loses one `>`.
                    self.quote = Quote::Off;
                    self.emit_quotes(count - 1, caps);
                    self.emit(FROM, caps);
                }
                Quote::From(count, matched) => match bytes.get(i) {
                    None => return i,
                    Some(b) if *b == FROM[matched] => {
                        self.quote = Quote::From(count, matched + 1);
                        i += 1;
                    }
                    Some(_) => self.flush_quote(caps),
                },
            }
        }
    }

    /// Gives back withheld bytes unchanged: the line is no quoted `From ` line.
    fn flush_quote(&mut self, caps: &MboxCaps) {
        match std::mem::replace(&mut self.quote, Quote::Off) {
            Quote::Off => {}
            Quote::Run(count) => self.emit_quotes(count, caps),
            Quote::From(count, matched) => {
                self.emit_quotes(count, caps);
                self.emit(&FROM[..matched], caps);
            }
        }
    }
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
    /// The last whole line was empty (the gate for relaxed separators).
    after_empty_line: bool,
    /// File offset of the next piece.
    pos: u64,
    next_index: u64,
    line_no: u64,
    pieces: u64,
}

fn is_empty_line(piece: &[u8]) -> bool {
    piece == b"\n" || piece == b"\r\n"
}

impl<R: BufRead> Splitter<R> {
    pub fn new(reader: R, caps: MboxCaps) -> Self {
        Splitter {
            reader,
            caps,
            state: State::Preamble { len: 0 },
            piece: Vec::with_capacity(LINE_PIECE_BYTES),
            at_line_start: true,
            after_empty_line: false,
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
            State::Message(mut m) => {
                m.flush_quote(&self.caps);
                Some(match m.hasher {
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
                        head_cut: m.head_cut,
                        tail: m.tail.map_or(0, |t| t.len() as u64),
                    }),
                })
            }
            State::Done => None,
        }
    }

    /// The index of the span a line is in, for the line events.
    fn span_index(&self) -> Option<u64> {
        match &self.state {
            State::Message(m) => Some(m.index),
            _ => None,
        }
    }

    /// Adds the current piece as contents (or preamble).
    fn feed(&mut self, line_start: bool) {
        let Splitter {
            piece, state, caps, ..
        } = self;
        self.pos += piece.len() as u64;
        match state {
            State::Preamble { len } => *len += piece.len() as u64,
            State::Message(m) => {
                m.len += piece.len() as u64;
                if line_start && is_empty_line(piece) {
                    // Withheld until the next line tells whether it belongs to a separator.
                    // The header block's closing empty line stays in the head.
                    m.release_tail(caps);
                    m.keep_head(piece, caps);
                    m.in_head = false;
                    m.quote = Quote::Off;
                    m.tail = Some(if piece.len() == 1 { b"\n" } else { b"\r\n" });
                    return;
                }
                m.release_tail(caps);
                if line_start {
                    m.quote = Quote::Run(0);
                }
                let taken = m.quote_step(piece, caps);
                m.emit(&piece[taken..], caps);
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

    /// One step: reads a piece and gives an event when one is due.
    fn step(&mut self) -> io::Result<Option<MboxEvent>> {
        let n = self.read_piece()?;
        if n == 0 {
            return Ok(self.finish(State::Done));
        }
        self.pieces += 1;
        let line_start = self.at_line_start;
        let ends_line = self.piece.last() == Some(&b'\n');
        self.at_line_start = ends_line;
        if !line_start {
            self.after_empty_line = false;
            self.feed(false);
            return Ok(None);
        }
        self.line_no += 1;
        let after_empty_line = std::mem::replace(
            &mut self.after_empty_line,
            ends_line && is_empty_line(&self.piece),
        );
        // A UTF-8 byte order mark at the start of the file is part of the first line.
        let skip = if self.pos == 0 && self.piece.starts_with(BOM) {
            BOM.len()
        } else {
            0
        };
        if !self.piece[skip..].starts_with(FROM) {
            self.feed(true);
            return Ok(None);
        }
        // A piece shorter than the window without a newline ends the file; a full one does
        // when nothing follows it.
        let complete = ends_line || n < LINE_PIECE_BYTES || self.reader.fill_buf()?.is_empty();
        let kind = if complete {
            classify(&self.piece[skip..])
        } else {
            Line::Text
        };
        let line = self.line_no;
        let index = self.span_index();
        let separator = match kind {
            Line::Separator(sep) if !sep.relaxed || line == 1 || after_empty_line => sep,
            Line::Separator(_) | Line::Dated => {
                self.feed(true);
                return Ok(Some(MboxEvent::PossibleSeparator { index, line }));
            }
            Line::Text => {
                self.feed(true);
                return Ok(Some(MboxEvent::UndatedFrom { index, line }));
            }
        };
        let current = Current {
            index: self.next_index,
            offset: self.pos,
            len: n as u64,
            separator,
            contents: 0,
            hasher: Some(Sha256::new()),
            head: Vec::new(),
            head_cut: false,
            in_head: true,
            quote: Quote::Off,
            tail: None,
        };
        self.next_index += 1;
        self.pos += n as u64;
        Ok(self.finish(State::Message(Box::new(current))))
    }
}

impl<R: BufRead> Iterator for Splitter<R> {
    type Item = io::Result<MboxEvent>;

    fn next(&mut self) -> Option<Self::Item> {
        while !matches!(self.state, State::Done) {
            match self.step() {
                Ok(None) => {}
                Ok(Some(event)) => return Some(Ok(event)),
                Err(err) => {
                    self.state = State::Done;
                    return Some(Err(err));
                }
            }
        }
        None
    }
}
