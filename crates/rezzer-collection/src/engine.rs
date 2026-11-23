// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The convert engine: plan the run folder, walk the source, diff the walk against the
//! journal, read what changed and journal every unit, level and not-read entry.
//!
//! A re-run and a resume are the same: a unit whose journal line matches its walk stamp, the
//! settings fingerprint and the current reader is not opened again; every other unit is read.
//!
//! Journal keys: units and levels use their output address. A not-read line of the walk uses
//! `<level address>//<entry name>` (an empty name for a loss of the level's rest), so it never
//! takes the key of a level or unit: an output address has no empty segment. A not-read line
//! of a unit that changed after the walk uses the unit's address, because it replaces what
//! the journal said about that unit.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rezzer_limits::Clock;
use rezzer_model::{Completeness, FormatId, Registry};
use rezzer_pipeline::{
    EntryKind, Folder, Pipeline, Request, file_meta, folder_stem, is_plain_component, parts_folder,
};
use rezzer_render::{Link, UnitMeta};
use sha2::{Digest, Sha256};

use crate::error::ConvertError;
use crate::journal::{Entry, Journal, JournalKind, Output, compact, load, rewrite};
use crate::names::{
    RESERVED_AT_OUTPUT_ROOT, Sibling, SiblingKind, keys, plan_names, settle_run_leaf,
};
use crate::progress::ProgressCell;
use crate::state::{
    RunFile, RunLock, RunStatus, STATE_DIR, SourceKind, Summary, is_run_state, settings_fingerprint,
};
use crate::walk::{At, UnitItem, WalkOptions, file_stamp, walk_folder};

/// The overview of a level, the target of a unit's `member_of` relation (written in Task 8).
const OVERVIEW_FILE: &str = "_overview.md";

/// Output folder names that are refused (Q14): the import of an output folder strips a leading
/// permalink segment equal to one of these, and the mail design keeps them for its own runs.
const REFUSED_OUTPUT_NAMES: [&str; 2] = ["mail", "attachment"];

/// What a run converts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertSource {
    /// A folder on disk (a ZIP archive from Task 9b).
    Path(PathBuf),
    /// A ZIP archive sent inline (Q12), with its name. Until Task 9b it gives
    /// [`ConvertError::NotAContainer`].
    Bytes {
        /// The archive's name, as the sender gave it.
        name: String,
        /// The archive's bytes.
        bytes: Vec<u8>,
    },
}

/// A test hook that is given a unit address or an event.
#[doc(hidden)]
pub type Hook = Arc<dyn Fn(&str) + Send + Sync>;

/// Hooks for tests. Not a stable interface.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct TestHooks {
    /// Called with a unit's address right before its file is opened.
    pub before_read: Option<Hook>,
    /// The largest archive member read into memory (Task 9b).
    pub member_in_memory_max: Option<u64>,
    /// Called with `sync <folder path>` after each folder sync of a unit's outputs and
    /// `append <address>` after each journal line of a unit, so a test sees their order.
    pub events: Option<Hook>,
    /// Called with the planned run leaf after the plan and before the lock, so a test can
    /// change the output in between.
    pub after_plan: Option<Hook>,
    /// Called with the leaf after a moved run folder's lock was released and before the
    /// attempt's empty run folder is removed, so a test can try to take that lock.
    pub after_unlock: Option<Hook>,
    /// Called with a unit's address inside the guarded read, right after `run_into` returned,
    /// so a test can make a read panic after it placed its files.
    pub after_run_into: Option<Hook>,
}

/// The options of one run.
pub struct ConvertOptions {
    /// What to convert.
    pub source: ConvertSource,
    /// The output root; the run folder is made in it.
    pub output: PathBuf,
    /// How to read. `cancel` stops the run; `output_dir` is ignored.
    pub request: Request,
    /// How many units are read at once. Read but not used yet: units run one at a time on the
    /// calling thread (Task 6b adds the pool).
    pub workers: usize,
    /// Walk entries whose name starts with `.` too.
    pub include_hidden: bool,
    /// Where the run reports how far it is.
    pub progress: Arc<ProgressCell>,
    /// Hooks for tests.
    #[doc(hidden)]
    pub hooks: TestHooks,
}

/// What a run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The run folder.
    pub run_dir: PathBuf,
    /// The run's address (the run folder's leaf).
    pub address: String,
    /// The counts of this run.
    pub summary: Summary,
    /// How the run ended.
    pub status: RunStatus,
}

/// What [`plan`] finds without writing anything.
struct Plan {
    /// The canonical source folder.
    source: PathBuf,
    /// The source folder's name.
    name: OsString,
    /// The leaf [`plan_names`] gives, before it is settled next to the output's entries.
    planned: String,
    /// The run folder's leaf, which is the run's address.
    leaf: String,
}

/// Plans a run without writing anything: checks the source and the output folder's own name
/// and plans the run folder's leaf next to the folders already in the output. Returns the run
/// address (the run leaf). [`convert`] makes the same plan.
pub fn plan_run(source: &ConvertSource, output: &Path) -> Result<String, ConvertError> {
    Ok(plan(source, output)?.leaf)
}

fn plan(source: &ConvertSource, output: &Path) -> Result<Plan, ConvertError> {
    let given = match source {
        // A ZIP sent inline is read from Task 9b on.
        ConvertSource::Bytes { name, .. } => {
            return Err(ConvertError::NotAContainer(PathBuf::from(name)));
        }
        ConvertSource::Path(path) => path,
    };
    let canonical = std::fs::canonicalize(given)
        .map(rezzer_pipeline::strip_verbatim)
        .map_err(|e| ConvertError::Source(format!("cannot open {}: {e}", given.display())))?;
    let meta = std::fs::metadata(&canonical)
        .map_err(|e| ConvertError::Source(format!("cannot open {}: {e}", given.display())))?;
    if meta.is_file() {
        if is_zip(&canonical) {
            return Err(ConvertError::Source(format!(
                "{} is a ZIP archive; converting an archive is not supported yet",
                given.display()
            )));
        }
        return Err(ConvertError::NotAContainer(given.clone()));
    }
    if !meta.is_dir() {
        return Err(ConvertError::Source(format!(
            "{} is not a folder",
            given.display()
        )));
    }
    check_output_name(output)?;
    let Some(name) = canonical.file_name().map(OsStr::to_os_string) else {
        return Err(ConvertError::Source(format!(
            "{} has no name to give its run folder; convert a folder inside it",
            given.display()
        )));
    };
    let sibling = Sibling {
        name: name.clone(),
        kind: SiblingKind::Level,
    };
    let planned = plan_names(&[sibling], RESERVED_AT_OUTPUT_ROOT)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?
        .remove(0);
    let existing: Vec<OsString> = match Folder::open(output) {
        Ok(Some(root)) => root
            .entries()
            .map_err(|e| ConvertError::Write(format!("cannot list {}: {e}", output.display())))?
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        Ok(None) => Vec::new(),
        Err(e) => {
            return Err(ConvertError::Write(format!(
                "cannot open {}: {e}",
                output.display()
            )));
        }
    };
    let leaf = settle_run_leaf(planned.clone(), &name, &existing)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?;
    check_run_folder(&canonical, output, &leaf)?;
    Ok(Plan {
        source: canonical,
        name,
        planned,
        leaf,
    })
}

/// Refuses a run folder that is the source itself (`rezzer convert docs -o .`) or a folder of
/// the source that is not a run folder yet (`rezzer convert . -o .` with a source folder named
/// like the run leaf): Rezzer never writes into its source. A run folder inside the source that
/// Rezzer made (its `.rezzer/` is Rezzer's, see [`is_run_state`]; also a first run that stopped
/// before it stored `run.json`) is fine, the walk skips it. [`convert`] checks the first
/// case again by identity, after the folder is open.
fn check_run_folder(source: &Path, output: &Path, leaf: &str) -> Result<(), ConvertError> {
    let Ok(run) = std::fs::canonicalize(output.join(leaf)).map(rezzer_pipeline::strip_verbatim)
    else {
        return Ok(());
    };
    if run == source {
        return Err(same_as_source(&run));
    }
    let ours = || {
        Folder::open(&run)
            .ok()
            .flatten()
            .and_then(|folder| folder.sub(STATE_DIR, false).ok())
            .is_some_and(|state| is_run_state(&state))
    };
    if run.starts_with(source) && !ours() {
        return Err(ConvertError::OutputName(format!(
            "the run folder {} is a folder of the source {}; Rezzer does not write into its \
             source, give another output folder",
            run.display(),
            source.display()
        )));
    }
    Ok(())
}

fn same_as_source(run: &Path) -> ConvertError {
    ConvertError::OutputName(format!(
        "the run folder {} would be the source folder itself; Rezzer does not write into its \
         source, give an output folder outside it",
        run.display()
    ))
}

/// Whether the file starts like a ZIP archive (a local header or an empty archive's end
/// record).
fn is_zip(path: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && (head == *b"PK\x03\x04" || head == *b"PK\x05\x06")
}

/// Refuses an output folder named `mail` or `attachment` in any case or form (Q14).
fn check_output_name(output: &Path) -> Result<(), ConvertError> {
    let name = std::fs::canonicalize(output)
        .ok()
        .and_then(|c| c.file_name().map(OsStr::to_os_string))
        .or_else(|| {
            std::path::absolute(output)
                .ok()
                .and_then(|a| a.file_name().map(OsStr::to_os_string))
        });
    let Some(name) = name else {
        return Ok(());
    };
    let text = name.to_string_lossy();
    if keys(&text)
        .iter()
        .any(|k| REFUSED_OUTPUT_NAMES.contains(&k.as_str()))
    {
        return Err(ConvertError::OutputName(format!(
            "the output folder {} cannot be named {text}: mail and attachment are kept for mail \
             and its attachments; give another output folder",
            output.display()
        )));
    }
    Ok(())
}

/// `<id>@<version>` of the reader `registry` has for `format`.
fn reader_of(registry: &Registry, format: FormatId) -> Option<String> {
    registry
        .for_format(format)
        .map(|r| format!("{}@{}", r.id(), r.version()))
}

/// Whether the journal's line for `item` still holds: the same stamp and settings, the same
/// reader for its format, and a read that no time stop cut.
fn unchanged(entry: Option<&Entry>, item: &UnitItem, settings: &str, registry: &Registry) -> bool {
    let Some(e) = entry else {
        return false;
    };
    e.kind == JournalKind::Unit
        && e.stamp == item.stamp
        && e.settings == settings
        && !e.time_cut
        && e.format.and_then(|f| reader_of(registry, f)) == e.reader
}

fn completeness_name(c: Completeness) -> &'static str {
    match c {
        Completeness::Complete => "complete",
        Completeness::Partial => "partial",
        Completeness::Failed => "failed",
    }
}

/// A plain reason for an I/O error, without the operating system's number.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::NotFound => "gone".to_string(),
        kind => format!("could not be read ({kind})"),
    }
}

/// The run while it works: the handles, the journal and the counts.
struct Run<'a> {
    pipeline: &'a Pipeline,
    opts: &'a ConvertOptions,
    request: Request,
    settings: String,
    source: PathBuf,
    src_root: Folder,
    out_root: Folder,
    leaf: String,
    tmp: Folder,
    journal: Option<Journal>,
    entries: BTreeMap<String, Entry>,
    /// Level folders opened or made in this run, by address; the parent of each one made was
    /// synced.
    made: BTreeSet<String>,
    titles: BTreeMap<String, String>,
    summary: Summary,
    /// The folder the walk leaves out (device, inode): the output root, or the run folder
    /// when the output root is the source root.
    skip: Option<(u64, u64)>,
}

/// What became of one unit.
enum Outcome {
    /// Journalled: read (any completeness) or not read.
    Journalled,
    /// Stopped by a cancel: not journalled, read again on resume.
    Cancelled,
}

/// How often the run folder is planned before the run gives up: the plan is made before the
/// lock, so another run may make a clashing folder in between. One retry settles a race of two
/// first runs; a second change means the output keeps changing, and the run says so.
const PLAN_ATTEMPTS: usize = 2;

/// A run folder that is open and locked.
struct Locked {
    plan: Plan,
    src_root: Folder,
    out_root: Folder,
    run_path: PathBuf,
    state: Folder,
    state_path: PathBuf,
    lock: RunLock,
    skip: Option<(u64, u64)>,
}

/// What [`lock_run`] gives.
enum Start {
    /// The run folder is locked and its leaf still holds.
    Locked(Box<Locked>),
    /// The leaf changed between planning and locking: from, to.
    Moved(String, String),
}

fn write_error(path: &Path, e: io::Error) -> ConvertError {
    ConvertError::Write(format!("cannot write {}: {e}", path.display()))
}

/// Plans the run, opens or makes the output root and the run folder, takes the lock and checks
/// that the leaf still holds next to the output's entries (rule: two runs never share a
/// permalink). On a changed leaf, what this attempt made (an empty run folder, its `.rezzer/`
/// and lock) is removed again.
fn lock_run(opts: &ConvertOptions) -> Result<Start, ConvertError> {
    let plan = plan(&opts.source, &opts.output)?;
    let src_root = Folder::open(&plan.source)
        .map_err(|e| ConvertError::Source(format!("cannot open {}: {e}", plan.source.display())))?
        .ok_or_else(|| ConvertError::Source(format!("{} is gone", plan.source.display())))?;
    if let Some(hook) = &opts.hooks.after_plan {
        hook(&plan.leaf);
    }
    let out_root = match Folder::open(&opts.output) {
        Ok(Some(root)) => root,
        Ok(None) => Folder::create(&opts.output).map_err(|e| write_error(&opts.output, e))?,
        Err(e) => return Err(write_error(&opts.output, e)),
    };
    let run_path = out_root.path().join(&plan.leaf);
    let (run, run_made) = sub_made(&out_root, &plan.leaf).map_err(|e| write_error(&run_path, e))?;
    if run_made {
        out_root.sync().map_err(|e| write_error(&opts.output, e))?;
    }
    // The path check of the plan cannot see a folder moved since; the identity can.
    let src_id = src_root.self_meta().ok().map(|m| (m.dev, m.ino));
    let run_id = run.self_meta().ok().map(|m| (m.dev, m.ino));
    if run_id.is_some_and(|id| id.1 != 0) && run_id == src_id {
        return Err(same_as_source(&run_path));
    }
    // The walk leaves the output root out; when the output root is the source root, only the
    // run folder in it.
    let out_id = out_root.self_meta().ok().map(|m| (m.dev, m.ino));
    let skip = if out_id.is_some_and(|id| id.1 != 0) && out_id == src_id {
        run_id
    } else {
        out_id
    };
    let state_path = run.path().join(STATE_DIR);
    let (state, state_made) = sub_made(&run, STATE_DIR).map_err(|e| write_error(&state_path, e))?;
    if state_made {
        run.sync().map_err(|e| write_error(&run_path, e))?;
    }
    let lock = RunLock::acquire(&state)?;
    let existing: Vec<OsString> = out_root
        .entries()
        .map_err(|e| write_error(&opts.output, e))?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let now = settle_run_leaf(plan.planned.clone(), &plan.name, &existing)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?;
    if now != plan.leaf {
        // Only what this attempt made, and only when empty again: never another run's files.
        // On Unix the lock file and `.rezzer/` go while the lock is still held, so no other run
        // can take this lock in between and then lose its lock file. Windows cannot remove an
        // open file: there the lock file stays, and the next run counts the folder as an
        // unfinished run folder of Rezzer's (see `is_run_state`).
        #[cfg(not(unix))]
        let _ = state_made;
        #[cfg(unix)]
        if state_made {
            let _ = state.remove_file(OsStr::new("lock"));
            let _ = run.remove_dir(STATE_DIR);
        }
        drop(state);
        drop(lock);
        if let Some(hook) = &opts.hooks.after_unlock {
            hook(&plan.leaf);
        }
        drop(run);
        if run_made {
            let _ = out_root.remove_dir(&plan.leaf);
        }
        return Ok(Start::Moved(plan.leaf, now));
    }
    Ok(Start::Locked(Box::new(Locked {
        plan,
        src_root,
        out_root,
        run_path,
        state,
        state_path,
        lock,
        skip,
    })))
}

/// Stores the run file as stopped with `err` as its message (the lock is still held), and
/// gives `err` back: a run that fails after it said `running` never stays `running`.
fn stopped(state: &Folder, run_file: &mut RunFile, err: ConvertError) -> ConvertError {
    run_file.status = RunStatus::Stopped;
    run_file.message = Some(err.to_string());
    // The error at hand is the one to report; a run file that cannot be stored either is
    // read as a crashed run.
    let _ = run_file.store(state);
    err
}

/// Converts a folder into `opts.output/<run leaf>/`, unit by unit, with a journal. See the
/// module docs.
pub fn convert(pipeline: &Pipeline, opts: &ConvertOptions) -> Result<RunReport, ConvertError> {
    let started = Instant::now();
    opts.progress.update(|p| {
        p.phase = "plan".to_string();
        p.done = 0;
        p.total = None;
    });
    let mut request = opts.request.clone();
    request.output_dir = None;
    let settings = settings_fingerprint(pipeline, &request)?;
    let mut moved = Vec::new();
    let locked = loop {
        match lock_run(opts)? {
            Start::Locked(locked) => break *locked,
            Start::Moved(from, to) => {
                moved.push(format!("{from} to {to}"));
                if moved.len() == PLAN_ATTEMPTS {
                    return Err(ConvertError::OutputName(format!(
                        "the run folder in {} changed while the run was planned ({}); another \
                         run is making folders there, run again when it is done",
                        opts.output.display(),
                        moved.join(", then ")
                    )));
                }
            }
        }
    };
    let Locked {
        plan,
        src_root,
        out_root,
        run_path,
        state,
        state_path,
        lock,
        skip,
    } = locked;
    let source_text = plan.source.to_string_lossy().into_owned();
    // Checked before anything is written into the run folder.
    let previous = RunFile::load(&state)?;
    if let Some(prev) = &previous
        && prev.source != source_text
    {
        return Err(ConvertError::OtherSource {
            run: run_path,
            theirs: prev.source.clone(),
        });
    }
    let tmp = lock.open_tmp(&state)?;
    let mut run_file = RunFile {
        v: RunFile::VERSION,
        source: source_text,
        source_kind: SourceKind::Folder,
        source_sha256: None,
        settings: settings.clone(),
        status: RunStatus::Running,
        message: None,
        last: previous.and_then(|p| p.last),
    };
    run_file
        .store(&state)
        .map_err(|e| write_error(&state_path, e))?;
    // From here on every failure stores the run file as stopped before the lock goes.
    let loaded = match load(&state) {
        Ok(loaded) => loaded,
        Err(e) => return Err(stopped(&state, &mut run_file, e)),
    };
    if loaded.torn
        && let Err(e) = rewrite(&state, &loaded.entries)
    {
        // A new line must not be glued to the torn one.
        return Err(stopped(&state, &mut run_file, write_error(&state_path, e)));
    }
    let journal = match Journal::open(&state, Clock::Real) {
        Ok(journal) => journal,
        Err(e) => return Err(stopped(&state, &mut run_file, write_error(&state_path, e))),
    };

    let mut r = Run {
        pipeline,
        opts,
        request,
        settings,
        source: plan.source,
        src_root,
        out_root,
        leaf: plan.leaf.clone(),
        tmp,
        journal: Some(journal),
        entries: loaded.entries,
        made: BTreeSet::from([plan.leaf.clone()]),
        titles: BTreeMap::new(),
        summary: Summary::default(),
        skip,
    };
    let ended = r.work();
    let (status, message) = match ended {
        Ok(false) => (RunStatus::Done, None),
        Ok(true) => (RunStatus::Stopped, None),
        Err(e) => (RunStatus::Stopped, Some(e)),
    };
    let ended = r.end(&state);
    let (status, message) = match ended {
        Ok(()) => (status, message),
        Err(e) => (RunStatus::Stopped, Some(message.unwrap_or(e))),
    };
    r.summary.seconds = started.elapsed().as_secs();
    run_file.status = status;
    run_file.message = message;
    run_file.last = Some(r.summary);
    run_file
        .store(&state)
        .map_err(|e| write_error(&state_path, e))?;
    drop(lock);
    opts.progress.update(|p| p.phase = "done".to_string());
    Ok(RunReport {
        run_dir: run_path,
        address: plan.leaf,
        summary: r.summary,
        status,
    })
}

/// The files a read of the unit `leaf` may have placed in its level folder `out`, with their
/// SHA-256, as `/`-joined paths relative to `out`: `<leaf>.md`, `<leaf>.json` and the files in
/// `<stem>.assets/` and `<stem>.parts/` (one level, as the pipeline writes them). Only what is
/// there now, never through a link. Used when a read stopped before it could say what it wrote.
fn slots_on_disk(out: &Folder, leaf: &str) -> Vec<(String, String)> {
    let stem = folder_stem(leaf);
    let mut found = Vec::new();
    for name in [format!("{leaf}.md"), format!("{leaf}.json")] {
        if let Some(sha) = file_sha256(out, OsStr::new(&name)) {
            found.push((name, sha));
        }
    }
    for dir in [format!("{stem}.assets"), parts_folder(&stem)] {
        let Ok(folder) = out.sub(&dir, false) else {
            continue;
        };
        let Ok(mut entries) = folder.entries() else {
            continue;
        };
        entries.sort();
        for (name, kind) in entries {
            if kind != EntryKind::File {
                continue;
            }
            let Some(text) = name.to_str() else {
                continue;
            };
            if let Some(sha) = file_sha256(&folder, &name) {
                found.push((format!("{dir}/{text}"), sha));
            }
        }
    }
    found
}

/// The SHA-256 (lower case hex) of the regular file `name` in `folder`; `None` when it is not
/// there or cannot be read.
fn file_sha256(folder: &Folder, name: &OsStr) -> Option<String> {
    let mut file = folder.open_file(name).ok()??;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Opens the subfolder `name`, made when missing; says whether it was made.
fn sub_made(parent: &Folder, name: &str) -> io::Result<(Folder, bool)> {
    let existed = parent.kind(OsStr::new(name))?.is_some();
    Ok((parent.sub(name, true)?, !existed))
}

impl Run<'_> {
    /// Tells the events hook, if one is set; the text is made only then.
    fn event(&self, what: impl FnOnce() -> String) {
        if let Some(hook) = &self.opts.hooks.events {
            hook(&what());
        }
    }

    /// Journals `e` as a failed read with `why`.
    fn failed(&mut self, mut e: Entry, why: String) -> Result<Outcome, String> {
        e.completeness = Some(completeness_name(Completeness::Failed).to_string());
        e.why = Some(why);
        self.summary.read += 1;
        self.summary.failed += 1;
        self.record(e)?;
        Ok(Outcome::Journalled)
    }

    /// Appends `e` unless the journal already says the same, and keeps it in the map.
    fn record(&mut self, e: Entry) -> Result<(), String> {
        if self.entries.get(&e.address) == Some(&e) {
            return Ok(());
        }
        let journal = self
            .journal
            .as_mut()
            .expect("the journal is open while working");
        journal
            .append(&e)
            .map_err(|err| format!("cannot write the journal: {err}"))?;
        if e.kind == JournalKind::Unit {
            self.event(|| format!("append {}", e.address));
        }
        self.entries.insert(e.address.clone(), e);
        Ok(())
    }

    fn entry(&self, kind: JournalKind, address: String, parent: String, source: String) -> Entry {
        Entry {
            v: Entry::VERSION,
            kind,
            address,
            parent,
            source,
            size: 0,
            stamp: String::new(),
            sha256: None,
            reader: None,
            settings: self.settings.clone(),
            format: None,
            title: None,
            date: None,
            losses: 0,
            completeness: None,
            outputs: Vec::new(),
            what: None,
            why: None,
            time_cut: false,
        }
    }

    /// Walks, journals levels and losses, then reads every unit that is not unchanged. Gives
    /// whether a cancel stopped it; an error is a write failure, which stops the run.
    fn work(&mut self) -> Result<bool, String> {
        self.opts.progress.update(|p| p.phase = "walk".to_string());
        let walk_opts = WalkOptions {
            include_hidden: self.opts.include_hidden,
            skip: self.skip,
        };
        let walked = walk_folder(
            &self.src_root,
            &self.leaf,
            &self.pipeline.config().limits,
            &walk_opts,
        )
        .map_err(|e| format!("cannot list {}: {e}", self.source.display()))?;

        for level in &walked.levels {
            self.titles
                .insert(level.address.clone(), level.title.clone());
            let mut e = self.entry(
                JournalKind::Level,
                level.address.clone(),
                level.parent.clone(),
                level.source_rel.clone(),
            );
            e.title = Some(level.title.clone());
            self.record(e)?;
        }
        let mut keys = BTreeSet::new();
        for loss in &walked.losses {
            let name = loss
                .address
                .strip_prefix(&format!("{}/", loss.parent))
                .unwrap_or(if loss.address == loss.parent {
                    ""
                } else {
                    &loss.address
                });
            let base = format!("{}//{name}", loss.parent);
            // Two losses of one name (the walk gives at most one, but a key is never shared).
            let mut key = base.clone();
            let mut n = 2;
            while !keys.insert(key.clone()) {
                key = format!("{base}#{n}");
                n += 1;
            }
            let mut e = self.entry(
                JournalKind::NotRead,
                key,
                loss.parent.clone(),
                loss.source_rel.clone(),
            );
            e.what = Some(loss.what.clone());
            e.why = Some(loss.why.clone());
            self.record(e)?;
            self.summary.not_read += 1;
        }

        let total = walked.units.len() as u64;
        self.summary.units = total;
        self.opts.progress.update(|p| {
            p.phase = "read".to_string();
            p.total = Some(total);
        });
        for item in &walked.units {
            if self.request.cancel.is_cancelled() {
                return Ok(true);
            }
            let registry = self.pipeline.registry();
            if unchanged(
                self.entries.get(&item.address),
                item,
                &self.settings,
                registry,
            ) {
                self.summary.unchanged += 1;
            } else {
                if let Some(hook) = &self.opts.hooks.before_read {
                    hook(&item.address);
                }
                if let Outcome::Cancelled = self.unit(item)? {
                    return Ok(true);
                }
            }
            self.opts.progress.update(|p| p.done += 1);
        }
        Ok(false)
    }

    /// Reads one unit into its level folder and journals it.
    fn unit(&mut self, item: &UnitItem) -> Result<Outcome, String> {
        let At::File { dirs, name } = &item.at else {
            return self
                .not_read(item, "not a file of this folder".to_string())
                .map(|()| Outcome::Journalled);
        };
        let file = match self.open_source(dirs, name, item) {
            Ok(file) => file,
            Err(why) => return self.not_read(item, why).map(|()| Outcome::Journalled),
        };
        let mut path = self.source.clone();
        path.extend(dirs);
        path.push(name);
        let mut e = self.entry(
            JournalKind::Unit,
            item.address.clone(),
            item.parent.clone(),
            item.source_rel.clone(),
        );
        e.size = item.size;
        e.stamp = item.stamp.clone();
        let opened = match self.pipeline.open_file(file, &path, None) {
            Ok(opened) => opened,
            Err(err) => return self.failed(e, err.to_string()),
        };
        let format = opened.source().format;
        e.sha256 = Some(opened.source().sha256.clone());
        e.format = Some(format);
        e.reader = reader_of(self.pipeline.registry(), format);

        let out = self.level_folder(&item.parent)?;
        let title = self
            .titles
            .get(&item.parent)
            .cloned()
            .unwrap_or_else(|| item.parent.clone());
        let unit = UnitMeta {
            address: item.address.clone(),
            parent_address: item.parent.clone(),
            leaf: item.leaf.clone(),
            resource: None,
            container: None,
            member_path: None,
            member_of: Some(Link {
                title,
                href: OVERVIEW_FILE.to_string(),
            }),
        };
        let pipeline = self.pipeline;
        let request = &self.request;
        let tmp = &self.tmp;
        let after = self.opts.hooks.after_run_into.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let result = pipeline.run_into(opened, request, &out, Some(tmp), Some(unit));
            if let Some(hook) = &after {
                hook(&item.address);
            }
            result
        }));
        let (written, result) = match result {
            Ok(result) => {
                let written: Vec<(String, String)> = result
                    .written
                    .iter()
                    .map(|w| (w.path.clone(), w.sha256.clone()))
                    .collect();
                (written, Some(result))
            }
            // The read may have placed files before it stopped: every slot of this unit that
            // holds a file is named, so a later removal can clean it.
            Err(_) => (slots_on_disk(&out, &item.leaf), None),
        };
        if self.request.cancel.is_cancelled() {
            // Cut by the stop: read again on resume.
            return Ok(Outcome::Cancelled);
        }
        let mut completeness = result
            .as_ref()
            .map_or(Completeness::Failed, |r| r.completeness);
        if result.is_none() {
            e.why = Some("the read stopped with an internal error".to_string());
        }
        let mut folders: BTreeSet<Vec<&str>> = BTreeSet::new();
        for (path, sha256) in &written {
            let parts: Vec<&str> = path.split('/').collect();
            // Every output stays inside the unit's level folder.
            if !parts.iter().all(|p| is_plain_component(OsStr::new(p))) {
                completeness = Completeness::Failed;
                e.why = Some(format!(
                    "an output path is not inside the folder of {}",
                    item.address
                ));
                continue;
            }
            for depth in 1..parts.len() {
                folders.insert(parts[..depth].to_vec());
            }
            e.outputs.push(Output {
                path: format!("{}/{path}", item.parent),
                sha256: sha256.clone(),
            });
        }
        // Make every written file durable before a journal line claims it: the folders it
        // and its assets and parts went into, then the level folder, then tmp (the renames
        // came out of it).
        for dirs in folders.iter().rev() {
            let mut folder: Option<Folder> = None;
            for d in dirs {
                let next = folder
                    .as_ref()
                    .unwrap_or(&out)
                    .sub(d, false)
                    .map_err(|err| format!("cannot open {}: {err}", out.path().display()))?;
                folder = Some(next);
            }
            if let Some(folder) = folder {
                self.sync(&folder)?;
            }
        }
        self.sync(&out)?;
        self.sync(&self.tmp)?;

        if let Some(result) = &result {
            if let Some(document) = &result.document {
                e.title = document.properties.title.clone();
                e.date = rezzer_render::source_date(document).map(|(d, _)| d.to_string());
                e.losses = document.losses.len() as u64;
            }
            if completeness == Completeness::Failed && e.why.is_none() {
                e.why = result.message.clone();
            }
            e.time_cut = result.time_cut;
        }
        e.completeness = Some(completeness_name(completeness).to_string());
        self.summary.read += 1;
        match completeness {
            Completeness::Complete => {}
            Completeness::Partial => self.summary.partial += 1,
            Completeness::Failed => self.summary.failed += 1,
        }
        self.record(e)?;
        Ok(Outcome::Journalled)
    }

    fn sync(&self, folder: &Folder) -> Result<(), String> {
        folder
            .sync()
            .map_err(|err| format!("cannot sync {}: {err}", folder.path().display()))?;
        self.event(|| format!("sync {}", folder.path().display()));
        Ok(())
    }

    /// Opens the unit's file again from the source root, never through a link, and checks it
    /// is the file the walk saw. The error is the not-read reason.
    fn open_source(
        &self,
        dirs: &[OsString],
        name: &OsStr,
        item: &UnitItem,
    ) -> Result<std::fs::File, String> {
        let changed = |what: &str| format!("changed while Rezzer was reading: {what}");
        let mut folder: Option<Folder> = None;
        for d in dirs {
            let next = folder
                .as_ref()
                .unwrap_or(&self.src_root)
                .sub_os(d)
                .map_err(|e| changed(&format!("folder {}", reason(&e))))?;
            folder = Some(next);
        }
        let folder = folder.as_ref().unwrap_or(&self.src_root);
        let file = match folder.open_file(name) {
            Ok(Some(file)) => file,
            Ok(None) => {
                let symlink = folder.meta(name).ok().flatten().is_some_and(|m| m.symlink);
                return Err(changed(if symlink {
                    "now a symbolic link"
                } else {
                    "now not a regular file"
                }));
            }
            Err(e) => return Err(changed(&reason(&e))),
        };
        let meta = file_meta(&file).map_err(|e| changed(&reason(&e)))?;
        if file_stamp(&meta) != item.stamp {
            return Err(changed("size or time changed"));
        }
        Ok(file)
    }

    /// Journals a unit that was walked but not read.
    fn not_read(&mut self, item: &UnitItem, why: String) -> Result<(), String> {
        let mut e = self.entry(
            JournalKind::NotRead,
            item.address.clone(),
            item.parent.clone(),
            item.source_rel.clone(),
        );
        e.what = Some("file".to_string());
        e.why = Some(why);
        // The outputs of the last read stay named: a file being written during the run must
        // not lose them. The unit is read again on the next run (the line is no unit line).
        if let Some(previous) = self.entries.get(&item.address) {
            e.outputs = previous.outputs.clone();
        }
        self.summary.not_read += 1;
        self.record(e)
    }

    /// The output folder of the level at `address`, opened from the output root by leaf.
    /// Folders made here have their parent synced, so their names survive a crash before a
    /// journal line names a file in them.
    fn level_folder(&mut self, address: &str) -> Result<Folder, String> {
        let mut segments = address.split('/');
        let first = segments.next().unwrap_or_default();
        let cannot = |path: &Path, e: io::Error| format!("cannot write {}: {e}", path.display());
        let mut folder = self
            .out_root
            .sub(first, false)
            .map_err(|e| cannot(self.out_root.path(), e))?;
        let mut at = first.to_string();
        for seg in segments {
            at = format!("{at}/{seg}");
            if self.made.contains(&at) {
                folder = folder
                    .sub(seg, false)
                    .map_err(|e| cannot(folder.path(), e))?;
                continue;
            }
            let (next, made) = sub_made(&folder, seg).map_err(|e| cannot(folder.path(), e))?;
            if made {
                self.sync(&folder)?;
            }
            self.made.insert(at.clone());
            folder = next;
        }
        Ok(folder)
    }

    /// Ends the run: a last journal sync and the compaction.
    fn end(&mut self, state: &Folder) -> Result<(), String> {
        let Some(mut journal) = self.journal.take() else {
            return Ok(());
        };
        journal
            .finish()
            .map_err(|e| format!("cannot write the journal: {e}"))?;
        let journal = compact(state, &self.entries, journal)
            .map_err(|e| format!("cannot write the journal: {e}"))?;
        drop(journal);
        Ok(())
    }
}
