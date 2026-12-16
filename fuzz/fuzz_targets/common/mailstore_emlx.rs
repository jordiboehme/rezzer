// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of the `mailstore_emlx` target, shared with the stable seed test of mailstore: the
//! bytes after the first are framed as an `.emlx` file under a name the first byte picks. It
//! must never panic; a frame must hold exactly the count's bytes after the count line, the
//! plist the rest, and `partial` must follow the name. The attachment folder of a partial
//! message is built from pieces of the bytes and must never hold a path step.

use mailstore::{EmlxError, emlx_count_line, parse_emlx, partial_part_path, plist_follows};

const NAMES: [&str; 6] = [
    "1.emlx",
    "2.partial.emlx",
    "3.PARTIAL.EMLX",
    ".partial.emlx",
    "4.emlxx",
    "../5.partial.emlx",
];

/// Frames `data`; returns whether it is a frame.
pub fn run(data: &[u8]) -> bool {
    let (opts, bytes) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let name = NAMES[usize::from(opts) % NAMES.len()];
    let text = String::from_utf8_lossy(bytes);
    let middle = text
        .char_indices()
        .nth(text.chars().count() / 2)
        .map_or(text.len(), |(i, _)| i);
    let (stem, part) = text.split_at(middle);
    if let Some(path) = partial_part_path(stem, part) {
        for step in &path[1..] {
            assert!(!step.is_empty() && !step.contains(['/', '\\', '\0']));
            assert!(step.chars().any(|c| c != '.'));
        }
    }
    match parse_emlx(bytes, name) {
        Ok(frame) => {
            let (declared, start) = emlx_count_line(bytes).expect("a frame has a count line");
            assert_eq!(frame.message.start, start);
            assert_eq!(frame.message.len() as u64, declared);
            match &frame.plist {
                Some(plist) => {
                    assert_eq!(plist.start, frame.message.end);
                    assert_eq!(plist.end, bytes.len());
                    let _ = plist_follows(&bytes[plist.clone()]);
                }
                None => assert_eq!(frame.message.end, bytes.len()),
            }
            let partial = name.len() > ".partial.emlx".len()
                && name.to_ascii_lowercase().ends_with(".partial.emlx");
            assert_eq!(frame.partial, partial, "{name}");
            true
        }
        Err(EmlxError::NoCountLine) => {
            assert!(emlx_count_line(bytes).is_none());
            false
        }
        Err(EmlxError::CountPastEnd {
            declared,
            available,
        }) => {
            assert!(declared > available);
            let (count, start) = emlx_count_line(bytes).expect("a count line");
            assert_eq!(count, declared);
            assert_eq!(available, (bytes.len() - start) as u64);
            false
        }
    }
}
