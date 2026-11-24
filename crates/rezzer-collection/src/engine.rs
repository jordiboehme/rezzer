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
//!
//! The end of a run, in this order: the journal lines the walk no longer gives are dropped
//! (never one at or under a level whose contents are unknown), the overviews are written
//! (Task 8), the outputs no line names any more are moved into `.rezzer/removed/`, and the
//! journal is compacted. Dropping and removing happen only when the walk saw every entry and
//! the run ended without a stop.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use rezzer_detect::OpenError;
use rezzer_limits::Clock;
use rezzer_model::{Completeness, FormatId, Registry};
use rezzer_pipeline::{
    EntryKind, Folder, Meta, Pipeline, Request, Written, WrittenFile, file_meta, folder_stem,
    is_plain_component, parts_folder,
};
use rezzer_render::{Link, UnitMeta};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::error::ConvertError;
use crate::journal::{Entry, Journal, JournalKind, Output, compact, load, removals, rewrite};
use crate::names::{
    RESERVED_AT_OUTPUT_ROOT, Sibling, SiblingKind, keys, plan_names, settle_run_leaf,
};
use crate::pool::{self, Feed};
use crate::progress::ProgressCell;
use crate::state::{
    RunFile, RunLock, RunStatus, STATE_DIR, SourceKind, Summary, is_run_state, settings_fingerprint,
};
use crate::walk::{At, UnitItem, WalkOptions, file_stamp, walk_folder};

/// The overview of a level, the target of a unit's `member_of` relation (written in Task 8).
const OVERVIEW_FILE: &str = "_overview.md";

/// The folder in `.rezzer/` that removed outputs are moved into, by their output path.
const REMOVED_DIR: &str = "removed";

/// The highest number a removed output gets in `.rezzer/removed/` when its name is taken there
/// (`b.txt (2).md` and so on). Every earlier copy is kept, so this many copies of one output
/// mean a file that keeps going and coming back; past it the move fails, the output and its
/// journal line stay, and the run says so. The bound keeps one move from trying names without
/// end on a file system that keeps saying the name is taken.
const REMOVED_COPIES_MAX: u32 = 1000;

/// Why a unit whose source is gone gets a not-read line right before its outputs move: a crash
/// after the move must not leave a unit line that a file with the same stamp would match.
const REMOVED_WHY: &str = "removed from the source; its outputs move to .rezzer/removed";

/// The run's message when the walk was cut by the entry limit.
const CUT_WALK_NOTE: &str = "the walk stopped at the entry limit (max_container_entries), so \
                             nothing was removed: a file the walk did not reach may still be there";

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

/// A test hook that is given a unit address and may give an error text back.
#[doc(hidden)]
pub type ErrorHook = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Hooks for tests. Not a stable interface.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct TestHooks {
    /// Called with a unit's address right before its file is opened, on the worker that
    /// reads it.
    pub before_read: Option<Hook>,
    /// The largest archive member read into memory (Task 9b).
    pub member_in_memory_max: Option<u64>,
    /// Called with `sync <folder path>` after each folder sync of a unit's outputs,
    /// `synced <address>` once a unit's outputs are all synced (on the worker that read it) and
    /// `append <address>` after each journal line of a unit, `remove <output path>` after each
    /// move into `.rezzer/removed/` and `compact` right before the end's compaction, so a test
    /// sees their order.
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
    /// Called with a unit's address after its file was opened and checked, in place of
    /// reading it: `Some(error)` makes the read of the open file fail with that I/O error
    /// (`OpenError::Io`), as a bad sector or a file that grew while read would. The hook may
    /// change the file first.
    pub open_error: Option<ErrorHook>,
}

/// The options of one run.
pub struct ConvertOptions {
    /// What to convert.
    pub source: ConvertSource,
    /// The output root; the run folder is made in it.
    pub output: PathBuf,
    /// How to read. `cancel` stops the run; `output_dir` is ignored.
    pub request: Request,
    /// How many units are read at once, each on its own worker thread; 0 counts as 1. See
    /// [`default_workers`](crate::default_workers). The output does not depend on it.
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
    /// What the run has to say: why it stopped, or why it removed nothing or not all (also
    /// stored in `run.json`).
    pub message: Option<String>,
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

/// What every worker of a run shares. Only the stop flag changes while the run works.
struct Ctx<'a> {
    pipeline: &'a Pipeline,
    opts: &'a ConvertOptions,
    request: Request,
    settings: String,
    source: PathBuf,
    src_root: Folder,
    tmp: Folder,
    out_root: Folder,
    /// Level folders opened or made in this run, by address; the parent of each one made was
    /// synced. A worker makes a level folder when its first unit writes into it; the lock
    /// keeps the make and the parent sync together, so no worker uses a folder whose name is
    /// not durable yet.
    made: Mutex<BTreeSet<String>>,
    /// Set when an output write error stops the run: the workers start no more units.
    halt: AtomicBool,
}

/// The run on the calling thread: the journal and the counts. Only this thread appends to the
/// journal, so its lines stay whole and in one order per unit.
struct Run<'a> {
    ctx: &'a Ctx<'a>,
    leaf: String,
    journal: Option<Journal>,
    entries: BTreeMap<String, Entry>,
    titles: BTreeMap<String, String>,
    summary: Summary,
    /// The folder the walk leaves out (device, inode): the output root, or the run folder
    /// when the output root is the source root.
    skip: Option<(u64, u64)>,
    /// The journal as the run found it, for the removals at its end.
    before: BTreeMap<String, Entry>,
    /// What the walk gave, once it is done.
    seen: Option<Seen>,
}

/// What the walk of a run gave, for the end of the run.
struct Seen {
    /// Every journal key the walk gave: unit and level addresses and walk-loss keys.
    present: HashSet<String>,
    /// The walk saw every entry its settings allow (see [`crate::Walked::complete`]).
    complete: bool,
    /// Levels whose contents are unknown (see [`crate::Walked::unknown_levels`]).
    unknown: Vec<String>,
}

impl Seen {
    /// Whether `key` (a journal key or an output path) is at or under a level whose contents
    /// are unknown.
    fn unknown_at(&self, key: &str) -> bool {
        self.unknown.iter().any(|level| at_or_under(key, level))
    }
}

/// Whether `key` (an address, a walk-loss key `<level>//<name>` or an output path) is `level`
/// or lies under it, by whole segments: `src/subway` is not under `src/sub`.
fn at_or_under(key: &str, level: &str) -> bool {
    key.strip_prefix(level)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A path's key for comparing names the way a file system may: NFC and lower case. Two paths
/// with one key may be one file on a case- or normalization-insensitive file system.
fn fold(path: &str) -> String {
    path.nfc().flat_map(char::to_lowercase).collect()
}

/// Whether two entries are the same file. Where the system gives no inode number the two
/// cannot be told apart and count as one, so a fresh output is never moved away.
fn same_file(a: &Meta, b: &Meta) -> bool {
    a.ino == 0 || b.ino == 0 || (a.dev, a.ino) == (b.dev, b.ino)
}

/// Whether the output path `parts` may be moved into `.rezzer/removed/`: plain segments only
/// (no `..`, no empty segment, so never a `<level>//<name>` key), under this run's own folder
/// `leaf` (Q16), and never in its `.rezzer/`.
fn movable(parts: &[&str], leaf: &str) -> bool {
    parts.len() >= 2
        && parts.iter().all(|p| is_plain_component(OsStr::new(p)))
        && parts[0] == leaf
        && fold(parts[1]) != fold(STATE_DIR)
}

/// `name` with ` (<n>)` before its extension: `b.txt.md` gives `b.txt (2).md`.
fn numbered(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// Moves the file `name` of `from` into `to`, under its own name or, when that is taken, the
/// first free numbered one up to [`REMOVED_COPIES_MAX`]; never replaces anything. Gives the
/// name it got.
fn move_aside(from: &Folder, name: &str, to: &Folder) -> io::Result<String> {
    let mut n = 1;
    loop {
        let target = if n == 1 {
            name.to_string()
        } else {
            numbered(name, n)
        };
        match from.rename_into(OsStr::new(name), to, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < REMOVED_COPIES_MAX => {
                n += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Opens the folder at `dirs` under `root`, never through a link.
fn open_dirs(root: &Folder, dirs: &[&str]) -> io::Result<Option<Folder>> {
    let mut folder: Option<Folder> = None;
    for d in dirs {
        folder = Some(folder.as_ref().unwrap_or(root).sub(d, false)?);
    }
    Ok(folder)
}

/// What became of one output to remove.
enum Removal {
    /// Moved into `.rezzer/removed/`.
    Moved,
    /// Not there any more (a run that crashed after its move, or a stale part the pipeline
    /// removed itself).
    Gone,
    /// Left in place: not a regular file any more (a link is never followed). The run says
    /// so.
    Left,
    /// Left in place: the same file as an output a line still names (a case-only rename on a
    /// case-insensitive file system).
    Kept,
}

/// One unit for a worker: its walk item and its level's title.
struct Job<'w> {
    item: &'w UnitItem,
    title: String,
}

/// A unit read on its worker, its files synced.
struct ReadUnit {
    /// The line to journal.
    entry: Entry,
    completeness: Completeness,
    /// The level folder and the files the read made new in it, removed again when the line
    /// cannot be journalled.
    out: Option<Folder>,
    created: Vec<WrittenFile>,
}

/// What became of one unit on its worker.
enum Done<'w> {
    /// Read (any completeness), its files synced: the line to journal.
    Read(Box<ReadUnit>),
    /// Not read, with the reason: the calling thread makes the line (it keeps the outputs of
    /// the unit's last line).
    NotRead(&'w UnitItem, String),
    /// Cut by a cancel: not journalled, the files its read made are removed, read again on
    /// resume.
    Cut,
    /// Not started, because the run stops.
    Skipped,
    /// Writing or syncing the output failed: the run stops with this message. Not journalled;
    /// the files its read made are removed and the unit is read again on resume. A source
    /// file that cannot be read is a not-read line instead: one bad file never stops a run.
    Stop(String),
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

    let ctx = Ctx {
        pipeline,
        opts,
        request,
        settings,
        source: plan.source,
        src_root,
        tmp,
        out_root,
        made: Mutex::new(BTreeSet::from([plan.leaf.clone()])),
        halt: AtomicBool::new(false),
    };
    let mut r = Run {
        ctx: &ctx,
        leaf: plan.leaf.clone(),
        journal: Some(journal),
        before: loaded.entries.clone(),
        entries: loaded.entries,
        titles: BTreeMap::new(),
        summary: Summary::default(),
        skip,
        seen: None,
    };
    let ended = r.work();
    let clean = matches!(ended, Ok(false));
    let (status, message) = match ended {
        Ok(false) => (RunStatus::Done, None),
        Ok(true) => (RunStatus::Stopped, None),
        Err(e) => (RunStatus::Stopped, Some(e)),
    };
    let ended = r.end(&state, clean);
    let (status, message) = match ended {
        Ok(note) => (status, message.or(note)),
        Err(e) => (RunStatus::Stopped, Some(message.unwrap_or(e))),
    };
    r.summary.seconds = started.elapsed().as_secs();
    run_file.status = status;
    run_file.message = message.clone();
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
        message,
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

impl Ctx<'_> {
    /// Tells the events hook, if one is set; the text is made only then.
    fn event(&self, what: impl FnOnce() -> String) {
        if let Some(hook) = &self.opts.hooks.events {
            hook(&what());
        }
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

    fn sync(&self, folder: &Folder) -> Result<(), String> {
        folder
            .sync()
            .map_err(|err| format!("cannot sync {}: {err}", folder.path().display()))?;
        self.event(|| format!("sync {}", folder.path().display()));
        Ok(())
    }

    /// Stops the run: no worker starts another unit.
    fn stop<'w>(&self, message: String) -> Done<'w> {
        self.halt.store(true, Ordering::SeqCst);
        Done::Stop(message)
    }

    /// A worker's whole work on one unit. A panic outside the guarded read stops the run.
    fn read<'w>(&self, job: Job<'w>) -> Done<'w> {
        if self.halt.load(Ordering::SeqCst) || self.request.cancel.is_cancelled() {
            return Done::Skipped;
        }
        let address = job.item.address.clone();
        catch_unwind(AssertUnwindSafe(|| self.unit(job))).unwrap_or_else(|_| {
            self.stop(format!(
                "the read of {address} stopped with an internal error"
            ))
        })
    }

    /// Reads one unit into its level folder and makes its files durable; the calling thread
    /// journals it.
    fn unit<'w>(&self, job: Job<'w>) -> Done<'w> {
        let Job { item, title } = job;
        if let Some(hook) = &self.opts.hooks.before_read {
            hook(&item.address);
        }
        let At::File { dirs, name } = &item.at else {
            return Done::NotRead(item, "not a file of this folder".to_string());
        };
        let dir = match self.source_dir(dirs) {
            Ok(dir) => dir,
            Err(why) => return Done::NotRead(item, why),
        };
        let folder = dir.as_ref().unwrap_or(&self.src_root);
        let file = match self.open_source(folder, name, item) {
            Ok(file) => file,
            Err(why) => return Done::NotRead(item, why),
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
        let injected = self
            .opts
            .hooks
            .open_error
            .as_ref()
            .and_then(|hook| hook(&item.address));
        let opened = match injected {
            Some(error) => Err(OpenError::Io(format!("{}: {error}", path.display()))),
            None => self.pipeline.open_file(file, &path, None),
        };
        let opened = match opened {
            Ok(opened) => opened,
            // Reading the open file failed: no failed read, a not-read line, and the run goes
            // on (one bad source file never stops a run). A file that changed meanwhile (it
            // grew while it was read) says so; else the I/O error is named. Either way the
            // line is no unit line, so every later run reads the file again.
            Err(OpenError::Io(error)) => {
                let why = self.swapped(folder, name, item).unwrap_or_else(|| {
                    let shown = format!("{}: ", path.display());
                    format!(
                        "could not be read: {}",
                        error.strip_prefix(&shown).unwrap_or(&error)
                    )
                });
                return Done::NotRead(item, why);
            }
            Err(err) => return failed(e, err.to_string()),
        };
        // Made only now that the unit writes into it: a level whose units are all not read
        // gets no empty output folder.
        let out = match self.level_folder(&item.parent) {
            Ok(out) => out,
            Err(error) => return self.stop(error),
        };
        let format = opened.source().format;
        e.sha256 = Some(opened.source().sha256.clone());
        e.format = Some(format);
        e.reader = reader_of(self.pipeline.registry(), format);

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
        let after = self.opts.hooks.after_run_into.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let result =
                self.pipeline
                    .run_into(opened, &self.request, &out, Some(&self.tmp), Some(unit));
            if let Some(hook) = &after {
                hook(&item.address);
            }
            result
        }));
        // Read right when the read ended: a unit that finished before a cancel is kept.
        let cut = self.request.cancel.is_cancelled();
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
        if let Some(error) = result.as_ref().and_then(|r| r.write_error.clone()) {
            // Not a failed read: the run stops and the next one reads this unit again.
            remove_created(&out, result.as_ref().map_or(&[], |r| &r.written));
            return self.stop(error);
        }
        if cut {
            // Cut by the stop: read again on resume.
            if let Some(result) = &result {
                remove_created(&out, &result.written);
            }
            return Done::Cut;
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
        if let Err(error) = self.sync_unit(&out, &folders) {
            if let Some(result) = &result {
                remove_created(&out, &result.written);
            }
            return self.stop(error);
        }
        self.event(|| format!("synced {}", item.address));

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
        let created = result.map_or_else(Vec::new, |r| {
            r.written
                .into_iter()
                .filter(|w| w.written == Written::Created)
                .collect()
        });
        Done::Read(Box::new(ReadUnit {
            entry: e,
            completeness,
            out: Some(out),
            created,
        }))
    }

    /// The output folder of the level at `address`, opened from the output root by leaf.
    /// Folders made here have their parent synced (under the lock), so their names survive a
    /// crash before a journal line names a file in them.
    fn level_folder(&self, address: &str) -> Result<Folder, String> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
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
            if made.contains(&at) {
                folder = folder
                    .sub(seg, false)
                    .map_err(|e| cannot(folder.path(), e))?;
                continue;
            }
            let (next, was_made) = sub_made(&folder, seg).map_err(|e| cannot(folder.path(), e))?;
            if was_made {
                self.sync(&folder)?;
            }
            made.insert(at.clone());
            folder = next;
        }
        Ok(folder)
    }

    /// Syncs the sub folders a unit wrote into (deepest first), its level folder and tmp.
    fn sync_unit(&self, out: &Folder, folders: &BTreeSet<Vec<&str>>) -> Result<(), String> {
        for dirs in folders.iter().rev() {
            let mut folder: Option<Folder> = None;
            for d in dirs {
                let next = folder
                    .as_ref()
                    .unwrap_or(out)
                    .sub(d, false)
                    .map_err(|err| format!("cannot open {}: {err}", out.path().display()))?;
                folder = Some(next);
            }
            if let Some(folder) = folder {
                self.sync(&folder)?;
            }
        }
        self.sync(out)?;
        self.sync(&self.tmp)
    }

    /// Opens the folder of a unit's file from the source root, never through a link; `None`
    /// for the source root itself. The error is the not-read reason.
    fn source_dir(&self, dirs: &[OsString]) -> Result<Option<Folder>, String> {
        let mut folder: Option<Folder> = None;
        for d in dirs {
            let next = folder
                .as_ref()
                .unwrap_or(&self.src_root)
                .sub_os(d)
                .map_err(|e| changed(&format!("folder {}", reason(&e))))?;
            folder = Some(next);
        }
        Ok(folder)
    }

    /// Opens the unit's file `name` in `folder` (from [`Ctx::source_dir`]), never through a
    /// link, and checks it is the file the walk saw. The error is the not-read reason.
    fn open_source(
        &self,
        folder: &Folder,
        name: &OsStr,
        item: &UnitItem,
    ) -> Result<std::fs::File, String> {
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

    /// Why the unit's file `name` in `folder` is no longer the file the walk saw (looked at
    /// again, never through a link); `None` when it still is.
    fn swapped(&self, folder: &Folder, name: &OsStr, item: &UnitItem) -> Option<String> {
        match folder.meta(name) {
            Ok(None) => Some(changed("gone")),
            Err(e) => Some(changed(&reason(&e))),
            Ok(Some(m)) if m.symlink => Some(changed("now a symbolic link")),
            Ok(Some(m)) if m.kind != EntryKind::File => Some(changed("now not a regular file")),
            Ok(Some(m)) if file_stamp(&m) != item.stamp => Some(changed("size or time changed")),
            Ok(Some(_)) => None,
        }
    }
}

/// The not-read reason of a unit's file that changed after the walk.
fn changed(what: &str) -> String {
    format!("changed while Rezzer was reading: {what}")
}

/// `e` as a failed read with `why`.
fn failed<'w>(mut e: Entry, why: String) -> Done<'w> {
    e.completeness = Some(completeness_name(Completeness::Failed).to_string());
    e.why = Some(why);
    Done::Read(Box::new(ReadUnit {
        entry: e,
        completeness: Completeness::Failed,
        out: None,
        created: Vec::new(),
    }))
}

/// Removes the files a read made new in `out` (never one it replaced or kept: those are
/// written again on resume), then the folders they were in when that leaves them empty.
/// Best effort: a file left behind is written again by the next read of the unit.
fn remove_created(out: &Folder, written: &[WrittenFile]) {
    let mut folders: BTreeSet<Vec<&str>> = BTreeSet::new();
    for file in written.iter().filter(|w| w.written == Written::Created) {
        let parts: Vec<&str> = file.path.split('/').collect();
        if !parts.iter().all(|p| is_plain_component(OsStr::new(p))) {
            continue;
        }
        let Some((name, dirs)) = parts.split_last() else {
            continue;
        };
        in_folder(out, dirs, |folder| {
            let _ = folder.remove_file(OsStr::new(name));
        });
        for depth in 1..=dirs.len() {
            folders.insert(dirs[..depth].to_vec());
        }
    }
    // Deepest first; `remove_dir` leaves a folder with entries alone.
    for dirs in folders.iter().rev() {
        if let Some((name, parent)) = dirs.split_last() {
            in_folder(out, parent, |folder| {
                let _ = folder.remove_dir(name);
            });
        }
    }
}

/// Calls `f` with the folder at `dirs` under `out`, opened never through a link; not when it
/// is not there.
fn in_folder(out: &Folder, dirs: &[&str], f: impl FnOnce(&Folder)) {
    let mut folder: Option<Folder> = None;
    for d in dirs {
        match folder.as_ref().unwrap_or(out).sub(d, false) {
            Ok(next) => folder = Some(next),
            Err(_) => return,
        }
    }
    f(folder.as_ref().unwrap_or(out));
}

impl Run<'_> {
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
            self.ctx.event(|| format!("append {}", e.address));
        }
        self.entries.insert(e.address.clone(), e);
        Ok(())
    }

    /// Walks, journals levels and losses, then reads every unit that is not unchanged on the
    /// worker pool. Gives whether a cancel stopped it; an error is a write failure, which
    /// stops the run.
    fn work(&mut self) -> Result<bool, String> {
        let ctx = self.ctx;
        ctx.opts.progress.update(|p| p.phase = "walk".to_string());
        let walk_opts = WalkOptions {
            include_hidden: ctx.opts.include_hidden,
            skip: self.skip,
        };
        let walked = walk_folder(
            &ctx.src_root,
            &self.leaf,
            &ctx.pipeline.config().limits,
            &walk_opts,
        )
        .map_err(|e| format!("cannot list {}: {e}", ctx.source.display()))?;

        for level in &walked.levels {
            self.titles
                .insert(level.address.clone(), level.title.clone());
            let mut e = ctx.entry(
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
            let mut e = ctx.entry(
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
        let mut present: HashSet<String> = keys.into_iter().collect();
        present.extend(walked.units.iter().map(|u| u.address.clone()));
        present.extend(walked.levels.iter().map(|l| l.address.clone()));
        self.seen = Some(Seen {
            present,
            complete: walked.complete,
            unknown: walked.unknown_levels.clone(),
        });

        let total = walked.units.len() as u64;
        self.summary.units = total;
        ctx.opts.progress.update(|p| {
            p.phase = "read".to_string();
            p.total = Some(total);
        });
        let registry = ctx.pipeline.registry();
        let mut todo = Vec::new();
        for item in &walked.units {
            if unchanged(
                self.entries.get(&item.address),
                item,
                &ctx.settings,
                registry,
            ) {
                self.summary.unchanged += 1;
                ctx.opts.progress.update(|p| p.done += 1);
            } else {
                todo.push(item);
            }
        }
        if todo.is_empty() {
            return Ok(false);
        }
        // No more workers than units to read.
        let workers = ctx.opts.workers.clamp(1, todo.len());
        let mut feed = Feeder {
            run: self,
            todo: todo.into_iter(),
            slots: HashSet::new(),
            error: None,
            journal_broken: false,
            stopped: false,
        };
        pool::run(workers, &mut feed, &|job| ctx.read(job));
        match feed.error {
            Some(error) => Err(error),
            None => Ok(feed.stopped),
        }
    }

    /// Journals a unit that was walked but not read.
    fn not_read(&mut self, item: &UnitItem, why: String) -> Result<(), String> {
        let mut e = self.ctx.entry(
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
        self.record(e)?;
        self.summary.not_read += 1;
        Ok(())
    }

    /// Ends the run in the order of the module docs: drop the lines the walk no longer gives,
    /// the overviews, the removals, then the compaction. `clean` says the work ended without a
    /// stop or an error; only then, and only after a complete walk, is anything dropped or
    /// removed. Gives the run's message, if it has one.
    fn end(&mut self, state: &Folder, clean: bool) -> Result<Option<String>, String> {
        let Some(mut journal) = self.journal.take() else {
            return Ok(None);
        };
        let journal_error = |e: io::Error| format!("cannot write the journal: {e}");
        let clean = clean && !self.ctx.request.cancel.is_cancelled();
        let seen = self.seen.take().filter(|_| clean);
        let mut notes = Vec::new();
        let mut dropped = BTreeMap::new();
        match &seen {
            Some(seen) if seen.complete => dropped = self.drop_absent(seen),
            Some(_) => notes.push(CUT_WALK_NOTE.to_string()),
            None => {}
        }
        self.write_overviews()?;
        if let Some(seen) = seen.as_ref().filter(|s| s.complete) {
            self.remove(state, seen, &mut journal, &mut dropped, &mut notes)?;
        }
        self.summary.removed = dropped
            .values()
            .filter(|e| e.kind != JournalKind::Level && !e.address.contains("//"))
            .count() as u64;
        journal.finish().map_err(journal_error)?;
        // The moves are durable by now: only now does the journal stop naming them.
        self.ctx.event(|| "compact".to_string());
        let journal = compact(state, &self.entries, journal).map_err(journal_error)?;
        drop(journal);
        Ok((!notes.is_empty()).then(|| notes.join("; ")))
    }

    /// Drops the lines whose key the walk no longer gives, except those at or under a level
    /// whose contents are unknown; gives them.
    fn drop_absent(&mut self, seen: &Seen) -> BTreeMap<String, Entry> {
        let gone: Vec<String> = self
            .entries
            .keys()
            .filter(|k| !seen.present.contains(k.as_str()) && !seen.unknown_at(k))
            .cloned()
            .collect();
        gone.into_iter()
            .filter_map(|k| self.entries.remove_entry(&k))
            .collect()
    }

    /// The overview step of the end of a run. Task 8 writes the overviews and not-read pages
    /// here: after the absent lines are dropped and before the removals.
    fn write_overviews(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Moves every output that the journal named at the start of the run and no line names
    /// now into `.rezzer/removed/<output path>`, then removes the folders that left empty.
    ///
    /// Crash safety: each dropped unit first gets a not-read line (synced), so a crash after a
    /// move never leaves a unit line that a source file with the old stamp would match. The
    /// moves are synced (both folders) before the caller compacts the journal, so a crash
    /// leaves either the line and the file in place, or the file in `removed/` (a line that
    /// names a missing file is dropped by the next run). An output that cannot be moved puts
    /// back the lines that name it, and the run says so.
    fn remove(
        &mut self,
        state: &Folder,
        seen: &Seen,
        journal: &mut Journal,
        dropped: &mut BTreeMap<String, Entry>,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        let paths = removals(&self.before, &self.entries);
        if paths.is_empty() {
            return Ok(());
        }
        let journal_error = |e: io::Error| format!("cannot write the journal: {e}");
        for e in dropped.values().filter(|e| e.kind == JournalKind::Unit) {
            let mut marker = self.ctx.entry(
                JournalKind::NotRead,
                e.address.clone(),
                e.parent.clone(),
                e.source.clone(),
            );
            marker.what = Some("file".to_string());
            marker.why = Some(REMOVED_WHY.to_string());
            marker.outputs = e.outputs.clone();
            journal.append(&marker).map_err(journal_error)?;
        }
        journal.finish().map_err(journal_error)?;

        // The outputs that lines still name, by folded path: a path to remove with the same
        // key may be one of them on a case-insensitive file system.
        let mut kept: HashMap<String, Vec<&str>> = HashMap::new();
        for o in self.entries.values().flat_map(|e| &e.outputs) {
            kept.entry(fold(&o.path)).or_default().push(&o.path);
        }
        let mut removed: Option<Folder> = None;
        let mut synced_to: BTreeSet<Vec<&str>> = BTreeSet::new();
        let mut synced_from: BTreeSet<Vec<&str>> = BTreeSet::new();
        let mut emptied: BTreeSet<Vec<&str>> = BTreeSet::new();
        let mut failed: Vec<(&str, String)> = Vec::new();
        let mut left: Vec<&str> = Vec::new();
        for path in &paths {
            let parts: Vec<&str> = path.split('/').collect();
            if !movable(&parts, &self.leaf) || seen.unknown_at(path) {
                continue;
            }
            let Some((name, dirs)) = parts.split_last() else {
                continue;
            };
            match self.remove_one(state, &mut removed, dirs, name, path, &kept) {
                Ok(Removal::Moved) => {
                    self.ctx.event(|| format!("remove {path}"));
                    synced_to.insert(dirs.to_vec());
                    synced_from.insert(dirs.to_vec());
                }
                Ok(Removal::Gone) => {}
                Ok(Removal::Kept) => continue,
                Ok(Removal::Left) => {
                    left.push(path.as_str());
                    continue;
                }
                Err(error) => {
                    failed.push((path, error));
                    continue;
                }
            }
            for depth in 2..=dirs.len() {
                emptied.insert(dirs[..depth].to_vec());
            }
        }
        if let Some(removed) = &removed {
            for dirs in synced_to.iter().rev() {
                let folder = open_dirs(removed, dirs)
                    .map_err(|e| format!("cannot open {}: {e}", removed.path().display()))?;
                if let Some(folder) = folder {
                    self.ctx.sync(&folder)?;
                }
            }
        }
        for dirs in synced_from.iter().rev() {
            match open_dirs(&self.ctx.out_root, dirs) {
                Ok(Some(folder)) => self.ctx.sync(&folder)?,
                Ok(None) => {}
                Err(e) => {
                    return Err(format!(
                        "cannot open {}: {e}",
                        self.ctx.out_root.path().display()
                    ));
                }
            }
        }
        // Deepest first; `remove_dir` leaves a folder with entries alone. Best effort: a
        // folder left behind holds no file a line names.
        let mut emptied: Vec<Vec<&str>> = emptied.into_iter().collect();
        emptied.sort_by_key(|dirs| std::cmp::Reverse(dirs.len()));
        for dirs in &emptied {
            let Some((name, parent)) = dirs.split_last() else {
                continue;
            };
            if let Ok(Some(parent)) = open_dirs(&self.ctx.out_root, parent)
                && parent.remove_dir(name).is_ok()
            {
                let _ = self.ctx.sync(&parent);
            }
        }
        if let Some(first) = left.first() {
            notes.push(format!(
                "{} removed outputs are no longer regular files and were left in place (first: \
                 {first})",
                left.len()
            ));
        }
        if let Some((first, error)) = failed.first() {
            for (path, _) in &failed {
                let back: Vec<String> = dropped
                    .values()
                    .filter(|e| e.outputs.iter().any(|o| o.path == *path))
                    .map(|e| e.address.clone())
                    .collect();
                for address in back {
                    if let Some(e) = dropped.remove(&address) {
                        self.entries.insert(address, e);
                    }
                }
            }
            notes.push(format!(
                "{} removed outputs could not be moved to {STATE_DIR}/{REMOVED_DIR} and stay in \
                 place with their journal lines, the next run tries again (first: {first}: \
                 {error})",
                failed.len()
            ));
        }
        Ok(())
    }

    /// Moves the output `name` in the folder `dirs` of the output root into the same place
    /// under `.rezzer/removed/` (made with its folders when needed, each new folder's parent
    /// synced). Never through a link. The error is the reason the output stays.
    fn remove_one(
        &self,
        state: &Folder,
        removed: &mut Option<Folder>,
        dirs: &[&str],
        name: &str,
        path: &str,
        kept: &HashMap<String, Vec<&str>>,
    ) -> Result<Removal, String> {
        let shown = |e: io::Error| e.to_string();
        let from = match open_dirs(&self.ctx.out_root, dirs) {
            Ok(Some(folder)) => folder,
            Ok(None) => return Ok(Removal::Gone),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Removal::Gone),
            Err(e) => return Err(shown(e)),
        };
        let meta = match from.meta(OsStr::new(name)).map_err(shown)? {
            None => return Ok(Removal::Gone),
            Some(meta) if meta.kind != EntryKind::File => return Ok(Removal::Left),
            Some(meta) => meta,
        };
        let same = kept.get(&fold(path)).is_some_and(|others| {
            others.iter().any(|other| {
                let parts: Vec<&str> = other.split('/').collect();
                let Some((other_name, other_dirs)) = parts.split_last() else {
                    return false;
                };
                matches!(
                    open_dirs(&self.ctx.out_root, other_dirs)
                        .ok()
                        .flatten()
                        .map(|f| f.meta(OsStr::new(other_name))),
                    Some(Ok(Some(m))) if same_file(&meta, &m)
                )
            })
        });
        if same {
            return Ok(Removal::Kept);
        }
        if removed.is_none() {
            let (folder, made) = sub_made(state, REMOVED_DIR).map_err(shown)?;
            if made {
                self.ctx.sync(state)?;
            }
            *removed = Some(folder);
        }
        let mut to: Option<Folder> = None;
        for d in dirs {
            let parent = to.as_ref().or(removed.as_ref()).expect("made above");
            let (next, made) = sub_made(parent, d).map_err(shown)?;
            if made {
                self.ctx.sync(parent)?;
            }
            to = Some(next);
        }
        let to = to.expect("an output path has a folder");
        move_aside(&from, name, &to).map_err(shown)?;
        Ok(Removal::Moved)
    }
}

/// The calling thread's side of the pool: gives the units to read one by one and journals
/// what the workers give back.
struct Feeder<'r, 'a, 'w> {
    run: &'r mut Run<'a>,
    todo: std::vec::IntoIter<&'w UnitItem>,
    /// Every output slot given to a worker in this run: two workers never write one name.
    slots: HashSet<(String, &'static str, String)>,
    /// The first error that stops the run.
    error: Option<String>,
    /// A journal write failed: no more lines are appended (one might be glued to a torn
    /// one); the units are read again on resume.
    journal_broken: bool,
    /// A cancel left units unread or cut one.
    stopped: bool,
}

impl Feeder<'_, '_, '_> {
    fn fail(&mut self, error: String) {
        self.run.ctx.halt.store(true, Ordering::SeqCst);
        self.error.get_or_insert(error);
    }

    fn journal(&mut self, result: Result<(), String>) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                self.journal_broken = true;
                self.fail(error);
                false
            }
        }
    }
}

impl<'w> Feed for Feeder<'_, '_, 'w> {
    type Job = Job<'w>;
    type Done = Done<'w>;

    fn next(&mut self) -> Option<Job<'w>> {
        if self.error.is_some() {
            return None;
        }
        if self.run.ctx.request.cancel.is_cancelled() {
            if self.todo.len() > 0 {
                self.stopped = true;
            }
            return None;
        }
        let item = self.todo.next()?;
        // `plan_names` gives distinct leaves and stems per level; a clash here is a bug, and
        // the run stops before two workers write one file.
        let stem = folder_stem(&item.leaf);
        if !self
            .slots
            .insert((item.parent.clone(), "file", item.leaf.clone()))
            || !self.slots.insert((item.parent.clone(), "folder", stem))
        {
            self.fail(format!(
                "two units of this run would write to the output of {}; the run stopped \
                 before either was written",
                item.address
            ));
            return None;
        }
        let title = self
            .run
            .titles
            .get(&item.parent)
            .cloned()
            .unwrap_or_else(|| item.parent.clone());
        Some(Job { item, title })
    }

    fn take(&mut self, done: Done<'w>) {
        match done {
            Done::Read(read) => {
                let ReadUnit {
                    entry,
                    completeness,
                    out,
                    created,
                } = *read;
                // A line that cannot be journalled leaves no file that no line names.
                let unclaimed = |out: Option<Folder>| {
                    if let Some(out) = &out {
                        remove_created(out, &created);
                    }
                };
                if self.journal_broken {
                    unclaimed(out);
                    return;
                }
                let recorded = self.run.record(entry);
                if !self.journal(recorded) {
                    unclaimed(out);
                    return;
                }
                let summary = &mut self.run.summary;
                summary.read += 1;
                match completeness {
                    Completeness::Complete => {}
                    Completeness::Partial => summary.partial += 1,
                    Completeness::Failed => summary.failed += 1,
                }
                self.run.ctx.opts.progress.update(|p| p.done += 1);
            }
            Done::NotRead(item, why) => {
                if self.journal_broken {
                    return;
                }
                let recorded = self.run.not_read(item, why);
                if self.journal(recorded) {
                    self.run.ctx.opts.progress.update(|p| p.done += 1);
                }
            }
            Done::Cut | Done::Skipped => self.stopped = true,
            Done::Stop(error) => self.fail(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_match_by_whole_segments() {
        assert!(at_or_under("src/sub", "src/sub"));
        assert!(at_or_under("src/sub/b.txt", "src/sub"));
        assert!(at_or_under("src/sub//x", "src/sub"));
        assert!(at_or_under("src/sub/b.txt.md", "src/sub"));
        assert!(!at_or_under("src/subway", "src/sub"));
        assert!(!at_or_under("src", "src/sub"));
    }

    #[test]
    fn only_plain_paths_in_the_own_run_folder_move() {
        let ok = |p: &str| movable(&p.split('/').collect::<Vec<_>>(), "src");
        assert!(ok("src/a.txt.md"));
        assert!(ok("src/sub/b.txt.assets/p.png"));
        for bad in [
            "src",
            "mail/k1.md",
            "src/../x.md",
            "src//a.txt.md",
            "/src/a.txt.md",
            "src/.rezzer/run.json",
            "src/.REZZER/run.json",
            "src/sub/../a.md",
            "src/./a.md",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number_before_its_extension() {
        assert_eq!(numbered("b.txt.md", 2), "b.txt (2).md");
        assert_eq!(numbered("notes", 3), "notes (3)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn names_that_one_file_system_may_merge_fold_to_one_key() {
        assert_eq!(fold("src/Report.pdf.md"), fold("src/report.pdf.md"));
        assert_eq!(fold("src/SUB/a.md"), fold("src/sub/a.md"));
        // NFD (e and a combining acute) against NFC.
        assert_eq!(fold("src/Cafe\u{301}.md"), fold("src/caf\u{e9}.md"));
        assert_ne!(fold("src/a b.md"), fold("src/a_b.md"));
    }

    fn meta_of(folder: &Folder, name: &str) -> Meta {
        folder.meta(OsStr::new(name)).unwrap().unwrap()
    }

    #[test]
    fn the_same_file_check_tells_links_from_copies() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("one.md"), "x").unwrap();
        std::fs::write(dir.path().join("copy.md"), "x").unwrap();
        std::fs::hard_link(dir.path().join("one.md"), dir.path().join("link.md")).unwrap();
        let folder = Folder::open(dir.path()).unwrap().unwrap();
        let one = meta_of(&folder, "one.md");
        assert!(same_file(&one, &meta_of(&folder, "link.md")));
        assert!(!same_file(&one, &meta_of(&folder, "copy.md")));
        // Without an inode number the two cannot be told apart: never move.
        let blind = Meta { ino: 0, ..one };
        assert!(same_file(&blind, &meta_of(&folder, "copy.md")));
    }

    /// `name` in `folder` and every numbered name from 2 to `last`.
    fn taken(folder: &std::path::Path, name: &str, last: u32) {
        std::fs::write(folder.join(name), "old").unwrap();
        for n in 2..=last {
            std::fs::write(folder.join(numbered(name, n)), "old").unwrap();
        }
    }

    #[test]
    fn the_copy_bound_holds_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let from_f = Folder::open(&from).unwrap().unwrap();
        let to_f = Folder::open(&to).unwrap().unwrap();
        // One name below the bound is free: the move takes the last number.
        taken(&to, "b.md", REMOVED_COPIES_MAX - 1);
        std::fs::write(from.join("b.md"), "new").unwrap();
        let got = move_aside(&from_f, "b.md", &to_f).unwrap();
        assert_eq!(got, numbered("b.md", REMOVED_COPIES_MAX));
        assert_eq!(std::fs::read_to_string(to.join(&got)).unwrap(), "new");
        // Every name up to the bound is taken: the move fails and the file stays.
        std::fs::write(from.join("b.md"), "newer").unwrap();
        let err = move_aside(&from_f, "b.md", &to_f).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(from.join("b.md")).unwrap(), "newer");
        assert_eq!(std::fs::read_to_string(to.join("b.md")).unwrap(), "old");
    }
}
