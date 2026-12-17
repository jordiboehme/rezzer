// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of the `mail_read` target, shared with the stable seed test of the mail reader:
//! the bytes after the first are read as one mail (an `.eml`, or the message of an `.emlx` when
//! the first byte is odd), alone, with the forward depth the first byte picks. It must never
//! panic; every part it hands on as a document of its own has a part id of its own, the hash
//! of its bytes and a key that is safe as a file name, no forward is handed on when the depth
//! limit is 0, and the MIME work stays within the boundary search budget of the reader
//! (`MAIL_MIME_DEPTH + 1` searches over the input plus the floor) and a few passes more.

use std::sync::Arc;

use rezzer_limits::{Budget, Limits};
use rezzer_model::{Bytes, Confidence, Detection, FormatId, ReadOptions, Source};
use rezzer_read_mail::{DerivedKind, MAIL_MIME_DEPTH, MessageContext, SourceFormat, read_message};
use sha2::{Digest, Sha256};

/// Passes over the input beyond the boundary searches: the parse, the header scans, the
/// decode and the key hashes, each a pass or two.
const EXTRA_PASSES: u64 = 4;

/// Reads `data`; returns the MIME work steps of the read (`None` without debug assertions).
pub fn run(data: &[u8]) -> Option<u64> {
    let (opts, bytes) = data.split_first().map_or((0, data), |(o, r)| (*o, r));
    let (format, source_format) = if opts & 1 == 1 {
        (FormatId::Emlx, SourceFormat::Emlx)
    } else {
        (FormatId::Eml, SourceFormat::Eml)
    };
    let src = Source {
        path: None,
        name: "fuzz.eml".into(),
        mime: None,
        bytes: Bytes::Owned(Arc::new(bytes.to_vec())),
        sha256: "00".repeat(32),
        size: bytes.len() as u64,
        format,
        detection: Detection {
            confidence: Confidence::Likely,
            evidence: "fuzz".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
    };
    let limits = Limits {
        max_container_depth: u32::from(opts >> 1 & 3),
        ..Limits::default()
    };
    let before = mimeparts::work_steps();
    let read = read_message(
        &src,
        &MessageContext::alone(source_format),
        &ReadOptions::default(),
        &Budget::new(limits.clone()),
    );
    let steps = mimeparts::work_steps().zip(before).map(|(a, b)| a - b);
    let mut ids: Vec<&str> = read.derived.iter().map(|d| d.part.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), read.derived.len(), "a part is handed on twice");
    for derived in &read.derived {
        let sha: String = Sha256::digest(&derived.bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(sha, derived.sha256);
        assert!(mailstore::is_key_safe(&derived.key), "{}", derived.key);
        assert!(
            limits.max_container_depth > 0 || derived.kind != DerivedKind::Forward,
            "a forward past the depth limit 0"
        );
    }
    if let Some(steps) = steps {
        let floor = mimeparts::Caps::default().min_search_bytes;
        let factor = u64::from(MAIL_MIME_DEPTH) + 1 + EXTRA_PASSES;
        assert!(
            steps <= floor + factor * bytes.len() as u64,
            "{steps} steps for {} bytes",
            bytes.len()
        );
    }
    steps
}
