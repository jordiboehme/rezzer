// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared test helpers: a counting text reader and a pipeline around it.

#![allow(dead_code)]

pub mod quine;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rezzer_limits::Budget;
use rezzer_model::{
    Asset, Blob, Block, Completeness, Document, FormatId, Inline, Loss, LossReason, ReadOptions,
    ReadOutcome, Reader, Registry, Severity, Source, source_info,
};
use rezzer_pipeline::{Config, Pipeline};

/// The start of a PNG file: enough for Rezzer to confirm the type by its signature.
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// The password that opens a file whose text holds `LOCKED` (see [`Counting`]).
pub const RIGHT_PASSWORD: &str = "pw-right-731";

/// A text reader that counts its reads. A file whose text holds `SLOW` is cut by a time stop
/// (as a reader's own share of the time limit would cut it); one that holds `PIC` gives one
/// picture; one that holds `PANIC` panics; one that holds `LOCKED` fails with an encrypted loss
/// unless the request's password is [`RIGHT_PASSWORD`], as a protected PDF does.
pub struct Counting {
    pub reads: Arc<AtomicUsize>,
    pub version: &'static str,
}

impl Reader for Counting {
    fn id(&self) -> &'static str {
        "counting"
    }
    fn version(&self) -> &'static str {
        self.version
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let text = String::from_utf8_lossy(src.bytes()).into_owned();
        if text.contains("PANIC") {
            panic!("the counting reader was told to stop");
        }
        if text.contains("LOCKED") && opts.password.as_deref() != Some(RIGHT_PASSWORD) {
            let mut doc = Document::new(source_info(src));
            doc.losses.push(Loss {
                location: "the whole file".to_string(),
                what: "the whole file: the given password does not open it".to_string(),
                why: LossReason::Encrypted,
                severity: Severity::Error,
            });
            return ReadOutcome {
                document: doc,
                completeness: Completeness::Failed,
                blobs: Vec::new(),
                targets: Vec::new(),
            };
        }
        if text.contains("SLOW") {
            budget.note_time_stop();
        }
        let mut doc = Document::new(source_info(src));
        let mut blobs = Vec::new();
        if text.contains("PIC") {
            doc.assets.push(Asset {
                id: "pic-1".to_string(),
                path: None,
                sha256: "0".repeat(64),
                mime: "image/png".to_string(),
                caption: None,
                alt: None,
                needs_vision: true,
                codes: Vec::new(),
                code_unread: false,
                shows: None,
                vision_note: None,
            });
            blobs.push(Blob {
                asset: "pic-1".to_string(),
                bytes: PNG.to_vec(),
            });
        }
        doc.body.push(Block::Paragraph {
            inlines: vec![Inline::Text {
                text,
                emphasis: false,
                strong: false,
                strike: false,
                mark: None,
                no_label: false,
            }],
            role: None,
            anchor: None,
        });
        ReadOutcome {
            document: doc,
            completeness: Completeness::Complete,
            blobs,
            targets: Vec::new(),
        }
    }
}

/// A pipeline without a cache whose text reader is a [`Counting`] of `version`, and its
/// counter.
pub fn counting_pipeline(version: &'static str) -> (Pipeline, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    (
        counting_pipeline_with(version, reads.clone(), Config::default()),
        reads,
    )
}

/// As [`counting_pipeline`], counting into `reads`, with `config` (the cache is turned off).
pub fn counting_pipeline_with(
    version: &'static str,
    reads: Arc<AtomicUsize>,
    config: Config,
) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(Counting { reads, version }));
    let config = Config {
        cache: false,
        ..config
    };
    Pipeline::new(config, registry)
}

/// A ZIP archive of `entries` (name, bytes), deflated. Copied from `crates/rezzer/tests/hostile.rs`.
pub fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    zip_with(entries, zip::CompressionMethod::Deflated)
}

/// A ZIP archive of `entries` (name, bytes), stored as they are.
pub fn zip_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    zip_with(entries, zip::CompressionMethod::Stored)
}

fn zip_with(entries: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(method);
    for (name, bytes) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Renames every `from` in the archive's local and central headers to `to` (same length), so
/// two entries share a name. Gives how many names were patched.
pub fn rename_in_zip(bytes: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    assert_eq!(from.len(), to.len());
    let mut patched = 0;
    for i in 0..bytes.len().saturating_sub(from.len()) {
        if &bytes[i..i + from.len()] == from {
            bytes[i..i + to.len()].copy_from_slice(to);
            patched += 1;
        }
    }
    patched
}

/// Sets the encryption flag (bit 0) in the local and central header of the entry `name`.
pub fn mark_encrypted(bytes: &mut [u8], name: &[u8]) {
    for (signature, flags, name_at) in [
        ([0x50u8, 0x4b, 0x03, 0x04], 6usize, 30usize),
        ([0x50, 0x4b, 0x01, 0x02], 8, 46),
    ] {
        let mut i = 0;
        while i + name_at + name.len() <= bytes.len() {
            if bytes[i..i + 4] == signature && &bytes[i + name_at..i + name_at + name.len()] == name
            {
                bytes[i + flags] |= 1;
            }
            i += 1;
        }
    }
}
