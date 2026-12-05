// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vision cache: one JSON file per model call, keyed by what the call got, so a second run
//! (or the same picture in another file) does not call the model again.
//!
//! The key is the SHA-256 of the exact PNG bytes sent, the regions and a hash of the engine's
//! fingerprint (model, prompt, versions). Only a reading with text is stored: a failure (the
//! watchdog, a cancel, an error, no text) is never cached, so a retry runs the model again.
//! Entries are written atomically (temporary file, then rename). The cache is best effort: any
//! error is skipped and the call goes on. Eviction is the pipeline's: it counts these files
//! with its own entries and removes the oldest first.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use pagevision::{Fingerprint, PageResult, Region};
use sha2::{Digest, Sha256};

/// The name of the folder inside the cache dir.
pub const VISION_DIR: &str = "vision";

/// The cache of model readings in one folder.
#[derive(Debug, Clone)]
pub struct VisionCache {
    dir: PathBuf,
}

impl VisionCache {
    /// A cache in `dir`, which is `<cache_dir>/vision/`. The folder is made on the first write.
    pub fn new(dir: PathBuf) -> Self {
        VisionCache { dir }
    }

    /// The folder of the entries.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// The key of one call, as lowercase hex: the SHA-256 of the exact `input_png` bytes, the
    /// `regions` and the `fingerprint`. Every part is length-prefixed, so no two inputs can
    /// give the same bytes to hash.
    pub fn key(input_png: &[u8], regions: &[Region], fingerprint: &Fingerprint) -> String {
        // serde_json writes struct fields in declaration order, so the text is stable.
        let regions = serde_json::to_vec(regions).unwrap_or_default();
        let fingerprint = Sha256::digest(serde_json::to_vec(fingerprint).unwrap_or_default());
        let mut hash = Sha256::new();
        for part in [input_png, &regions, fingerprint.as_slice()] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// The reading stored under `key`, if there is one that parses.
    pub fn get(&self, key: &str) -> Option<PageResult> {
        let path = self.path(key);
        let text = std::fs::read(&path).ok()?;
        let result: PageResult = serde_json::from_slice(&text).ok()?;
        // A hit makes the entry the most recently used one for eviction.
        let _ = File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(SystemTime::now()));
        Some(result)
    }

    /// Stores a reading. A reading with no text is not stored.
    pub fn put(&self, key: &str, result: &PageResult) {
        if !result.blocks.iter().any(|b| !b.markdown.trim().is_empty()) {
            return;
        }
        // Best effort: an unwritable cache only costs speed.
        let _ = self.write(key, result);
    }

    fn write(&self, key: &str, result: &PageResult) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut tmp = tempfile::Builder::new()
            .prefix(".entry-")
            .suffix(".tmp")
            .tempfile_in(&self.dir)?;
        let mut out = BufWriter::with_capacity(64 * 1024, tmp.as_file_mut());
        serde_json::to_writer(&mut out, result)?;
        out.flush()?;
        drop(out);
        tmp.persist(self.path(key)).map_err(|e| e.error)?;
        Ok(())
    }
}
