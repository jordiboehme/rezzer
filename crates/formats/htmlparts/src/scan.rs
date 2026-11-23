// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A byte pre-scan that runs ahead of html5ever's tokenizer and counts the attributes of
//! every tag before the tokenizer sees it.
//!
//! Why: the tokenizer checks each new attribute name against all earlier ones of the same
//! tag, so one tag with k attributes costs about k * k / 2 steps inside html5ever, before any
//! token reaches Rezzer. The scan charges that work in advance and stops the page at a tag
//! with more than `max_tag_attrs` attributes, so it never reaches the tokenizer.
//!
//! How it stays exact: it follows the tokenizer states of the WHATWG HTML standard (data,
//! tags and attributes, comments, doctype, bogus comments, RCDATA, RAWTEXT, script data with
//! its escapes, CDATA, PLAINTEXT). The two places where the tokenizer's state depends on the
//! tree builder are not guessed: the scan stops before them, the caller feeds the input up to
//! that point and tells the scan what the tree builder decided (the raw text kind after a
//! start tag of `script`, `style`, `textarea`, `title` and the like; whether `<![CDATA[`
//! opens a CDATA section). So the scan and the tokenizer agree on every tag.
//!
//! What it may count differently: duplicate attribute names are counted (the tokenizer drops
//! them, but it still pays the check for each), so a count may be higher than the token's
//! attributes. That is safe: the work is real. The scan never counts fewer attributes than
//! the tokenizer sees; a debug assertion in the parse driver checks every tag against it.
//! At the end of the input an unfinished tag is counted like a finished one; the tokenizer
//! drops it, which costs no more.

use crate::probe;

/// The tokenizer states that matter for finding tags; text states collapse to a few.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Data,
    TagOpen,
    EndTagOpen,
    TagName,
    BeforeAttrName,
    AttrName,
    AfterAttrName,
    BeforeAttrValue,
    ValueDq,
    ValueSq,
    ValueUnquoted,
    AfterValueQuoted,
    SelfClosing,
    /// `<!` seen; the next bytes decide.
    MarkupOpen,
    BogusComment,
    Doctype,
    CommentStart,
    CommentStartDash,
    Comment,
    CommentLt,
    CommentLtBang,
    CommentLtBangDash,
    CommentLtBangDashDash,
    CommentEndDash,
    CommentEnd,
    CommentEndBang,
    Cdata,
    CdataBracket,
    CdataEnd,
    /// RCDATA or RAWTEXT (`textarea`, `title`; `style`, `xmp`, `iframe` and the like).
    Raw,
    RawLt,
    RawEndOpen,
    RawEndName,
    Script,
    ScriptLt,
    ScriptEndOpen,
    ScriptEndName,
    ScriptEscapeStart,
    ScriptEscapeStartDash,
    Escaped,
    EscapedDash,
    EscapedDashDash,
    EscapedLt,
    EscapedEndOpen,
    EscapedEndName,
    DoubleEscapeStart,
    DoubleEscaped,
    DoubleEscapedDash,
    DoubleEscapedDashDash,
    DoubleEscapedLt,
    DoubleEscapeEnd,
    Plaintext,
}

/// What the tree builder decided after a start tag that can switch the tokenizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    Data,
    Raw,
    Script,
    Plaintext,
}

/// Why the scan stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The limit was reached.
    Limit,
    /// After the `>` of a start tag whose name can switch the tokenizer; the caller feeds up
    /// to here and calls [`Scan::switch`].
    Switch,
    /// At the `<` of `<![CDATA[`; the caller feeds up to here and calls [`Scan::cdata`].
    Cdata,
    /// At the `<` of a tag with more attributes than the cap; nothing from here on is fed.
    TooMany { attrs: u64 },
}

/// Start tags after which the tree builder may switch the tokenizer to another state
/// (`noscript` only with scripting on, which Rezzer never sets, so it is not here).
const SWITCH_NAMES: [&[u8]; 9] = [
    b"script",
    b"style",
    b"xmp",
    b"iframe",
    b"noembed",
    b"noframes",
    b"textarea",
    b"title",
    b"plaintext",
];

/// Longest name in [`SWITCH_NAMES`]; a longer tag name cannot be one of them.
const NAME_BUF: usize = 9;

fn ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b' ' | b'\r')
}

pub(crate) struct Scan {
    st: St,
    /// Next byte to read.
    pos: usize,
    max_tag_attrs: u64,
    /// Start of the tag being read (its `<`).
    tag_start: usize,
    tag_is_start: bool,
    attrs: u64,
    /// The lowercased tag name while it can still be one of [`SWITCH_NAMES`].
    name: [u8; NAME_BUF],
    name_len: usize,
    name_fits: bool,
    /// The name of the start tag that switched the tokenizer to raw text or script data:
    /// only its end tag ends that state.
    raw_name: [u8; NAME_BUF],
    raw_len: usize,
    /// Temporary buffer of the end tag name or the script double-escape word.
    temp: [u8; NAME_BUF],
    temp_len: usize,
    temp_fits: bool,
    /// Steps the tokenizer will spend on attribute checks for the bytes scanned and not yet
    /// taken by [`Scan::take_charge`].
    charge: u64,
}

impl Scan {
    pub(crate) fn new(max_tag_attrs: u64) -> Self {
        Self {
            st: St::Data,
            pos: 0,
            max_tag_attrs,
            tag_start: 0,
            tag_is_start: false,
            attrs: 0,
            name: [0; NAME_BUF],
            name_len: 0,
            name_fits: true,
            raw_name: [0; NAME_BUF],
            raw_len: 0,
            temp: [0; NAME_BUF],
            temp_len: 0,
            temp_fits: true,
            charge: 0,
        }
    }

    pub(crate) fn take_charge(&mut self) -> u64 {
        std::mem::take(&mut self.charge)
    }

    /// Sets the state the tree builder chose after the start tag of the last [`Stop::Switch`].
    pub(crate) fn switch(&mut self, to: Switch) {
        self.st = match to {
            Switch::Data => St::Data,
            Switch::Raw => St::Raw,
            Switch::Script => St::Script,
            Switch::Plaintext => St::Plaintext,
        };
        self.raw_name = self.name;
        self.raw_len = self.name_len;
    }

    /// After [`Stop::Cdata`]: whether the tokenizer opens a CDATA section (true) or reads a
    /// bogus comment. The scan resumes after `<![CDATA[` or after `<!`.
    pub(crate) fn cdata(&mut self, section: bool) {
        if section {
            self.st = St::Cdata;
            self.pos += "[CDATA[".len();
        } else {
            self.st = St::BogusComment;
        }
    }

    fn new_tag(&mut self, start: bool) {
        self.tag_is_start = start;
        self.attrs = 0;
        self.name_len = 0;
        self.name_fits = true;
    }

    fn push_name(&mut self, b: u8) {
        if self.name_len < NAME_BUF {
            self.name[self.name_len] = b.to_ascii_lowercase();
            self.name_len += 1;
        } else {
            self.name_fits = false;
        }
    }

    fn clear_temp(&mut self) {
        self.temp_len = 0;
        self.temp_fits = true;
    }

    fn push_temp(&mut self, b: u8) {
        if self.temp_len < NAME_BUF {
            self.temp[self.temp_len] = b.to_ascii_lowercase();
            self.temp_len += 1;
        } else {
            self.temp_fits = false;
        }
    }

    fn temp_is(&self, word: &[u8]) -> bool {
        self.temp_fits && &self.temp[..self.temp_len] == word
    }

    /// The end tag being read is the appropriate one (it closes the raw text element).
    fn appropriate(&self) -> bool {
        self.temp_fits && self.temp[..self.temp_len] == self.raw_name[..self.raw_len]
    }

    fn switch_name(&self) -> bool {
        self.tag_is_start
            && self.name_fits
            && SWITCH_NAMES
                .iter()
                .any(|n| *n == &self.name[..self.name_len])
    }

    /// A new attribute starts: the tokenizer compares its name with all earlier ones.
    /// Returns false when the tag goes over the cap.
    fn new_attr(&mut self) -> bool {
        self.charge = self.charge.saturating_add(self.attrs + 1);
        probe::dup_checks(self.attrs + 1);
        self.attrs += 1;
        self.attrs <= self.max_tag_attrs
    }

    /// Scans `bytes` from the current position up to `limit` (a char boundary) and returns
    /// the position fed up to and why it stopped. Work: one step per byte, each byte once
    /// (after a [`Stop::Cdata`] the 7 bytes of `[CDATA[` are looked at twice).
    pub(crate) fn advance(&mut self, bytes: &[u8], limit: usize) -> (usize, Stop) {
        while self.pos < limit {
            let b = bytes[self.pos];
            let at = self.pos;
            self.pos += 1;
            // `reconsume` handling: a state that does not take this byte sets `again`.
            let mut again = true;
            while again {
                again = false;
                match self.st {
                    St::Data => {
                        if b == b'<' {
                            self.tag_start = at;
                            self.st = St::TagOpen;
                        }
                    }
                    St::TagOpen => match b {
                        b'!' => self.st = St::MarkupOpen,
                        b'/' => self.st = St::EndTagOpen,
                        b'?' => self.st = St::BogusComment,
                        c if c.is_ascii_alphabetic() => {
                            self.new_tag(true);
                            self.push_name(c);
                            self.st = St::TagName;
                        }
                        _ => {
                            self.st = St::Data;
                            again = true;
                        }
                    },
                    St::EndTagOpen => match b {
                        c if c.is_ascii_alphabetic() => {
                            self.new_tag(false);
                            self.push_name(c);
                            self.st = St::TagName;
                        }
                        b'>' => self.st = St::Data,
                        _ => self.st = St::BogusComment,
                    },
                    St::TagName => match b {
                        c if ws(c) => self.st = St::BeforeAttrName,
                        b'/' => self.st = St::SelfClosing,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        c => self.push_name(c),
                    },
                    St::BeforeAttrName => match b {
                        c if ws(c) => {}
                        b'/' => self.st = St::SelfClosing,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {
                            if !self.new_attr() {
                                return (self.tag_start, self.too_many());
                            }
                            self.st = St::AttrName;
                        }
                    },
                    St::AttrName => match b {
                        c if ws(c) => self.st = St::AfterAttrName,
                        b'/' => self.st = St::SelfClosing,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        b'=' => self.st = St::BeforeAttrValue,
                        _ => {}
                    },
                    St::AfterAttrName => match b {
                        c if ws(c) => {}
                        b'/' => self.st = St::SelfClosing,
                        b'=' => self.st = St::BeforeAttrValue,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {
                            if !self.new_attr() {
                                return (self.tag_start, self.too_many());
                            }
                            self.st = St::AttrName;
                        }
                    },
                    St::BeforeAttrValue => match b {
                        c if ws(c) => {}
                        b'"' => self.st = St::ValueDq,
                        b'\'' => self.st = St::ValueSq,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {
                            self.st = St::ValueUnquoted;
                            again = true;
                        }
                    },
                    St::ValueDq => {
                        if b == b'"' {
                            self.st = St::AfterValueQuoted;
                        }
                    }
                    St::ValueSq => {
                        if b == b'\'' {
                            self.st = St::AfterValueQuoted;
                        }
                    }
                    St::ValueUnquoted => match b {
                        c if ws(c) => self.st = St::BeforeAttrName,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {}
                    },
                    St::AfterValueQuoted => match b {
                        c if ws(c) => self.st = St::BeforeAttrName,
                        b'/' => self.st = St::SelfClosing,
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {
                            self.st = St::BeforeAttrName;
                            again = true;
                        }
                    },
                    St::SelfClosing => match b {
                        b'>' => {
                            if let Some(stop) = self.emit_tag() {
                                return (self.pos, stop);
                            }
                        }
                        _ => {
                            self.st = St::BeforeAttrName;
                            again = true;
                        }
                    },
                    St::MarkupOpen => {
                        // `b` is the first byte after `<!`; look ahead in the whole input.
                        let rest = &bytes[at..];
                        if rest.starts_with(b"--") {
                            self.pos = at + 2;
                            self.st = St::CommentStart;
                        } else if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"doctype") {
                            self.pos = at + 7;
                            self.st = St::Doctype;
                        } else if rest.starts_with(b"[CDATA[") {
                            // The tokenizer asks the tree builder here.
                            self.pos = at;
                            return (self.tag_start, Stop::Cdata);
                        } else {
                            self.st = St::BogusComment;
                            again = true;
                        }
                    }
                    St::BogusComment | St::Doctype => {
                        // Every doctype state ends at `>` (also inside a quoted identifier).
                        if b == b'>' {
                            self.st = St::Data;
                        }
                    }
                    St::CommentStart => match b {
                        b'-' => self.st = St::CommentStartDash,
                        b'>' => self.st = St::Data,
                        _ => self.st = St::Comment,
                    },
                    St::CommentStartDash => match b {
                        b'-' => self.st = St::CommentEnd,
                        b'>' => self.st = St::Data,
                        _ => self.st = St::Comment,
                    },
                    St::Comment => match b {
                        b'<' => self.st = St::CommentLt,
                        b'-' => self.st = St::CommentEndDash,
                        _ => {}
                    },
                    St::CommentLt => match b {
                        b'!' => self.st = St::CommentLtBang,
                        b'<' => {}
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
                    },
                    St::CommentLtBang => match b {
                        b'-' => self.st = St::CommentLtBangDash,
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
                    },
                    St::CommentLtBangDash => match b {
                        b'-' => self.st = St::CommentLtBangDashDash,
                        _ => {
                            self.st = St::CommentEndDash;
                            again = true;
                        }
                    },
                    St::CommentLtBangDashDash => {
                        self.st = St::CommentEnd;
                        again = true;
                    }
                    St::CommentEndDash => match b {
                        b'-' => self.st = St::CommentEnd,
                        _ => self.st = St::Comment,
                    },
                    St::CommentEnd => match b {
                        b'>' => self.st = St::Data,
                        b'!' => self.st = St::CommentEndBang,
                        b'-' => {}
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
                    },
                    St::CommentEndBang => match b {
                        b'-' => self.st = St::CommentEndDash,
                        b'>' => self.st = St::Data,
                        _ => self.st = St::Comment,
                    },
                    St::Cdata => {
                        if b == b']' {
                            self.st = St::CdataBracket;
                        }
                    }
                    St::CdataBracket => match b {
                        b']' => self.st = St::CdataEnd,
                        _ => {
                            self.st = St::Cdata;
                            again = true;
                        }
                    },
                    St::CdataEnd => match b {
                        b']' => {}
                        b'>' => self.st = St::Data,
                        _ => {
                            self.st = St::Cdata;
                            again = true;
                        }
                    },
                    St::Raw => {
                        if b == b'<' {
                            self.tag_start = at;
                            self.st = St::RawLt;
                        }
                    }
                    St::RawLt => match b {
                        b'/' => {
                            self.clear_temp();
                            self.st = St::RawEndOpen;
                        }
                        _ => {
                            self.st = St::Raw;
                            again = true;
                        }
                    },
                    St::RawEndOpen | St::ScriptEndOpen | St::EscapedEndOpen => {
                        let back = self.raw_state_of(self.st);
                        if b.is_ascii_alphabetic() {
                            self.new_tag(false);
                            self.push_temp(b);
                            self.st = match back {
                                St::Raw => St::RawEndName,
                                St::Script => St::ScriptEndName,
                                _ => St::EscapedEndName,
                            };
                        } else {
                            self.st = back;
                            again = true;
                        }
                    }
                    St::RawEndName | St::ScriptEndName | St::EscapedEndName => {
                        let back = self.raw_state_of(self.st);
                        if self.appropriate() {
                            match b {
                                c if ws(c) => {
                                    self.st = St::BeforeAttrName;
                                    continue;
                                }
                                b'/' => {
                                    self.st = St::SelfClosing;
                                    continue;
                                }
                                b'>' => {
                                    self.st = St::Data;
                                    continue;
                                }
                                _ => {}
                            }
                        }
                        if b.is_ascii_alphabetic() {
                            self.push_temp(b);
                        } else {
                            self.st = back;
                            again = true;
                        }
                    }
                    St::Script => {
                        if b == b'<' {
                            self.tag_start = at;
                            self.st = St::ScriptLt;
                        }
                    }
                    St::ScriptLt => match b {
                        b'/' => {
                            self.clear_temp();
                            self.st = St::ScriptEndOpen;
                        }
                        b'!' => self.st = St::ScriptEscapeStart,
                        _ => {
                            self.st = St::Script;
                            again = true;
                        }
                    },
                    St::ScriptEscapeStart => match b {
                        b'-' => self.st = St::ScriptEscapeStartDash,
                        _ => {
                            self.st = St::Script;
                            again = true;
                        }
                    },
                    St::ScriptEscapeStartDash => match b {
                        b'-' => self.st = St::EscapedDashDash,
                        _ => {
                            self.st = St::Script;
                            again = true;
                        }
                    },
                    St::Escaped => match b {
                        b'-' => self.st = St::EscapedDash,
                        b'<' => {
                            self.tag_start = at;
                            self.st = St::EscapedLt;
                        }
                        _ => {}
                    },
                    St::EscapedDash => match b {
                        b'-' => self.st = St::EscapedDashDash,
                        b'<' => {
                            self.tag_start = at;
                            self.st = St::EscapedLt;
                        }
                        _ => self.st = St::Escaped,
                    },
                    St::EscapedDashDash => match b {
                        b'-' => {}
                        b'<' => {
                            self.tag_start = at;
                            self.st = St::EscapedLt;
                        }
                        b'>' => self.st = St::Script,
                        _ => self.st = St::Escaped,
                    },
                    St::EscapedLt => match b {
                        b'/' => {
                            self.clear_temp();
                            self.st = St::EscapedEndOpen;
                        }
                        c if c.is_ascii_alphabetic() => {
                            self.clear_temp();
                            self.push_temp(c);
                            self.st = St::DoubleEscapeStart;
                        }
                        _ => {
                            self.st = St::Escaped;
                            again = true;
                        }
                    },
                    St::DoubleEscapeStart => match b {
                        c if ws(c) || c == b'/' || c == b'>' => {
                            self.st = if self.temp_is(b"script") {
                                St::DoubleEscaped
                            } else {
                                St::Escaped
                            };
                        }
                        c if c.is_ascii_alphabetic() => self.push_temp(c),
                        _ => {
                            self.st = St::Escaped;
                            again = true;
                        }
                    },
                    St::DoubleEscaped => match b {
                        b'-' => self.st = St::DoubleEscapedDash,
                        b'<' => self.st = St::DoubleEscapedLt,
                        _ => {}
                    },
                    St::DoubleEscapedDash => match b {
                        b'-' => self.st = St::DoubleEscapedDashDash,
                        b'<' => self.st = St::DoubleEscapedLt,
                        _ => self.st = St::DoubleEscaped,
                    },
                    St::DoubleEscapedDashDash => match b {
                        b'-' => {}
                        b'<' => self.st = St::DoubleEscapedLt,
                        b'>' => self.st = St::Script,
                        _ => self.st = St::DoubleEscaped,
                    },
                    St::DoubleEscapedLt => match b {
                        b'/' => {
                            self.clear_temp();
                            self.st = St::DoubleEscapeEnd;
                        }
                        _ => {
                            self.st = St::DoubleEscaped;
                            again = true;
                        }
                    },
                    St::DoubleEscapeEnd => match b {
                        c if ws(c) || c == b'/' || c == b'>' => {
                            self.st = if self.temp_is(b"script") {
                                St::Escaped
                            } else {
                                St::DoubleEscaped
                            };
                        }
                        c if c.is_ascii_alphabetic() => self.push_temp(c),
                        _ => {
                            self.st = St::DoubleEscaped;
                            again = true;
                        }
                    },
                    St::Plaintext => {
                        // No tag can follow: nothing more to count.
                        self.pos = limit;
                    }
                }
            }
        }
        (limit, Stop::Limit)
    }

    /// The raw text state an end-tag state falls back to.
    fn raw_state_of(&self, st: St) -> St {
        match st {
            St::RawEndOpen | St::RawEndName => St::Raw,
            St::ScriptEndOpen | St::ScriptEndName => St::Script,
            _ => St::Escaped,
        }
    }

    /// A tag ends at `>`: back to data; a start tag that may switch the tokenizer stops the
    /// scan so the caller can ask the tree builder.
    fn emit_tag(&mut self) -> Option<Stop> {
        self.st = St::Data;
        self.switch_name().then_some(Stop::Switch)
    }

    fn too_many(&mut self) -> Stop {
        // This tag is never fed: its checks are not charged.
        let tag_checks = self.attrs * (self.attrs + 1) / 2;
        self.charge = self.charge.saturating_sub(tag_checks);
        // The scan is done: nothing after this tag is fed.
        self.st = St::Plaintext;
        Stop::TooMany { attrs: self.attrs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attribute counts of the tags the scan finds, with a fixed answer for switches.
    fn counts(html: &str, switch: Switch) -> Vec<u64> {
        let mut scan = Scan::new(u64::MAX);
        let mut out = Vec::new();
        let bytes = html.as_bytes();
        loop {
            let (_, stop) = scan.advance(bytes, bytes.len());
            match stop {
                Stop::Limit => break,
                Stop::Switch => {
                    out.push(scan.attrs);
                    scan.switch(switch);
                }
                Stop::Cdata => scan.cdata(false),
                Stop::TooMany { .. } => unreachable!(),
            }
        }
        out
    }

    #[test]
    fn script_text_holds_no_tags_until_its_end_tag() {
        // Inside script data `<p a b>` is text; the end tag carries two attributes.
        let mut scan = Scan::new(2);
        let page = b"<script><p a b c></script x y><p q>";
        let (_, stop) = scan.advance(page, page.len());
        assert_eq!(stop, Stop::Switch);
        scan.switch(Switch::Script);
        let (_, stop) = scan.advance(page, page.len());
        assert_eq!(
            stop,
            Stop::Limit,
            "two attributes on the end tag are within the cap"
        );

        let mut scan = Scan::new(1);
        let (_, stop) = scan.advance(page, page.len());
        assert_eq!(stop, Stop::Switch);
        scan.switch(Switch::Script);
        let (at, stop) = scan.advance(page, page.len());
        assert_eq!(stop, Stop::TooMany { attrs: 2 });
        assert_eq!(&page[at..at + 2], b"</");
    }

    #[test]
    fn double_escaped_script_does_not_end_at_its_end_tag() {
        let page = b"<script><!--<script></script x y z>--></script><p a b>";
        let mut scan = Scan::new(2);
        assert_eq!(scan.advance(page, page.len()).1, Stop::Switch);
        scan.switch(Switch::Script);
        assert_eq!(scan.advance(page, page.len()).1, Stop::Limit);
    }

    #[test]
    fn quotes_and_comments_hide_markup() {
        assert_eq!(
            counts("<p a='>' b=\"<x y z>\" c>", Switch::Data),
            Vec::<u64>::new()
        );
        let mut scan = Scan::new(3);
        let page = b"<!-- <p a b c d e> --><p a='>' b=\"<x>\" c><!--><p a b c d>";
        let (at, stop) = scan.advance(page, page.len());
        assert_eq!(stop, Stop::TooMany { attrs: 4 });
        assert_eq!(&page[at..], b"<p a b c d>");
    }

    #[test]
    fn switch_tags_stop_the_scan_after_their_end() {
        assert_eq!(
            counts("<title a>x</title><style b c>y</style>", Switch::Raw),
            vec![1, 2]
        );
    }
}
