// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared test helpers: a counting text reader and a pipeline around it.

#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rezzer_limits::Budget;
use rezzer_model::{
    Asset, Blob, Block, Completeness, Document, FormatId, Inline, ReadOptions, ReadOutcome, Reader,
    Registry, Source, source_info,
};
use rezzer_pipeline::{Config, Pipeline};

/// The start of a PNG file: enough for Rezzer to confirm the type by its signature.
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// A text reader that counts its reads. A file whose text holds `SLOW` is cut by a time stop
/// (as a reader's own share of the time limit would cut it); one that holds `PIC` gives one
/// picture; one that holds `PANIC` panics.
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
    fn read(&self, src: &Source, _opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let text = String::from_utf8_lossy(src.bytes()).into_owned();
        if text.contains("PANIC") {
            panic!("the counting reader was told to stop");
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
            }],
            role: None,
            anchor: None,
        });
        ReadOutcome {
            document: doc,
            completeness: Completeness::Complete,
            blobs,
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
