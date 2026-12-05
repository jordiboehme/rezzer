// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A scripted engine for tests (feature `fake`): no model, the answers come from a list.

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};

use pagevision::{
    BBox, Block, Content, Fingerprint, PageError, PageResult, Region, Regions, Stats, StopHook,
};
use sha2::{Digest, Sha256};

use crate::VisionEngine;

/// The model id the fake reports.
pub const FAKE_MODEL: &str = "fake-vision";

/// One scripted answer to a `read` call, in call order.
#[derive(Debug)]
pub enum FakeAnswer {
    /// A result with these blocks; no stop check.
    Blocks(Vec<Block>),
    /// A result with no block.
    Empty,
    /// The call fails.
    Error(PageError),
    /// One stop check per "token", `n` of them, then a paragraph `slow answer`. A stop ends
    /// the call with `PageError::Stopped`.
    StallTokens(u64),
}

/// What one `read` call got.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeCall {
    pub png_sha256: String,
    /// The size of the PNG.
    pub width: u32,
    pub height: u32,
    pub regions: Vec<Region>,
}

type Tick = Box<dyn Fn() + Send>;

/// The scripted engine.
pub struct FakeEngine {
    script: VecDeque<FakeAnswer>,
    calls: Arc<Mutex<Vec<FakeCall>>>,
    region_calls: Arc<Mutex<Vec<String>>>,
    regions: Vec<Region>,
    fingerprint: Fingerprint,
    tick: Option<Tick>,
}

impl FakeEngine {
    /// An engine that answers `read` calls with `script`, then fails each further call.
    pub fn new(script: Vec<FakeAnswer>) -> Self {
        FakeEngine {
            script: script.into(),
            calls: Arc::default(),
            region_calls: Arc::default(),
            regions: Vec::new(),
            fingerprint: pagevision::fingerprint(),
            tick: None,
        }
    }

    /// The regions `regions` answers with.
    pub fn with_regions(mut self, regions: Vec<Region>) -> Self {
        self.regions = regions;
        self
    }

    /// The fingerprint the engine reports, in place of pagevision's own, so a test can change
    /// one thing the cache key depends on.
    pub fn with_fingerprint(mut self, fingerprint: Fingerprint) -> Self {
        self.fingerprint = fingerprint;
        self
    }

    /// Runs `f` before each stop check, so a test can move a clock or cancel mid-call.
    pub fn on_check(mut self, f: impl Fn() + Send + 'static) -> Self {
        self.tick = Some(Box::new(f));
        self
    }

    /// The `read` calls so far.
    pub fn calls(&self) -> Arc<Mutex<Vec<FakeCall>>> {
        self.calls.clone()
    }

    /// The SHA-256 of the PNG of each `regions` call so far.
    pub fn region_calls(&self) -> Arc<Mutex<Vec<String>>> {
        self.region_calls.clone()
    }
}

/// A paragraph block over the whole picture.
pub fn paragraph(text: &str) -> Block {
    Block {
        bbox: BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 1000,
        },
        certainty: 1.0,
        content: Content::Paragraph {
            text: text.to_string(),
        },
        markdown: text.to_string(),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn size(png: &[u8]) -> Result<(u32, u32), PageError> {
    image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|e| PageError::Image(e.to_string()))
}

fn result(width: u32, height: u32, blocks: Vec<Block>) -> PageResult {
    let markdown = blocks
        .iter()
        .map(|b| b.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    PageResult {
        width_px: width,
        height_px: height,
        blocks,
        markdown,
        truncated: false,
        stats: Stats::default(),
        fingerprint: pagevision::fingerprint(),
        raw: None,
    }
}

impl VisionEngine for FakeEngine {
    fn model_id(&self) -> &str {
        FAKE_MODEL
    }

    fn fingerprint(&self) -> Fingerprint {
        self.fingerprint.clone()
    }

    fn regions(&mut self, png: &[u8]) -> Result<Regions, PageError> {
        let (width, height) = size(png)?;
        self.region_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sha256_hex(png));
        Ok(Regions {
            width_px: width,
            height_px: height,
            regions: self.regions.clone(),
            notes: Vec::new(),
        })
    }

    fn read(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        let (width, height) = size(png)?;
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(FakeCall {
                png_sha256: sha256_hex(png),
                width,
                height,
                regions: regions.to_vec(),
            });
        match self.script.pop_front() {
            Some(FakeAnswer::Blocks(blocks)) => Ok(result(width, height, blocks)),
            Some(FakeAnswer::Empty) => Ok(result(width, height, Vec::new())),
            Some(FakeAnswer::Error(e)) => Err(e),
            Some(FakeAnswer::StallTokens(n)) => {
                for _ in 0..n {
                    if let Some(tick) = &self.tick {
                        tick();
                    }
                    if let Some(reason) = stop.check() {
                        return Err(PageError::Stopped(reason));
                    }
                }
                Ok(result(width, height, vec![paragraph("slow answer")]))
            }
            None => Err(PageError::Engine("the fake script ran out".to_string())),
        }
    }
}
