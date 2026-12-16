// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The XML mode of the byte pre-scan: it runs ahead of xml5ever's tokenizer and counts the
//! attributes of every tag before the tokenizer sees it.
//!
//! Why: like html5ever's, xml5ever's tokenizer checks each new attribute name against all
//! earlier ones of the same tag, and it puts every namespace declaration in front of the
//! attributes it has, so one tag with k attributes costs about k * k steps before any token
//! reaches Rezzer (see `vendor/xml5ever/UPSTREAM.md`). The scan stops the read before a tag
//! with more than `max_tag_attrs` attributes.
//!
//! How it stays exact: it follows the states of xml5ever 0.40's tokenizer (data, tags and
//! attributes, end tags, processing instructions, comments, CDATA, doctype, bogus comments).
//! Unlike HTML, no tokenizer state depends on the tree builder, so the scan never has to stop
//! and ask. The tokenizer reads characters; the scan reads bytes, which gives the same
//! transitions because every byte that changes a state is ASCII and the bytes of a
//! multi-byte character never are. White space is tab, line feed, space and carriage return
//! (the tokenizer turns a carriage return into a line feed and drops a line feed right after
//! it, which no state tells apart from more white space).
//!
//! What it may count differently: a duplicate attribute is counted (the tokenizer drops it,
//! but pays its check), so a count may be higher than the token's attributes; never lower.

use crate::scan::Stop;

/// The tokenizer states that matter for finding tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Data,
    /// After `<`.
    TagOpen,
    /// After `</`.
    EndTagOpen,
    EndTagName,
    EndTagNameAfter,
    /// After `<?`: the first character starts the target (or white space a bogus comment).
    PiFirst,
    /// Target or data of a processing instruction: it ends at `?>`.
    Pi,
    PiQuestion,
    TagName,
    TagEmpty,
    AttrNameBefore,
    AttrName,
    AttrNameAfter,
    ValueBefore,
    ValueDq,
    ValueSq,
    ValueUnquoted,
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
    BogusComment,
    Cdata,
    CdataBracket,
    CdataEnd,
    /// Every doctype state ends at the first `>` (also inside a quoted identifier).
    Doctype,
    /// Over the cap: nothing more is scanned.
    Done,
}

fn ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b' ' | b'\r')
}

pub(crate) struct XmlScan {
    st: St,
    /// Next byte to read.
    pos: usize,
    max_tag_attrs: u64,
    /// Start of the tag being read (its `<`).
    tag_start: usize,
    attrs: u64,
}

impl XmlScan {
    pub(crate) fn new(max_tag_attrs: u64) -> Self {
        Self {
            st: St::Data,
            pos: 0,
            max_tag_attrs,
            tag_start: 0,
            attrs: 0,
        }
    }

    /// A new attribute starts. Returns false when the tag goes over the cap.
    fn new_attr(&mut self) -> bool {
        self.attrs += 1;
        self.attrs <= self.max_tag_attrs
    }

    fn too_many(&mut self) -> Stop {
        self.st = St::Done;
        Stop::TooMany { attrs: self.attrs }
    }

    /// Scans `bytes` from the current position up to `limit` and returns the position fed up
    /// to and why it stopped: [`Stop::Limit`] or [`Stop::TooMany`] (at the `<` of that tag).
    /// Work: one step per byte, each byte once, plus the few bytes of a `<!` look-ahead.
    pub(crate) fn advance(&mut self, bytes: &[u8], limit: usize) -> (usize, Stop) {
        while self.pos < limit {
            let b = bytes[self.pos];
            let at = self.pos;
            self.pos += 1;
            // `reconsume`: a state that does not take this byte sets `again`.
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
                        b'!' => {
                            // xml5ever looks ahead for `--`, `[CDATA[` and `DOCTYPE`, in that
                            // order and in any case; anything else is a bogus comment.
                            let rest = &bytes[self.pos..];
                            let starts = |p: &[u8]| {
                                rest.len() >= p.len() && rest[..p.len()].eq_ignore_ascii_case(p)
                            };
                            if starts(b"--") {
                                self.pos += 2;
                                self.st = St::CommentStart;
                            } else if starts(b"[CDATA[") {
                                self.pos += 7;
                                self.st = St::Cdata;
                            } else if starts(b"DOCTYPE") {
                                self.pos += 7;
                                self.st = St::Doctype;
                            } else {
                                self.st = St::BogusComment;
                            }
                        }
                        b'/' => self.st = St::EndTagOpen,
                        b'?' => self.st = St::PiFirst,
                        b'\t' | b'\n' | b' ' | b'\r' | b':' | b'<' | b'>' => {
                            self.st = St::Data;
                            again = true;
                        }
                        _ => {
                            self.attrs = 0;
                            self.st = St::TagName;
                        }
                    },
                    St::EndTagOpen => match b {
                        b'>' => self.st = St::Data,
                        b'\t' | b'\n' | b' ' | b'\r' | b'<' | b':' => {
                            self.st = St::Data;
                            again = true;
                        }
                        _ => self.st = St::EndTagName,
                    },
                    St::EndTagName => match b {
                        c if ws(c) || c == b'/' => self.st = St::EndTagNameAfter,
                        b'>' => self.st = St::Data,
                        _ => {}
                    },
                    St::EndTagNameAfter => {
                        if b == b'>' {
                            self.st = St::Data;
                        }
                    }
                    St::PiFirst => {
                        if ws(b) {
                            self.st = St::BogusComment;
                        } else {
                            // The first character is the target's, even `?` or `>`.
                            self.st = St::Pi;
                        }
                    }
                    St::Pi => {
                        if b == b'?' {
                            self.st = St::PiQuestion;
                        }
                    }
                    St::PiQuestion => match b {
                        b'>' => self.st = St::Data,
                        b'?' => {}
                        _ => self.st = St::Pi,
                    },
                    St::TagName => match b {
                        c if ws(c) => self.st = St::AttrNameBefore,
                        b'>' => self.st = St::Data,
                        b'/' => self.st = St::TagEmpty,
                        _ => {}
                    },
                    St::TagEmpty => {
                        if b == b'>' {
                            self.st = St::Data;
                        } else {
                            self.st = St::ValueBefore;
                            again = true;
                        }
                    }
                    St::AttrNameBefore => match b {
                        c if ws(c) || c == b':' => {}
                        b'>' => self.st = St::Data,
                        b'/' => self.st = St::TagEmpty,
                        _ => {
                            if !self.new_attr() {
                                return (self.tag_start, self.too_many());
                            }
                            self.st = St::AttrName;
                        }
                    },
                    St::AttrName => match b {
                        b'=' => self.st = St::ValueBefore,
                        b'>' => self.st = St::Data,
                        c if ws(c) => self.st = St::AttrNameAfter,
                        b'/' => self.st = St::TagEmpty,
                        _ => {}
                    },
                    St::AttrNameAfter => match b {
                        c if ws(c) => {}
                        b'=' => self.st = St::ValueBefore,
                        b'>' => self.st = St::Data,
                        b'/' => self.st = St::TagEmpty,
                        _ => {
                            if !self.new_attr() {
                                return (self.tag_start, self.too_many());
                            }
                            self.st = St::AttrName;
                        }
                    },
                    St::ValueBefore => match b {
                        c if ws(c) => {}
                        b'"' => self.st = St::ValueDq,
                        b'\'' => self.st = St::ValueSq,
                        b'>' => self.st = St::Data,
                        // `&` is reconsumed in the unquoted value; the reference reads only
                        // name characters, `#` and `;`, so it changes no state here.
                        _ => self.st = St::ValueUnquoted,
                    },
                    St::ValueDq => {
                        if b == b'"' {
                            self.st = St::AttrNameBefore;
                        }
                    }
                    St::ValueSq => {
                        if b == b'\'' {
                            self.st = St::AttrNameBefore;
                        }
                    }
                    St::ValueUnquoted => match b {
                        c if ws(c) => self.st = St::AttrNameBefore,
                        b'>' => self.st = St::Data,
                        _ => {}
                    },
                    St::CommentStart => match b {
                        b'-' => self.st = St::CommentStartDash,
                        b'>' => self.st = St::Data,
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
                    },
                    St::CommentStartDash => match b {
                        b'-' => self.st = St::CommentEnd,
                        b'>' => self.st = St::Data,
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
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
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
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
                        _ => {
                            self.st = St::Comment;
                            again = true;
                        }
                    },
                    St::BogusComment | St::Doctype => {
                        if b == b'>' {
                            self.st = St::Data;
                        }
                    }
                    St::Cdata => {
                        if b == b']' {
                            self.st = St::CdataBracket;
                        }
                    }
                    St::CdataBracket => match b {
                        b']' => self.st = St::CdataEnd,
                        _ => self.st = St::Cdata,
                    },
                    St::CdataEnd => match b {
                        b'>' => self.st = St::Data,
                        b']' => {}
                        _ => self.st = St::Cdata,
                    },
                    St::Done => {
                        self.pos = limit;
                    }
                }
            }
        }
        (limit, Stop::Limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(xml: &str, cap: u64) -> (usize, Stop) {
        let mut scan = XmlScan::new(cap);
        scan.advance(xml.as_bytes(), xml.len())
    }

    #[test]
    fn markup_that_holds_no_tag_is_not_counted() {
        for doc in [
            "<!-- <p a b c d> --><r/>",
            "<?pi <p a b c d>?><r/>",
            "<?pi data ?? <p a b c d e>?><r/>",
            "<![CDATA[<p a b c d>]]><r/>",
            "<![cdata[<p a b c d>]]><r/>",
            "<!DOCTYPE x PUBLIC \"<p a b c d\"><r/>",
            "<!bogus <p a b c d><r/>",
            "<r a='<p b c d>' e=\"<p f g h>\"/>",
            "</p a b c d>",
        ] {
            assert_eq!(stop(doc, 2).1, Stop::Limit, "{doc}");
        }
    }

    #[test]
    fn tags_over_the_cap_stop_at_their_start() {
        let doc = "<r><!-- x --><p a='1' b=2 c d/>";
        let (at, s) = stop(doc, 3);
        assert_eq!(s, Stop::TooMany { attrs: 4 });
        assert_eq!(&doc[at..], "<p a='1' b=2 c d/>");
        // A doctype ends at its first `>`, so a tag after that is a tag.
        let doc = "<!DOCTYPE x [<p a b c d>]>";
        assert_eq!(stop(doc, 3).1, Stop::Limit);
        let doc = "<!DOCTYPE x [<!ENTITY e 'v'>]><p a b c d>";
        assert_eq!(stop(doc, 3).1, Stop::TooMany { attrs: 4 });
    }

    #[test]
    fn a_value_after_a_slash_is_no_attribute() {
        // `<p/ b c d>`: after `/` the tokenizer reads `b` as a value, so `c` and `d` count.
        assert_eq!(stop("<p/ b c d>", 2).1, Stop::Limit);
        assert_eq!(stop("<p/ b c d>", 1).1, Stop::TooMany { attrs: 2 });
    }
}
