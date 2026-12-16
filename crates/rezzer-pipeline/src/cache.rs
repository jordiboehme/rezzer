// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The result cache: one JSON file per key holding the enriched document and its
//! completeness, so a hit skips reading and enriching.
//!
//! The key is the SHA-256 of a canonical JSON object (sorted keys) with the source hash, the
//! Rezzer version and build id, the model version and what else changes the document: the file name (readers use it, for example as the CSV sheet name, and it is a
//! detection hint), the detected format (a MIME hint can change it), the reader id and
//! version (the reader set depends on cargo features), the limits except the page size and
//! the disabled enrich passes. The request's output kind, sections, `math` and `generated_at` are not in the key: they
//! only change rendering, so Markdown and JSON runs share an entry. A request with a password
//! is never cached (decided by the pipeline). A vision run never reads or stores an entry here,
//! but its selection and fingerprint are in the key anyway, so no entry of a plain run can ever
//! match one.
//!
//! The model readings of a vision run are cached per model call in the `vision` folder of the
//! cache dir ([`rezzer_vision::VisionCache`]). Those files share the cap and the eviction with
//! the entries: eviction counts both and removes the oldest of both first.
//!
//! Entries are written atomically (temporary file, then rename). An entry that does not parse
//! is ignored and rewritten. After a write that takes the cache over
//! [`crate::Config::cache_max_bytes`], the least recently used entries (by modification
//! time, which a hit refreshes) are removed
//! until it is under 90 % of the cap. The cache is best effort: any cache error is skipped
//! silently and the run goes on.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pagevision::Fingerprint;
use rezzer_model::{Completeness, Document, MODEL_VERSION, Source, VisionSelection};
use rezzer_vision::{VISION_DIR, VisionCache};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::config::default_cache_dir;
use crate::{BUILD_ID, Config, VERSION};

pub(crate) struct Cache {
    dir: PathBuf,
    max_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    completeness: Completeness,
    document: Document,
}

impl Cache {
    /// The cache of `config`, or None when caching is off or there is no cache dir.
    pub(crate) fn of(config: &Config) -> Option<Cache> {
        Cache::with_default(config, default_cache_dir())
    }

    /// The cache of `config` with `default` as the dir when the config names none.
    pub(crate) fn with_default(config: &Config, default: Option<PathBuf>) -> Option<Cache> {
        if !config.cache {
            return None;
        }
        let dir = config.cache_dir.clone().or(default)?;
        Some(Cache {
            dir,
            max_bytes: config.cache_max_bytes,
        })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// The cache of the model readings, in the `vision` folder of the cache dir.
    pub(crate) fn vision(&self) -> VisionCache {
        VisionCache::new(self.dir.join(VISION_DIR))
    }

    /// Evicts down to the cap after a vision run, which wrote entries of its own.
    pub(crate) fn trim(&self) {
        self.evict(None);
    }

    /// The entry for `key`, if there is one that parses and belongs to `src`.
    pub(crate) fn get(&self, key: &str, src: &Source) -> Option<(Document, Completeness)> {
        let path = self.path(key);
        // One bulk read and from_slice: about twice as fast as from_reader, and an entry is
        // bounded by the cache cap.
        let text = std::fs::read(&path).ok()?;
        let entry: Entry = serde_json::from_slice(&text).ok()?;
        let fits = entry.document.model_version == MODEL_VERSION
            && entry.document.source.sha256 == src.sha256
            && entry.completeness != Completeness::Failed;
        if fits {
            // A hit makes the entry the most recently used one for eviction (LRU).
            let _ = File::options()
                .write(true)
                .open(&path)
                .and_then(|f| f.set_modified(SystemTime::now()));
        }
        fits.then_some((entry.document, entry.completeness))
    }

    /// Stores an entry. Failed results are never stored.
    pub(crate) fn put(&self, key: &str, document: &Document, completeness: Completeness) {
        if completeness == Completeness::Failed {
            return;
        }
        let entry = EntryRef {
            completeness,
            document,
        };
        // Best effort: an unwritable cache only costs speed.
        let path = self.path(key);
        if write_atomic(&self.dir, &path, &entry).is_ok() {
            self.evict(Some(&path));
        }
    }

    /// Removes the oldest entries while the cache is over its cap, down to 90 % of it. The
    /// entries are the results here and the model readings in the `vision` folder. The entry
    /// just written, if any, goes last, and only if it alone is over the cap.
    fn evict(&self, newest: Option<&Path>) {
        let mut entries: Vec<(bool, std::time::SystemTime, PathBuf, u64)> = Vec::new();
        for dir in [self.dir.clone(), self.dir.join(VISION_DIR)] {
            let Ok(dir) = std::fs::read_dir(dir) else {
                continue;
            };
            entries.extend(
                dir.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                    .filter_map(|e| {
                        let meta = e.metadata().ok().filter(|m| m.is_file())?;
                        let path = e.path();
                        let is_newest = newest == Some(path.as_path());
                        Some((is_newest, meta.modified().ok()?, path, meta.len()))
                    }),
            );
        }
        let mut total: u64 = entries.iter().map(|e| e.3).sum();
        if total <= self.max_bytes {
            return;
        }
        let target = self.max_bytes - self.max_bytes / 10;
        // Oldest first; the newest entry sorts last whatever its time says.
        entries.sort();
        for (is_newest, _, path, len) in entries {
            if total <= target || (is_newest && total <= self.max_bytes) {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

#[derive(Serialize)]
struct EntryRef<'a> {
    completeness: Completeness,
    document: &'a Document,
}

fn write_atomic(dir: &Path, path: &Path, entry: &EntryRef<'_>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".entry-")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    write_entry(tmp.as_file_mut(), entry)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Serializes `entry` through a buffer: serde_json writes token by token, which unbuffered
/// is one system call per token and made a cache miss several times slower than no cache.
fn write_entry<W: Write>(out: W, entry: &EntryRef<'_>) -> std::io::Result<()> {
    let mut buffered = BufWriter::with_capacity(64 * 1024, out);
    serde_json::to_writer(&mut buffered, entry)?;
    buffered.flush()
}

/// The cache key of one read, as lowercase hex. A vision run adds its selection and the
/// fingerprint of its engine, so no entry of a plain run matches it.
pub(crate) fn key(
    src: &Source,
    reader: Option<(&str, &str)>,
    config: &Config,
    vision: Option<(&VisionSelection, &Fingerprint)>,
) -> String {
    // The page and part sizes only change pagination and the split, which run after the
    // cache. The inline size limit is checked before the pipeline runs.
    let mut limits = serde_json::to_value(&config.limits).unwrap_or_default();
    if let Some(map) = limits.as_object_mut() {
        map.remove("page_tokens");
        map.remove("part_size");
        map.remove("max_inline_bytes");
    }
    let mut disabled = config.enrich.disabled.clone();
    disabled.sort();
    disabled.dedup();
    let mut material = json!({
        "sha256": src.sha256,
        "name": src.name,
        "mime": src.mime,
        "rezzer": VERSION,
        "build": BUILD_ID,
        "model_version": MODEL_VERSION,
        "format": rezzer_render::format_name(src.format),
        "reader": reader.map(|(id, version)| format!("{id}@{version}")),
        "limits": limits,
        "enrich_disabled": disabled,
    });
    // Added only for a vision run, so the keys of plain runs stay as they were.
    if let (Some((selection, fingerprint)), Some(map)) = (vision, material.as_object_mut()) {
        map.insert(
            "vision".to_string(),
            json!({
                "selection": format!("{selection:?}"),
                "fingerprint": serde_json::to_value(fingerprint).unwrap_or_default(),
            }),
        );
    }
    // serde_json keeps object keys sorted, so the text is canonical.
    rezzer_model::text::hex(&Sha256::digest(material.to_string().as_bytes()))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use rezzer_model::{Block, Confidence, Detection, FormatId, Inline, SourceInfo};

    use super::*;

    /// Counts write calls and bytes.
    #[derive(Default)]
    struct Counter {
        calls: usize,
        bytes: usize,
    }

    impl Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.calls += 1;
            self.bytes += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The `.json` files in `dir`.
    fn json_files(dir: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        files
    }

    fn source() -> Source {
        Source {
            path: None,
            name: "a.txt".into(),
            mime: None,
            bytes: rezzer_model::Bytes::Owned(std::sync::Arc::new(b"x".to_vec())),
            sha256: "0".repeat(64),
            size: 1,
            format: FormatId::Text,
            detection: Detection {
                confidence: Confidence::Likely,
                evidence: "test".into(),
            },
            modified: None,
            created: None,
            downloaded_from: None,
            file_tags: Vec::new(),
        }
    }

    #[test]
    fn the_key_changes_with_the_vision_selection() {
        let (src, config) = (source(), Config::default());
        let fp = Fingerprint::default();
        let plain = key(&src, None, &config, None);
        let needs = key(&src, None, &config, Some((&VisionSelection::Needs, &fp)));
        let all = key(&src, None, &config, Some((&VisionSelection::All, &fp)));
        let ids = key(
            &src,
            None,
            &config,
            Some((&VisionSelection::Ids(vec!["page-1".into()]), &fp)),
        );
        let other = Fingerprint {
            prompt_sha256: "changed".into(),
            ..Fingerprint::default()
        };
        let moved = key(&src, None, &config, Some((&VisionSelection::Needs, &other)));
        let keys = [&plain, &needs, &all, &ids, &moved];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
        // The same inputs give the same key.
        assert_eq!(
            needs,
            key(&src, None, &config, Some((&VisionSelection::Needs, &fp)))
        );
    }

    /// A file of `len` bytes in `dir` with the modification time `age` seconds after the epoch.
    fn file(dir: &Path, name: &str, len: usize, age: u64) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, vec![b'x'; len]).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(age))
            .unwrap();
        path
    }

    #[test]
    fn eviction_counts_vision_entries() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            cache: true,
            cache_dir: Some(dir.path().to_path_buf()),
            cache_max_bytes: 1024,
            ..Config::default()
        };
        let cache = Cache::with_default(&config, None).unwrap();
        let vision = dir.path().join("vision");
        // 1300 bytes in all: over the cap of 1 KiB, and the target is 922 bytes. The oldest
        // go first, whichever folder they are in.
        let oldest = file(&vision, "a.json", 300, 10);
        let old_json = file(dir.path(), "b.json", 300, 20);
        let newer = file(&vision, "c.json", 300, 30);
        let newest = file(dir.path(), "d.json", 400, 40);
        cache.trim();
        assert!(!oldest.exists());
        assert!(!old_json.exists());
        assert!(newer.exists() && newest.exists());
        // Now 700 bytes: under the cap, nothing more goes.
        cache.trim();
        assert!(newer.exists() && newest.exists());
        // Over the cap again, mostly with vision files: the oldest of both go.
        let a = file(&vision, "e.json", 400, 50);
        let b = file(&vision, "f.json", 325, 60);
        cache.trim();
        assert!(!newer.exists() && !newest.exists());
        assert!(a.exists() && b.exists());
        // Temporary files of a write in progress are not entries.
        let tmp = file(&vision, ".entry-x.tmp", 5000, 1);
        cache.trim();
        assert!(tmp.exists());
    }

    #[test]
    fn the_cap_is_the_edge_of_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            cache: true,
            cache_dir: Some(dir.path().to_path_buf()),
            cache_max_bytes: 1000,
            ..Config::default()
        };
        let cache = Cache::with_default(&config, None).unwrap();
        let vision = dir.path().join("vision");
        // Exactly at the cap: nothing goes.
        let a = file(&vision, "a.json", 500, 10);
        let b = file(dir.path(), "b.json", 500, 20);
        cache.trim();
        assert!(a.exists() && b.exists());
        // One byte over: the oldest goes, down to 900 bytes.
        let c = file(&vision, "c.json", 1, 30);
        cache.trim();
        assert!(!a.exists() && b.exists() && c.exists());
    }

    #[test]
    fn cache_key_changes_with_the_declared_charset() {
        let config = Config::default();
        let key_of = |mime: Option<&str>| {
            let src = rezzer_detect::from_bytes_with_hints(
                "a.html",
                mime,
                b"<!doctype html><p>x".to_vec(),
                &config.limits,
            )
            .unwrap();
            key(&src, None, &config, None)
        };
        let keys = [
            key_of(None),
            key_of(Some("text/html;charset=utf-8")),
            key_of(Some("text/html;charset=shift_jis")),
        ];
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[1], keys[2]);
        assert_ne!(keys[0], keys[2]);
        assert_eq!(keys[1], key_of(Some("text/html;charset=utf-8")));
    }

    #[test]
    fn no_cache_dir_reads_without_cache() {
        let config = Config {
            cache: true,
            cache_dir: None,
            ..Config::default()
        };
        assert!(Cache::with_default(&config, None).is_none());
        // A config cache_dir still wins over a missing default.
        let dir = tempfile::tempdir().unwrap();
        let own = Config {
            cache_dir: Some(dir.path().to_path_buf()),
            ..config.clone()
        };
        assert_eq!(
            Cache::with_default(&own, None).map(|c| c.dir),
            Some(dir.path().to_path_buf())
        );

        // The pipeline is built here with no default, so the user's real cache is never used.
        let mut registry = crate::Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        let cache = Cache::with_default(&config, None);
        let pipeline = crate::Pipeline::with_cache(config, registry, cache);
        let input = dir.path().join("note.txt");
        std::fs::write(&input, "Muster GmbH\n").unwrap();
        let cwd = std::env::current_dir().unwrap();
        let before = json_files(&cwd);
        let out = pipeline.run_path(&input, &crate::Request::default());
        assert_eq!(
            out.completeness,
            Completeness::Complete,
            "{:?}",
            out.message
        );
        assert!(out.markdown_pages.concat().contains("Muster GmbH"));
        assert_eq!(json_files(dir.path()), Vec::<PathBuf>::new());
        assert_eq!(json_files(&cwd), before);
    }

    #[test]
    fn large_entries_are_written_in_big_chunks() {
        let mut document = Document::new(SourceInfo {
            path: None,
            name: "big.txt".into(),
            sha256: "0".repeat(64),
            size: 0,
            format: FormatId::Text,
            detection: Detection {
                confidence: Confidence::Likely,
                evidence: "test".into(),
            },
            modified: None,
            created: None,
            downloaded_from: None,
            file_tags: Vec::new(),
            encoding: None,
            reader: None,
        });
        for i in 0..50_000 {
            document.body.push(Block::Paragraph {
                inlines: vec![Inline::Text {
                    text: format!("paragraph {i}"),
                    emphasis: false,
                    strong: false,
                    strike: false,
                    mark: None,
                    no_label: false,
                }],
                role: None,
                anchor: None,
            });
        }
        let entry = EntryRef {
            completeness: Completeness::Complete,
            document: &document,
        };
        let mut counter = Counter::default();
        write_entry(&mut counter, &entry).unwrap();
        assert!(counter.bytes > 2_000_000, "{} bytes", counter.bytes);
        // Unbuffered, serde_json makes several write calls per paragraph (hundreds of
        // thousands here); buffered, it is about one call per 64 KiB.
        assert!(
            counter.calls <= counter.bytes / (32 * 1024) + 2,
            "{} write calls for {} bytes",
            counter.calls,
            counter.bytes
        );
    }
}
