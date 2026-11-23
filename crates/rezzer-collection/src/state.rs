// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The run state in `<run>/.rezzer/`: the run file, the lock, the temporary folder and the
//! settings fingerprint.
//!
//! The folder holds `run.json`, `journal.jsonl` (see the journal module), `lock`, `tmp/` for
//! files being written and `removed/` for outputs that a re-run moved away. It is a
//! dot-folder so that Crystalline's importer skips it.

use std::fs::{File, TryLockError};
use std::io;
use std::path::PathBuf;

use rezzer_pipeline::{Folder, OutputKind, OutputSection, Pipeline, Request, VERSION, WriteMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::ConvertError;

/// The name of the state folder inside a run folder.
pub const STATE_DIR: &str = ".rezzer";

const RUN_FILE: &str = "run.json";
const LOCK_FILE: &str = "lock";
const TMP_DIR: &str = "tmp";
/// The version of the run file format.
const RUN_FILE_VERSION: u32 = 1;
/// How deep `tmp/` is emptied. A run writes a unit folder and its assets folder there, so a
/// few levels are real; more is not Rezzer's doing and is reported instead of followed.
const TMP_DEPTH_MAX: usize = 16;

/// How a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// A run is working, or died while working.
    Running,
    /// The run finished.
    Done,
    /// The run was stopped and can be resumed.
    Stopped,
    /// The run could not go on.
    Failed,
}

/// What the last run did, in counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub units: u64,
    pub read: u64,
    pub unchanged: u64,
    pub removed: u64,
    pub not_read: u64,
    pub partial: u64,
    pub failed: u64,
    pub seconds: u64,
}

/// What the source of a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Folder,
    Zip,
}

/// The run file `run.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFile {
    pub v: u32,
    pub source: String,
    pub source_kind: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// The settings fingerprint of the run, see [`settings_fingerprint`].
    pub settings: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Summary>,
}

impl RunFile {
    /// The version written into new run files.
    pub const VERSION: u32 = RUN_FILE_VERSION;

    /// Reads `run.json`; `None` when there is none yet.
    pub fn load(state: &Folder) -> Result<Option<RunFile>, ConvertError> {
        let state_err = |what: String| ConvertError::State(format!("{RUN_FILE}: {what}"));
        let file = match state.open_file(RUN_FILE.as_ref()) {
            Ok(Some(file)) => file,
            Ok(None) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(state_err(e.to_string())),
        };
        let bytes = read_all(file).map_err(|e| state_err(e.to_string()))?;
        let run: RunFile = serde_json::from_slice(&bytes).map_err(|e| state_err(e.to_string()))?;
        if run.v != RUN_FILE_VERSION {
            return Err(state_err(format!(
                "version {} is not known (this Rezzer reads version {RUN_FILE_VERSION})",
                run.v
            )));
        }
        Ok(Some(run))
    }

    /// Writes `run.json` atomically (replacing the old one) and syncs the state folder.
    pub fn store(&self, state: &Folder) -> io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        bytes.push(b'\n');
        state.write_atomic(RUN_FILE, &bytes, WriteMode::Replace, None)?;
        state.sync()
    }
}

fn read_all(mut file: File) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The exclusive lock of a run folder, held until it is dropped (or the process dies, which
/// the system turns into a release). It is an advisory lock on `.rezzer/lock`.
#[derive(Debug)]
pub struct RunLock {
    _file: File,
    state: PathBuf,
}

impl RunLock {
    /// Takes the lock, or fails with [`ConvertError::Locked`] naming the run folder when
    /// another run (this process or another one) holds it.
    pub fn acquire(state: &Folder) -> Result<RunLock, ConvertError> {
        let file = state
            .open_append(LOCK_FILE)
            .map_err(|e| ConvertError::State(format!("{LOCK_FILE}: {e}")))?;
        match file.try_lock() {
            Ok(()) => Ok(RunLock {
                _file: file,
                state: state.path().to_path_buf(),
            }),
            Err(TryLockError::WouldBlock) => Err(ConvertError::Locked {
                run: state
                    .path()
                    .parent()
                    .map_or_else(|| state.path().to_path_buf(), PathBuf::from),
            }),
            Err(TryLockError::Error(e)) => Err(ConvertError::State(format!("{LOCK_FILE}: {e}"))),
        }
    }

    /// Opens a run for work: empties `tmp/` of what a crashed run left (files and folders,
    /// symlinks removed as links) and returns the empty folder. Work starts only after this
    /// returns. Needing the lock makes sure nobody else is writing there, and nothing outside
    /// `tmp/` is ever removed. `state` must be the folder this lock was taken on.
    pub fn open_tmp(&self, state: &Folder) -> Result<Folder, ConvertError> {
        if state.path() != self.state {
            return Err(ConvertError::State(format!(
                "{TMP_DIR}: the lock is for {} and not for {}",
                self.state.display(),
                state.path().display()
            )));
        }
        let tmp = state
            .sub(TMP_DIR, true)
            .map_err(|e| ConvertError::State(format!("{TMP_DIR}: {e}")))?;
        empty(&tmp, 0).map_err(|e| ConvertError::State(format!("{TMP_DIR}: {e}")))?;
        tmp.sync()
            .map_err(|e| ConvertError::State(format!("{TMP_DIR}: {e}")))?;
        Ok(tmp)
    }
}

/// Removes everything inside `folder`, bottom up, never following a symlink.
fn empty(folder: &Folder, depth: usize) -> io::Result<()> {
    use rezzer_pipeline::EntryKind;
    for (name, kind) in folder.entries()? {
        if kind == EntryKind::Dir {
            if depth >= TMP_DEPTH_MAX {
                return Err(io::Error::other(format!(
                    "folders nest deeper than {TMP_DEPTH_MAX} levels"
                )));
            }
            let Some(sub) = name.to_str() else {
                return Err(io::Error::other("a folder name that is not UTF-8"));
            };
            let child = folder.sub(sub, false)?;
            empty(&child, depth + 1)?;
            folder.remove_dir(sub)?;
        } else {
            folder.remove_file(&name)?;
        }
    }
    Ok(())
}

/// The fingerprint of everything in the settings that changes the output: the SHA-256 (lower
/// case hex) of `rezzer/<VERSION>` and one `key=value` line each for the resolved part
/// size, table style, notes, sections, math, sheets and output kind, and the serialized
/// limits. `BUILD_ID` is not an input, so a dev build does not convert everything again.
/// Sections are listed in output order (`all` when none are asked for); sheet names are
/// joined with a comma, and a comma or backslash in a name gets a backslash.
pub fn settings_fingerprint(pipeline: &Pipeline, req: &Request) -> String {
    let config = pipeline.config();
    let part_size = req.part_size.unwrap_or(config.limits.part_size);
    let table_style = req.table_style.unwrap_or(config.read.table_style);
    let notes = req.notes.unwrap_or(config.read.notes);
    let sections = match &req.sections {
        None => "all".to_string(),
        Some(wanted) => OutputSection::ALL
            .into_iter()
            .filter(|s| wanted.contains(s))
            .map(OutputSection::name)
            .collect::<Vec<_>>()
            .join(","),
    };
    let sheets = req
        .sheets
        .iter()
        .map(|s| s.replace('\\', "\\\\").replace(',', "\\,"))
        .collect::<Vec<_>>()
        .join(",");
    let output = match req.output {
        OutputKind::Markdown => "markdown",
        OutputKind::Json => "json",
    };
    let limits = serde_json::to_string(&config.limits).unwrap_or_default();
    let input = format!(
        "rezzer/{VERSION}\npart_size={part_size}\ntable_style={}\nnotes={}\nsections={sections}\n\
         math={}\nsheets={sheets}\noutput={output}\nlimits={limits}\n",
        table_style.name(),
        notes.name(),
        req.math,
    );
    let digest = Sha256::digest(input.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
