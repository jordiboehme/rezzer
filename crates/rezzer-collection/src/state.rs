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

/// The run file in the state folder.
pub(crate) const RUN_FILE: &str = "run.json";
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

/// What the last run did, in counts; the mail counts are those of the run folder it left.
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
    /// Files under `mail/` or `attachment/` of the output root that this run would have moved
    /// but kept, because another run's journal still names them or another run is working
    /// (see the removal step). A run file written before this count reads it as 0.
    #[serde(default)]
    pub shared_kept: u64,
    /// The mails of the source in the run folder as the run leaves it: one per mail key, read
    /// from one copy (the lines of mail units without `same_as`). Forwarded mails inside a mail
    /// are not counted. A failed read line with mail facts counts: its facts come from the mail
    /// document, which is written. Counted from the journal, not from this run's reads, so a
    /// re-run and a fresh run of the same source give the same count. A run file written before
    /// this count reads it as 0.
    #[serde(default)]
    pub mails: u64,
    /// The attachment documents those mails name, at any depth, each once (`attachment/<key>`
    /// in the mail lines' parts). Counted as `mails` is.
    #[serde(default)]
    pub attachments: u64,
    /// The copies of those mails met beside the one read: each copy line (`same_as`) and each
    /// further copy folded into a mailbox's line. Counted as `mails` is.
    #[serde(default)]
    pub copies: u64,
}

/// What the source of a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Folder,
    Zip,
    /// An mbox file (built with the `mail` feature): one mailbox, the run's own level.
    Mbox,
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
    /// The most lines the run's journal may hold: the lines it held when the run loaded it,
    /// plus every line the run may still append (see the engine). Stored at the start of a run,
    /// after its walk and at its end, always before the lines it allows are appended, so
    /// navigation reads the journal up to it and never fewer lines than the run wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_lines: Option<u64>,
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
        // The temporary file goes to tmp/, so a crash leaves it where `open_tmp` cleans.
        let tmp = tmp_folder(state)?;
        state.write_atomic(RUN_FILE, &bytes, WriteMode::Replace, Some(&tmp))?;
        state.sync()
    }
}

/// Whether `state` (a `.rezzer/` folder) is Rezzer's: it holds `run.json`, or it is the state
/// folder of a first run that stopped before it stored `run.json`: only `lock` (a file) and at
/// most an empty `tmp/` folder, no journal. Anything else (another file, a `tmp/` with entries,
/// a link) is not counted as Rezzer's, so a source folder is never taken for a run folder by a
/// stray `.rezzer/` of its own.
pub(crate) fn is_run_state(state: &Folder) -> bool {
    use rezzer_pipeline::EntryKind;
    let Ok(entries) = state.entries() else {
        return false;
    };
    if entries
        .iter()
        .any(|(name, kind)| name == RUN_FILE && *kind == EntryKind::File)
    {
        return true;
    }
    let mut lock = false;
    for (name, kind) in &entries {
        match (name.to_str(), kind) {
            (Some(LOCK_FILE), EntryKind::File) => lock = true,
            (Some(TMP_DIR), EntryKind::Dir) => {
                let empty = state
                    .sub(TMP_DIR, false)
                    .and_then(|tmp| tmp.entries())
                    .is_ok_and(|e| e.is_empty());
                if !empty {
                    return false;
                }
            }
            _ => return false,
        }
    }
    lock
}

/// The `tmp/` folder of a state folder, made when missing: the temporary files of state
/// writes (run file, journal compaction) live there, so `open_tmp` removes their leftovers.
pub(crate) fn tmp_folder(state: &Folder) -> io::Result<Folder> {
    state.sub(TMP_DIR, true)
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
    file: File,
    state: PathBuf,
}

/// How many times [`RunLock::acquire`] tries the lock before it says `Locked`. Besides a run,
/// only the probe of another run's removal step ([`lock_held`]) holds a lock, and only for the
/// open, lock and close of one file (microseconds). A few tries make a run that starts in that
/// moment wait instead of fail; a start against a run that holds the lock is refused after the
/// waits below, 75 ms in all.
const LOCK_TRIES: u32 = 6;

/// The wait between two tries of [`RunLock::acquire`]. With [`LOCK_TRIES`] the waits add up to
/// 5 x 15 ms = 75 ms: far longer than a probe holds the lock, and under the 100 ms a refused
/// start may take before it says so (ruling of the mail plan, Task 16-2).
const LOCK_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(15);

impl Drop for RunLock {
    /// Lets go of the lock before the file is closed: Windows releases the lock of a closed
    /// file only "when resources allow", and the next run should not wait for that.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl RunLock {
    /// Takes the lock, or fails with [`ConvertError::Locked`] naming the run folder when
    /// another run (this process or another one) holds it after [`LOCK_TRIES`] tries,
    /// [`LOCK_RETRY_WAIT`] apart.
    pub fn acquire(state: &Folder) -> Result<RunLock, ConvertError> {
        Self::acquire_with(state, |_| std::thread::sleep(LOCK_RETRY_WAIT))
    }

    /// As [`RunLock::acquire`], calling `wait` with the number of the try that failed between
    /// two tries (a test counts the waits instead of timing them).
    fn acquire_with(state: &Folder, mut wait: impl FnMut(u32)) -> Result<RunLock, ConvertError> {
        let file = state
            .open_lock(LOCK_FILE)
            .map_err(|e| ConvertError::State(format!("{LOCK_FILE}: {e}")))?;
        let mut tried = 1;
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(RunLock {
                        file,
                        state: state.path().to_path_buf(),
                    });
                }
                Err(TryLockError::WouldBlock) if tried < LOCK_TRIES => {
                    wait(tried);
                    tried += 1;
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(ConvertError::Locked {
                        run: state
                            .path()
                            .parent()
                            .map_or_else(|| state.path().to_path_buf(), PathBuf::from),
                    });
                }
                Err(TryLockError::Error(e)) => {
                    return Err(ConvertError::State(format!(
                        "{LOCK_FILE}: {e}; the file system of the output folder may not support \
                         locks, and without locks two runs (or two hosts) are not kept apart"
                    )));
                }
            }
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

/// Whether a run holds the lock of the state folder `state` now: the only sign that a run is
/// working there (its `run.json` says `running` also after a crash). `false` when there is no
/// lock file. The probe takes the lock for a moment when it is free, so a run that starts in that
/// moment waits (see [`LOCK_TRIES`]). The probe takes the lock shared, so two probes of one
/// free folder do not see each other as a run. A lock that is no regular file cannot be told:
/// an error.
pub(crate) fn lock_held(state: &Folder) -> io::Result<bool> {
    let file = match state.open_file(LOCK_FILE.as_ref()) {
        Ok(Some(file)) => file,
        Ok(None) => return Err(io::Error::other("the lock is not a regular file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock_shared() {
        // Let go at once: Windows releases a lock on close only "when resources allow".
        Ok(()) => {
            let _ = file.unlock();
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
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

/// The `Limits` fields in the fingerprint: each can change what a read writes (a file or
/// member too large is not read, a deeper or slower read is cut, a bigger part size splits
/// differently). `max_time` is in, because a read cut by time is partial. `max_memory_bytes` is
/// in, because the PDF reader sizes its budgets from it, so a raise can turn a cut or refused
/// read into a full one. `part_size` is in the list but not in the `limits=` JSON: the resolved
/// `part_size=` line carries it (request value, else the config's). The five container and walk
/// limits are in: a cut walk or a refused container changes the units and not-read lines a run
/// writes. `max_markup_bytes` is in too: a page over it is not parsed and the read says so.
pub const FINGERPRINT_LIMITS: [&str; 15] = [
    "max_file_bytes",
    "max_unpacked_bytes",
    "max_ratio",
    "max_depth",
    "max_time",
    "max_memory_bytes",
    "part_size",
    "max_elements",
    "max_text_bytes",
    "max_container_bytes",
    "max_container_entries",
    "max_walk_depth",
    "max_container_depth",
    "max_nested_container_bytes",
    "max_markup_bytes",
];

/// The `Limits` fields left out: `max_inline_bytes` only bounds a `data:` URI over MCP (a
/// folder has files by path) and `page_tokens` only bounds the pages of a navigation answer.
/// Neither changes a file a run writes, so changing them must not convert every unit again. A new `Limits` field must be
/// put in one of the two lists (a test fails until it is).
pub const FINGERPRINT_SKIPPED_LIMITS: [&str; 2] = ["max_inline_bytes", "page_tokens"];

/// The fingerprint of everything in the settings that changes the output: the SHA-256 (lower
/// case hex) of `rezzer/<VERSION>` and one `key=value` line each for the resolved part
/// size, table style, notes, sections, math, sheets, output kind, the disabled enrich passes
/// (`enrich`, known names sorted), whether a password is given (`password=yes|no`, never
/// the password), `geometry`, and `limits`: the JSON of the [`FINGERPRINT_LIMITS`] fields
/// (keys sorted). When the normalized account addresses ([`Pipeline::account_addresses`]) are
/// not empty, a last line `account_addresses=` follows, the addresses joined with a comma (a
/// comma or backslash in one gets a backslash); with none the input has no such line, so
/// every fingerprint from before keeps its bytes. `BUILD_ID` is not an input, so a dev build does not convert everything
/// again. Sections are listed in output order (`all` when none are asked for); sheet names
/// are joined with a comma, and a comma or backslash in a name gets a backslash. A
/// serialisation failure is an error, never an empty value.
pub fn settings_fingerprint(pipeline: &Pipeline, req: &Request) -> Result<String, ConvertError> {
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
    let mut enrich: Vec<&str> = rezzer_enrich::passes()
        .iter()
        .map(|p| p.name())
        .filter(|name| config.enrich.disabled.iter().any(|d| d == name))
        .collect();
    enrich.sort_unstable();
    let password = if req.password.is_some() { "yes" } else { "no" };
    let mut limits = serde_json::to_value(&config.limits)
        .map_err(|e| ConvertError::State(format!("the limits cannot be serialised: {e}")))?;
    if let Some(map) = limits.as_object_mut() {
        for skipped in FINGERPRINT_SKIPPED_LIMITS {
            map.remove(skipped);
        }
        // Carried by the resolved `part_size=` line, so a request value equal to the config's
        // gives the same fingerprint as none.
        map.remove("part_size");
    }
    // The keys come out sorted because the workspace's serde_json has no `preserve_order`
    // feature (a Value object is a BTreeMap); a test pins the order, so turning it on is noticed.
    let limits = serde_json::to_string(&limits)
        .map_err(|e| ConvertError::State(format!("the limits cannot be serialised: {e}")))?;
    let addresses = pipeline
        .account_addresses(req)
        .iter()
        .map(|a| a.replace('\\', "\\\\").replace(',', "\\,"))
        .collect::<Vec<_>>()
        .join(",");
    let mut input = format!(
        "rezzer/{VERSION}\npart_size={part_size}\ntable_style={}\nnotes={}\nsections={sections}\n\
         math={}\nsheets={sheets}\noutput={output}\nenrich={}\npassword={password}\n\
         geometry={}\nlimits={limits}\n",
        table_style.name(),
        notes.name(),
        req.math,
        enrich.join(","),
        req.geometry,
    );
    if !addresses.is_empty() {
        input.push_str(&format!("account_addresses={addresses}\n"));
    }
    let digest = Sha256::digest(input.as_bytes());
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> (tempfile::TempDir, Folder) {
        let dir = tempfile::tempdir().unwrap();
        let root = Folder::create(dir.path()).unwrap();
        let state = root.sub(STATE_DIR, true).unwrap();
        (dir, state)
    }

    /// Two probes of one free run folder at the same time do not see each other as a run:
    /// a probe takes the lock shared. A run that holds it is still seen.
    #[test]
    fn a_probe_does_not_see_another_probe_as_a_run() {
        let (_dir, state) = state();
        assert!(!lock_held(&state).unwrap(), "no lock file: not held");
        drop(RunLock::acquire(&state).unwrap());
        // Another probe in progress: the lock file held shared.
        let other = state.open_file(LOCK_FILE.as_ref()).unwrap().unwrap();
        other.try_lock_shared().unwrap();
        assert!(!lock_held(&state).unwrap());
        drop(other);
        let run = RunLock::acquire(&state).unwrap();
        assert!(lock_held(&state).unwrap());
        drop(run);
        assert!(!lock_held(&state).unwrap());
    }

    /// A lock another thread holds for a moment (as another run's probe holds it) is waited
    /// for: the holder lets go when the acquirer's first try has failed, and the next try takes
    /// it. Driven by the events, not by time.
    #[test]
    fn a_lock_held_for_a_moment_is_waited_for() {
        let (_dir, state) = state();
        let path = state.path().to_path_buf();
        let (taken_tx, taken_rx) = std::sync::mpsc::channel();
        let (failed_tx, failed_rx) = std::sync::mpsc::channel::<()>();
        let (released_tx, released_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let state = Folder::open(&path).unwrap().unwrap();
            let lock = RunLock::acquire(&state).unwrap();
            taken_tx.send(()).unwrap();
            failed_rx.recv().unwrap();
            drop(lock);
            released_tx.send(()).unwrap();
        });
        taken_rx.recv().unwrap();
        let mut failed = Vec::new();
        let got = RunLock::acquire_with(&state, |tried| {
            failed.push(tried);
            if tried == 1 {
                failed_tx.send(()).unwrap();
                released_rx.recv().unwrap();
            }
        });
        holder.join().unwrap();
        assert!(got.is_ok(), "{:?}", got.err());
        assert_eq!(failed, [1]);
    }

    /// The retries of `acquire` wait for a holder that lets go between two tries, and give up
    /// after the last one. The waits are counted, not timed.
    #[test]
    fn acquire_retries_a_bounded_number_of_times() {
        let (_dir, state) = state();
        let held = std::cell::RefCell::new(Some(RunLock::acquire(&state).unwrap()));
        let mut waits = 0;
        let got = RunLock::acquire_with(&state, |_| {
            waits += 1;
            if waits == 2 {
                held.borrow_mut().take();
            }
        });
        assert!(got.is_ok());
        assert_eq!(waits, 2);
        drop(got);
        let _held = RunLock::acquire(&state).unwrap();
        let mut waits = 0;
        let got = RunLock::acquire_with(&state, |_| waits += 1);
        assert!(matches!(got, Err(ConvertError::Locked { .. })));
        assert_eq!(waits, LOCK_TRIES - 1);
    }
}
