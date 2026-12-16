// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of the `mailstore_mbox` target, shared with the stable seed test of mailstore: the
//! bytes after the first are split as an mbox file, with small caps the first byte picks. It
//! must never panic, and the events must account for the file: the preamble and the spans
//! follow each other from the start to the end (a byte order mark belongs to the first line),
//! each message's hash
//! is the hash of its unquoted contents, its head fits the cap and starts its span, and
//! the work (line pieces read) grows with the length.

use std::io::Cursor;

use mailstore::{MboxCaps, MboxEvent, Splitter, parse_separator, unquote};
use sha2::{Digest, Sha256};

/// The UTF-8 byte order mark the splitter skips at the start of the first line.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Splits `data` and checks the events; returns the line pieces read.
pub fn run(data: &[u8]) -> u64 {
    let (opts, bytes) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let caps = MboxCaps {
        max_message_bytes: 1 + u64::from(opts & 0x0F) * 64,
        max_head_bytes: 1 + usize::from(opts >> 4) * 16,
    };
    let mut splitter = Splitter::new(Cursor::new(bytes), caps);
    let mut pos = 0;
    let mut next_index = 0;
    for event in splitter.by_ref() {
        match event.expect("a byte slice reads without an error") {
            MboxEvent::Preamble { len } => {
                assert_eq!(pos, 0);
                assert!(len > 0);
                pos += len;
            }
            MboxEvent::TooLarge { index, offset, len } => {
                assert_eq!((index, offset), (next_index, pos));
                next_index += 1;
                pos += len;
            }
            MboxEvent::Message(entry) => {
                assert_eq!((entry.index, entry.offset), (next_index, pos));
                let span = &bytes[entry.offset as usize..(entry.offset + entry.len) as usize];
                let line_end = span
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(span.len(), |i| i + 1);
                let skip = if entry.offset == 0 && span.starts_with(BOM) {
                    BOM.len()
                } else {
                    0
                };
                assert!(span[skip..].starts_with(b"From "), "{span:?}");
                if line_end <= mailstore::LINE_PIECE_BYTES {
                    assert!(parse_separator(&span[skip..line_end]).is_some());
                }
                let end = span.len() - entry.tail as usize;
                assert!(line_end <= end, "the tail is in the contents");
                let contents = unquote(&span[line_end..end]);
                assert!(contents.len() as u64 <= caps.max_message_bytes);
                let sha: String = Sha256::digest(&contents)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                assert_eq!(sha, entry.sha256);
                assert!(entry.head.len() <= caps.max_head_bytes);
                // The header block's closing empty line stays in the head, also when it is
                // the tail of the span.
                assert!(unquote(&span[line_end..]).starts_with(&entry.head));
                next_index += 1;
                pos += entry.len;
            }
            MboxEvent::UndatedFrom { index, .. } | MboxEvent::PossibleSeparator { index, .. } => {
                // Reported before the event of its span, so the span is the next one.
                match index {
                    None => assert_eq!(next_index, 0, "a preamble line after a message"),
                    Some(index) => assert_eq!(index, next_index),
                }
            }
        }
    }
    assert_eq!(pos, bytes.len() as u64, "the events cover the file");
    let pieces = splitter.lines_read();
    assert!(
        pieces <= bytes.len() as u64 + 1,
        "{pieces} pieces for {} bytes",
        bytes.len()
    );
    pieces
}
