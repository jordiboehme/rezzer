// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The journal `<run>/.rezzer/journal.jsonl`: one JSON object per line, one line per unit,
//! level or not-read entry, appended while the run works and compacted at its end.
//!
//! The journal holds no time stamp, so a compacted journal is byte-stable: the same entries
//! give the same bytes. A crash can leave a torn last line; [`load`] drops it and says so, and
//! the unit of that line is converted again.
//!
//! A [`Journal`] appends through a handle opened before [`compact`] replaces the file; open a
//! new one after a compaction.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use rezzer_limits::Clock;
use rezzer_model::FormatId;
use rezzer_pipeline::{Folder, WriteMode};
use serde::{Deserialize, Serialize};

use crate::error::ConvertError;

const JOURNAL_FILE: &str = "journal.jsonl";
/// The version of a journal line.
const ENTRY_VERSION: u32 = 1;

/// The journal is synced after this many lines. With [`JOURNAL_SYNC_EVERY`] it bounds the
/// lines a crash can lose (their units are converted again) against the cost of an fsync per
/// line, which for 100,000 units would be the larger part of the run.
pub const JOURNAL_SYNC_LINES: u64 = 64;
/// The journal is synced when this much time has passed since the last sync, so a slow run
/// loses at most about this much work (see [`JOURNAL_SYNC_LINES`]).
pub const JOURNAL_SYNC_EVERY: Duration = Duration::from_secs(1);

/// What a journal line is about. Not to be confused with `rezzer_pipeline::EntryKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalKind {
    /// A converted file or member.
    Unit,
    /// A folder or a container.
    Level,
    /// Something that was not read.
    NotRead,
}

/// An output file of a unit, relative to the output root (so mail outputs at `mail/<key>.md`
/// fit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub path: String,
    pub sha256: String,
}

/// One journal line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub v: u32,
    pub kind: JournalKind,
    pub address: String,
    pub parent: String,
    pub source: String,
    pub size: u64,
    /// `f:<size>:<mtime ns>` for a file, `z:<crc32>:<compressed>:<size>` for a member; empty
    /// for a level that is not a container.
    pub stamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// `<id>@<version>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<String>,
    pub settings: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<FormatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub losses: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completeness: Option<String>,
    pub outputs: Vec<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Entry {
    /// The version written into new entries.
    pub const VERSION: u32 = ENTRY_VERSION;
}

fn line_of(e: &Entry) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(e).map_err(io::Error::other)?;
    line.push(b'\n');
    Ok(line)
}

/// An open journal, appended to. The clock is read once per append.
#[derive(Debug)]
pub struct Journal {
    file: File,
    clock: Clock,
    start: Instant,
    /// The clock reading at the last sync (or at the start).
    last_sync: Duration,
    unsynced: u64,
    syncs: u64,
}

impl Journal {
    /// Opens `journal.jsonl` for appending, made when missing.
    pub fn open(state: &Folder, clock: Clock) -> io::Result<Journal> {
        Ok(Journal {
            file: state.open_append(JOURNAL_FILE)?,
            clock,
            start: Instant::now(),
            last_sync: Duration::ZERO,
            unsynced: 0,
            syncs: 0,
        })
    }

    /// Appends one line (one write call), then syncs when [`JOURNAL_SYNC_LINES`] lines are
    /// unsynced or [`JOURNAL_SYNC_EVERY`] has passed since the last sync.
    pub fn append(&mut self, e: &Entry) -> io::Result<()> {
        self.file.write_all(&line_of(e)?)?;
        self.unsynced += 1;
        let now = self.clock.since(self.start);
        if self.unsynced >= JOURNAL_SYNC_LINES
            || now.saturating_sub(self.last_sync) >= JOURNAL_SYNC_EVERY
        {
            self.sync(now)?;
        }
        Ok(())
    }

    /// A last sync of the file (always one, also with nothing unsynced). A journal that was
    /// just made is in its folder for good after the caller's `Folder::sync` of the state folder
    /// (which [`compact`] does).
    pub fn finish(&mut self) -> io::Result<()> {
        let now = self.last_sync;
        self.sync(now)
    }

    /// How many times the journal was synced.
    pub fn syncs(&self) -> u64 {
        self.syncs
    }

    fn sync(&mut self, now: Duration) -> io::Result<()> {
        self.file.sync_data()?;
        self.syncs += 1;
        self.unsynced = 0;
        self.last_sync = now;
        Ok(())
    }
}

/// The journal read back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    /// The last line per address.
    pub entries: BTreeMap<String, Entry>,
    /// The last line was cut (a crash while writing): it was dropped. [`compact`] before the
    /// next append, so no new line is glued to it.
    pub torn: bool,
}

fn parse(line: &str) -> Result<Entry, String> {
    let e: Entry = serde_json::from_str(line).map_err(|e| e.to_string())?;
    if e.v != ENTRY_VERSION {
        return Err(format!(
            "version {} is not known (this Rezzer reads version {ENTRY_VERSION})",
            e.v
        ));
    }
    Ok(e)
}

/// Reads the journal: the last line per address wins. An unparsable last line is dropped and
/// sets `torn`; so does a last line without its newline. An unparsable line elsewhere is
/// [`ConvertError::State`] naming the line.
pub fn load(state: &Folder) -> Result<Loaded, ConvertError> {
    let state_err = |what: String| ConvertError::State(format!("{JOURNAL_FILE}: {what}"));
    let file = match state.open_file(JOURNAL_FILE.as_ref()) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(Loaded::default()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Loaded::default()),
        Err(e) => return Err(state_err(e.to_string())),
    };
    let mut bytes = Vec::new();
    {
        let mut file = file;
        file.read_to_end(&mut bytes)
            .map_err(|e| state_err(e.to_string()))?;
    }
    let mut loaded = Loaded {
        torn: !bytes.is_empty() && bytes.last() != Some(&b'\n'),
        ..Loaded::default()
    };
    let lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    // The split gives an empty piece after a final newline.
    let count = if bytes.last() == Some(&b'\n') {
        lines.len() - 1
    } else {
        lines.len()
    };
    for (index, raw) in lines.into_iter().take(count).enumerate() {
        let last = index + 1 == count;
        let parsed = std::str::from_utf8(raw)
            .map_err(|e| e.to_string())
            .and_then(parse);
        match parsed {
            Ok(entry) => {
                loaded.entries.insert(entry.address.clone(), entry);
            }
            Err(_) if last => loaded.torn = true,
            Err(why) => return Err(state_err(format!("line {}: {why}", index + 1))),
        }
    }
    Ok(loaded)
}

/// Rewrites the journal sorted by address, one line per address, atomically, and syncs the
/// folder. The same entries give the same bytes whatever order they were appended in.
pub fn compact(state: &Folder, entries: &BTreeMap<String, Entry>) -> io::Result<()> {
    let mut bytes = Vec::new();
    for e in entries.values() {
        bytes.extend_from_slice(&line_of(e)?);
    }
    state.write_atomic(JOURNAL_FILE, &bytes, WriteMode::Replace, None)?;
    state.sync()
}

/// The output paths that `before` names and `after` no longer does, sorted. A path that any
/// entry of `after` still names stays (a shared output is removed only when nothing names it).
pub fn removals(before: &BTreeMap<String, Entry>, after: &BTreeMap<String, Entry>) -> Vec<String> {
    let kept: BTreeSet<&str> = after
        .values()
        .flat_map(|e| e.outputs.iter().map(|o| o.path.as_str()))
        .collect();
    let gone: BTreeSet<&str> = before
        .values()
        .flat_map(|e| e.outputs.iter().map(|o| o.path.as_str()))
        .filter(|p| !kept.contains(p))
        .collect();
    gone.into_iter().map(str::to_string).collect()
}
