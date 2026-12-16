// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The removal step at the end of a run: outputs that no journal line names any more are moved
//! into `<run>/.rezzer/removed/<output path>`. Nothing is ever deleted.
//!
//! What is to go: the outputs of the lines the walk no longer gives, and the `pending` outputs
//! of the lines that stay (old outputs a unit read again did not write again). A line that
//! stops naming an output always names it in `pending`, in the same append, so the journal
//! never loses track of an output, whatever way a run ends.
//!
//! The shared folders `mail/` and `attachment/` of the output root hold the files of the mails
//! of every run in the root (folder plan Q16). A run moves a file there only when no other line
//! of its own journal and no line of another run's journal names it (that run's journal read as
//! navigation reads it, within its bound), and no other run is working or cannot be read: else
//! the file stays, the line that named it still goes, and the file is counted in
//! `Summary::shared_kept`. A file held back because another run works or cannot be read stays
//! recorded in the pending outputs of this run's root line, so a later run tries again.
//! A run that is working holds the lock of its state folder; a `run.json` that says running
//! with a free lock is a run that stopped without ending, which holds nothing.
//!
//! Only files a journal records move: a file in a shared folder that no journal names (one a
//! single-file conversion wrote, or one a crash left) stays. A mail read that leaves a shared
//! file behind records it in the run root's line (see the engine's `Feeder::record_left`).
//! Only a build with mail units (the `mail` feature) touches the shared folders.
//!
//! Whether an output is still kept is asked of the file system, never of a name rule: an
//! output to remove whose file identity (device, inode) is the identity of an output a line
//! keeps is the same file (a case-only rename on a case-insensitive file system) and stays.
//! Where the system gives no identity, nothing is moved: such an output stays with its line,
//! and every run says so.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::io;

use rezzer_pipeline::{ATTACHMENT_DIR, EntryKind, Folder, MAIL_DIR, Meta, is_plain_component};

use super::{Run, Seen, sub_made};
use crate::journal::{Entry, Journal, JournalKind, Output, removals};
use crate::nav::{load_run_journal, runs_in_root};
// Why a unit whose source is gone has a not-read line: written before its outputs move, so a
// crash after a move never leaves a unit line that a file with the old stamp would match. A
// level whose overview could not move keeps its line with this reason too.
use crate::overview::{REMOVED_WHY, is_removed_marker, removed_why};
use crate::state::{RunStatus, STATE_DIR, lock_held};

/// Whether the removal step moves files in the shared folders: only a build with mail units
/// writes there. Without it a path there is not this run's, as any path outside its folder.
const SHARED_RULE: bool = cfg!(feature = "mail");

/// The shared folders of the output root, as written.
const SHARED_DIRS: [&str; 2] = [MAIL_DIR, ATTACHMENT_DIR];

/// The folder in `.rezzer/` that removed outputs are moved into, by their output path.
pub(super) const REMOVED_DIR: &str = "removed";

/// The highest number a removed output gets in `.rezzer/removed/` when its name is taken there
/// (`b.txt (2).md` and so on). Every earlier copy is kept, so this many copies of one output
/// mean a file that keeps going and coming back; past it the move fails, the output stays with
/// its journal line, and the run says so. The bound keeps one move from trying names without
/// end on a file system that keeps saying the name is taken.
const REMOVED_COPIES_MAX: u32 = 1000;

/// The longest file name in bytes that the file systems Rezzer writes to take (ext4 and others
/// count 255 bytes, APFS and NTFS 255 characters, which is never fewer). A name the pipeline
/// made fits; with ` (<n>)` added it may not, so the stem is cut to make room.
const NAME_MAX_BYTES: usize = 255;

/// How many entries a list in the run's message shows before "and N more", as every capped
/// list of a run does.
const LIST_MAX: usize = 20;

/// Why an output stays: it is a link or a folder now, which Rezzer never follows or moves.
const NOT_A_FILE: &str = "not a regular file any more";

/// Why an output stays: without a file identity it cannot be told from an output a line keeps.
const NO_IDENTITY: &str = "this file system gives no file identity, so Rezzer cannot tell it \
                           from an output it keeps";

/// What became of one output to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Moved into `.rezzer/removed/`.
    Moved,
    /// Not there any more (a run that crashed after its move, a part the pipeline removed).
    Gone,
    /// The same file as an output a line keeps: it stays, only the stale name goes.
    Kept,
    /// Not Rezzer's to move: outside the run folder (Q16) or not a plain path.
    NotOurs,
    /// At or under a level whose contents are unknown: it waits, with its line.
    Wait,
    /// It stays, with its line, for this reason; the run says so and the next run tries again.
    Stayed(String),
    /// A file in a shared folder that another run's journal names, or that may not move while
    /// another run works or cannot be read: it stays, but the line that named it goes.
    Shared,
    /// A file in a shared folder whose bytes are not the ones its record names (another writer
    /// replaced it): it is not the file the record is about, so it stays and the record goes.
    Changed,
}

impl Outcome {
    fn stays(&self) -> bool {
        matches!(self, Outcome::Wait | Outcome::Stayed(_))
    }
}

/// An output that is there and may move.
struct Candidate<'p> {
    path: &'p str,
    file: (u64, u64),
    folder: (u64, u64),
}

/// A file's identity (device, inode); `None` where the system gives none (`blind` makes a test
/// see such a system).
fn identity(meta: &Meta, blind: bool) -> Option<(u64, u64)> {
    (!blind && meta.ino != 0).then_some((meta.dev, meta.ino))
}

/// The identities of the kept output files at `paths` (output paths relative to `root`) that
/// lie in a folder whose identity is in `folders`, never through a link. Only the folders of
/// outputs to remove are asked for, so a run stats only the kept outputs next to them. A kept
/// file without an identity cannot be the same file as an output to remove that has one (the
/// outputs without one never get this far, see `look`).
fn kept_identities<'a>(
    root: &Folder,
    paths: impl Iterator<Item = &'a str>,
    folders: &HashSet<(u64, u64)>,
    blind: bool,
) -> HashSet<(u64, u64)> {
    let mut by_dir: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for path in paths {
        if let Some((dir, name)) = path.rsplit_once('/') {
            by_dir.entry(dir).or_default().push(name);
        }
    }
    let mut kept = HashSet::new();
    for (dir, names) in by_dir {
        let dirs: Vec<&str> = dir.split('/').collect();
        let Ok(Some(folder)) = open_dirs(root, &dirs) else {
            continue;
        };
        let Some(id) = folder.self_meta().ok().and_then(|m| identity(&m, blind)) else {
            continue;
        };
        if !folders.contains(&id) {
            continue;
        }
        for name in names {
            let Ok(Some(meta)) = folder.meta(OsStr::new(name)) else {
                continue;
            };
            if let Some(file) = identity(&meta, blind) {
                kept.insert(file);
            }
        }
    }
    kept
}

/// Whether the output path `parts` may be moved into `.rezzer/removed/`: plain segments only
/// (no `..`, no empty segment, so never a `<level>//<name>` key), under this run's own folder
/// `leaf` (Q16), and never in its `.rezzer/` (in any case: the folder name is ASCII).
fn movable(parts: &[&str], leaf: &str) -> bool {
    parts.len() >= 2
        && parts.iter().all(|p| is_plain_component(OsStr::new(p)))
        && parts[0] == leaf
        && !parts[1].eq_ignore_ascii_case(STATE_DIR)
}

/// Whether the output path `parts` lies in a shared folder of the output root (`mail/` or
/// `attachment/`, as written) and may be moved by any run there: plain segments only, never a
/// state folder (in any case), and not the run folder `leaf` itself in another case. Never true
/// without the `mail` feature.
fn shared_path(parts: &[&str], leaf: &str) -> bool {
    SHARED_RULE
        && parts.len() >= 2
        && SHARED_DIRS.contains(&parts[0])
        && !parts[0].eq_ignore_ascii_case(leaf)
        && parts.iter().all(|p| is_plain_component(OsStr::new(p)))
        && !parts.iter().any(|p| p.eq_ignore_ascii_case(STATE_DIR))
}

/// What the other runs of the output root say about the shared folders.
#[derive(Debug, Default)]
struct Others {
    /// The shared paths that a line of another run's journal names (its outputs and pending
    /// outputs, see [`Entry::named_paths`]); a removed-file line names nothing here, its run
    /// wants those files gone too.
    named: HashSet<String>,
    /// Why no file in a shared folder may move now: another run is working, or cannot be read
    /// so what it names is not known.
    hold: Option<String>,
    /// The runs whose `run.json` says running while their lock is free: they stopped without
    /// ending and hold nothing, and the run names them.
    crashed: Vec<String>,
}

impl Others {
    fn held(why: String) -> Others {
        Others {
            named: HashSet::new(),
            hold: Some(why),
            crashed: Vec::new(),
        }
    }

    /// Whether the shared file `path` stays.
    fn keeps(&self, path: &str) -> bool {
        self.hold.is_some() || self.named.contains(path)
    }
}

/// The longest start of `text` that has at most `max` bytes and ends on a character boundary.
fn cut_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `name` with ` (<n>)` before its extension (`b.txt.md` gives `b.txt (2).md`), the stem cut
/// so that the name fits [`NAME_MAX_BYTES`].
fn numbered(name: &str, n: u32) -> String {
    let suffix = format!(" ({n})");
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    match NAME_MAX_BYTES.checked_sub(suffix.len() + ext.len()) {
        Some(room) => format!("{}{suffix}{ext}", cut_bytes(stem, room)),
        // An extension too long to keep: the number goes at the end of the cut name.
        None => format!("{}{suffix}", cut_bytes(name, NAME_MAX_BYTES - suffix.len())),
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
pub(super) fn open_dirs(root: &Folder, dirs: &[&str]) -> io::Result<Option<Folder>> {
    let mut folder: Option<Folder> = None;
    for d in dirs {
        folder = Some(folder.as_ref().unwrap_or(root).sub(d, false)?);
    }
    Ok(folder)
}

/// Whether the line `e` is about a unit (not a level, not a walk loss).
fn unit_keyed(e: &Entry) -> bool {
    e.kind != JournalKind::Level && !e.address.contains("//")
}

/// The outputs and pending outputs of `e`, one per path, sorted by path.
fn all_outputs(e: &Entry) -> Vec<Output> {
    let mut all: BTreeMap<&str, &Output> = BTreeMap::new();
    for o in e.outputs.iter().chain(&e.pending) {
        all.entry(o.path.as_str()).or_insert(o);
    }
    all.into_values().cloned().collect()
}

/// Why the outputs `left` stayed, each reason once, in path order.
fn reasons(left: &[Output], outcomes: &BTreeMap<&str, Outcome>) -> String {
    let mut seen = Vec::new();
    for o in left {
        let why = match outcomes.get(o.path.as_str()) {
            Some(Outcome::Stayed(why)) => why.clone(),
            _ => "its folder could not be read".to_string(),
        };
        if !seen.contains(&why) {
            seen.push(why);
        }
    }
    seen.join("; ")
}

/// An output that stays, with the reason.
fn describe(o: &Output, outcomes: &BTreeMap<&str, Outcome>) -> String {
    match outcomes.get(o.path.as_str()) {
        Some(Outcome::Stayed(why)) => format!("{} ({why})", o.path),
        _ => format!("{} (its folder could not be read)", o.path),
    }
}

/// Adds `note` to `notes` unless it is there: the end of a run may run the removal twice.
fn push_once(notes: &mut Vec<String>, note: String) {
    if !notes.contains(&note) {
        notes.push(note);
    }
}

/// `items` joined with `, `, at most [`LIST_MAX`] of them, then "and N more".
pub(super) fn capped(items: &[String]) -> String {
    let mut text = items
        .iter()
        .take(LIST_MAX)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > LIST_MAX {
        text.push_str(&format!(" and {} more", items.len() - LIST_MAX));
    }
    text
}

impl Run<'_> {
    /// The not-read line of a unit whose source is gone, naming `pending` as the outputs still
    /// to move.
    fn removed_marker(&self, e: &Entry, pending: Vec<Output>) -> Entry {
        let mut marker = self.ctx.entry(
            JournalKind::NotRead,
            e.address.clone(),
            e.parent.clone(),
            e.source.clone(),
        );
        marker.what = Some("file".to_string());
        marker.why = Some(REMOVED_WHY.to_string());
        marker.pending = pending;
        marker
    }

    /// Moves the outputs of the `dropped` lines and the pending outputs of the lines that stay
    /// into `.rezzer/removed/`, then removes the folders that left empty, and sets the lines
    /// the caller compacts: a pending list keeps only what stayed, a dropped unit with outputs
    /// that stayed keeps a not-read line naming them. Counts the units whose outputs are all
    /// away now (once: their line goes) and adds the run's notes.
    ///
    /// A file in a shared folder goes only as the module docs say; one that stays is counted
    /// in `shared_kept` (once per run) and its line goes all the same.
    ///
    /// Crash safety: each dropped unit first gets its not-read line (synced). The moves are
    /// synced (both folders) before the caller compacts. A crash leaves either a line and the
    /// file in place, or a line and the file in `removed/`; the next run finds it gone and
    /// drops the line.
    pub(super) fn remove(
        &mut self,
        state: &Folder,
        seen: &Seen,
        journal: &mut Journal,
        dropped: BTreeMap<String, Entry>,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        let journal_error = |e: io::Error| format!("cannot write the journal: {e}");
        // What is to go, as `outputs` of a map `removals` compares with the lines that stay.
        let mut gone: BTreeMap<String, Entry> = BTreeMap::new();
        for (address, e) in &dropped {
            let mut g = e.clone();
            g.outputs = all_outputs(e);
            gone.insert(address.clone(), g);
        }
        for (address, e) in self.entries.iter().filter(|(_, e)| !e.pending.is_empty()) {
            let mut g = e.clone();
            g.outputs = e.pending.clone();
            gone.insert(address.clone(), g);
        }
        let paths = removals(&gone, &self.entries);
        // The hash (and size, when recorded) each record gives a file: a shared file moves
        // only while it still has them.
        let mut shas: BTreeMap<String, Recorded> = BTreeMap::new();
        for o in gone.values().flat_map(|e| &e.outputs) {
            if !o.sha256.is_empty() {
                shas.entry(o.path.clone())
                    .or_insert_with(|| (o.sha256.clone(), o.size));
            }
        }
        drop(gone);
        if !paths.is_empty() {
            for e in dropped.values().filter(|e| unit_keyed(e)) {
                let marker = self.removed_marker(e, all_outputs(e));
                // A line that is such a marker already (its move failed before, and its `why`
                // carries that reason) stays as it is: an append would rewrite the journal on
                // every run while the move keeps failing.
                let same = marker == *e
                    || (is_removed_marker(e) && {
                        let mut m = marker.clone();
                        m.why.clone_from(&e.why);
                        m == *e
                    });
                if marker.pending.is_empty() || same {
                    continue;
                }
                journal.append(&marker).map_err(journal_error)?;
            }
            journal.finish().map_err(journal_error)?;
        }
        // What the other runs of the output root say, read once and only when a file in a
        // shared folder is to go.
        let mut others: Option<Others> = None;
        let outcomes = self.move_all(state, seen, &paths, &shas, &mut others)?;
        let stays = |path: &str| outcomes.get(path).is_some_and(Outcome::stays);
        let shared: Vec<&str> = outcomes
            .iter()
            .filter(|(_, o)| **o == Outcome::Shared)
            .map(|(p, _)| *p)
            .collect();
        for path in &shared {
            if self.shared_counted.insert((*path).to_string()) {
                self.summary.shared_kept += 1;
            }
        }
        let hold = others.as_ref().and_then(|o| o.hold.clone());
        if let Some(why) = hold.as_ref().filter(|_| !shared.is_empty()) {
            push_once(
                notes,
                format!(
                    "{} files in the shared folders {MAIL_DIR}/ and {ATTACHMENT_DIR}/ that no \
                     line of this run names any more stay in place, because {why}; they stay \
                     recorded, and a later run moves the ones that no journal names",
                    shared.len()
                ),
            );
        }
        for name in others.iter().flat_map(|o| &o.crashed) {
            push_once(
                notes,
                format!(
                    "the run {name} says it is running, but no process holds its lock: it \
                     stopped without ending, so it holds no shared file"
                ),
            );
        }

        // The lines that stay keep only the pending outputs that stayed.
        let mut stale = Vec::new();
        for e in self.entries.values_mut().filter(|e| !e.pending.is_empty()) {
            e.pending.retain(|o| stays(&o.path));
            // The line of a removed file names its stuck outputs in the note about removed
            // files; it is no file read again.
            if is_removed_marker(e) {
                continue;
            }
            for o in &e.pending {
                if let Some(Outcome::Stayed(why)) = outcomes.get(o.path.as_str()) {
                    stale.push(format!("{} ({why})", o.path));
                }
            }
        }
        // A shared file held back by another run stays recorded in the run root's line, so a
        // later run moves it when no journal names it any more.
        if hold.is_some()
            && !shared.is_empty()
            && let Some(root) = self.entries.get_mut(&self.leaf)
        {
            for path in &shared {
                if !root.pending.iter().any(|o| o.path == *path) {
                    let (sha256, size) = shas.get(*path).cloned().unwrap_or_default();
                    root.pending.push(Output {
                        path: (*path).to_string(),
                        sha256,
                        size,
                    });
                }
            }
            root.pending.sort_by(|a, b| a.path.cmp(&b.path));
        }
        // A dropped unit whose outputs did not all go keeps a not-read line naming them, so a
        // file that comes back is read again and the next run tries the rest.
        let mut partly = Vec::new();
        let mut levels_left = Vec::new();
        let mut hidden = 0;
        for (address, e) in dropped {
            let all = all_outputs(&e);
            if seen.hidden.contains(&e.source) {
                hidden += all
                    .iter()
                    .filter(|o| outcomes.get(o.path.as_str()) == Some(&Outcome::Moved))
                    .count();
            }
            let left: Vec<Output> = all.iter().filter(|o| stays(&o.path)).cloned().collect();
            if !unit_keyed(&e) {
                // A level whose overview could not move keeps its line, naming the overview as
                // pending, so the next run tries again. The line counts nowhere (see
                // `crate::overview`) and a level that comes back takes its overview again.
                if e.kind == JournalKind::Level && !left.is_empty() {
                    levels_left.extend(left.iter().map(|o| describe(o, &outcomes)));
                    let mut marker = e;
                    marker.outputs = Vec::new();
                    marker.pending = left;
                    marker.why = Some(removed_why(Some(&reasons(&marker.pending, &outcomes))));
                    self.entries.insert(address, marker);
                }
                continue;
            }
            if left.is_empty() {
                // Counted once its outputs are all away: a run that crashed or kept some
                // leaves the count to the run that finishes it.
                self.summary.removed += 1;
                continue;
            }
            let moved: Vec<&str> = all
                .iter()
                .filter(|o| outcomes.get(o.path.as_str()) == Some(&Outcome::Moved))
                .map(|o| o.path.as_str())
                .collect();
            let stayed: Vec<String> = left.iter().map(|o| describe(o, &outcomes)).collect();
            let moved = if moved.is_empty() {
                "moved none".to_string()
            } else {
                format!("moved {}", moved.join(", "))
            };
            partly.push(format!("{address}: {moved}; stayed {}", stayed.join(", ")));
            let mut marker = self.removed_marker(&e, left);
            marker.why = Some(removed_why(Some(&reasons(&marker.pending, &outcomes))));
            self.entries.insert(address, marker);
        }
        if !partly.is_empty() {
            notes.push(format!(
                "{} removed files have outputs that could not be moved to {STATE_DIR}/{REMOVED_DIR}; \
                 they stay in place with a journal line, and the next run tries again: {}",
                partly.len(),
                capped(&partly)
            ));
        }
        if !levels_left.is_empty() {
            notes.push(format!(
                "{} overviews of removed folders could not be moved to \
                 {STATE_DIR}/{REMOVED_DIR}; they stay in place with a journal line, and the next \
                 run tries again: {}",
                levels_left.len(),
                capped(&levels_left)
            ));
        }
        if !stale.is_empty() {
            notes.push(format!(
                "{} old outputs of files read again could not be moved to \
                 {STATE_DIR}/{REMOVED_DIR}; they stay in place with a journal line, and the next \
                 run tries again: {}",
                stale.len(),
                capped(&stale)
            ));
        }
        if hidden > 0 {
            notes.push(format!(
                "{hidden} outputs of hidden files were moved to {STATE_DIR}/{REMOVED_DIR}, because \
                 this run does not read hidden files (use --include-hidden to read them)"
            ));
        }
        Ok(())
    }

    /// Reads what the other runs of the output root say about the shared folders. First what
    /// holds every shared file: a run folder with a shared folder's name, a link, a run whose
    /// lock is held (it is working, or starting before it stored `run.json`), a lock that cannot
    /// be checked, a `run.json` that cannot be read. A `run.json` that says running with a free
    /// lock is a run that stopped without ending: it holds nothing and is named. Then each
    /// journal, as navigation reads it (up to the lines its run file allows, at least
    /// `max_container_entries`); one that cannot be read, has a line over the line bound or more
    /// lines than its run file allows holds too, since what it names is not known. The lines
    /// read are counted work: each journal gives the event `journal <run> <lines read>`.
    fn others(&self) -> Others {
        let root = &self.ctx.out_root;
        let floor = self.ctx.pipeline.config().limits.max_container_entries;
        let runs = match runs_in_root(root) {
            Ok(runs) => runs,
            Err(e) => {
                return Others::held(format!("the output folder could not be listed ({e})"));
            }
        };
        let runs: Vec<_> = runs.iter().filter(|r| r.name != self.leaf).collect();
        let mut crashed = Vec::new();
        let mut journals = Vec::new();
        for r in runs {
            if SHARED_DIRS.iter().any(|d| r.name.eq_ignore_ascii_case(d)) {
                return Others::held(format!(
                    "the run folder {} has the name of a shared folder",
                    r.name
                ));
            }
            if r.link {
                return Others::held(format!("the run {} is a link", r.name));
            }
            let held = root
                .sub(&r.name, false)
                .and_then(|run| run.sub(STATE_DIR, false))
                .and_then(|state| lock_held(&state));
            let why = match (held, &r.file) {
                (Err(e), _) => Some(format!("cannot be checked for a lock ({e})")),
                (Ok(true), _) if r.fresh => Some("is starting".to_string()),
                (Ok(true), _) => Some("is running".to_string()),
                (Ok(false), _) if r.fresh => continue,
                (Ok(false), Err(why)) => Some(format!("cannot be read ({why})")),
                (Ok(false), Ok(f)) => {
                    if f.status == RunStatus::Running {
                        crashed.push(r.name.clone());
                    }
                    None
                }
            };
            if let Some(why) = why {
                return Others::held(format!("the run {} {why}", r.name));
            }
            journals.push(r);
        }
        let mut named = HashSet::new();
        for r in journals {
            let loaded = match load_run_journal(root, r, floor) {
                Ok(loaded) => loaded,
                Err(e) => {
                    return Others::held(format!(
                        "the journal of the run {} cannot be read ({e})",
                        r.name
                    ));
                }
            };
            self.ctx
                .event(|| format!("journal {} {}", r.name, loaded.lines_read));
            if loaded.lines_too_long > 0 {
                return Others::held(format!(
                    "the journal of the run {} has a line longer than Rezzer reads",
                    r.name
                ));
            }
            if loaded.cut {
                return Others::held(format!(
                    "the journal of the run {} has more lines than its run file allows",
                    r.name
                ));
            }
            for e in loaded.loaded.entries.values() {
                if is_removed_marker(e) {
                    continue;
                }
                for path in e.named_paths() {
                    let parts: Vec<&str> = path.split('/').collect();
                    if shared_path(&parts, &self.leaf) {
                        named.insert(path.to_string());
                    }
                }
            }
        }
        Others {
            named,
            hold: None,
            crashed,
        }
    }

    /// Moves every output of `paths` that may go, syncs the folders of the moves, removes the
    /// folders that left empty, and gives the outcome per path.
    fn move_all<'p>(
        &self,
        state: &Folder,
        seen: &Seen,
        paths: &'p [String],
        shas: &BTreeMap<String, Recorded>,
        others: &mut Option<Others>,
    ) -> Result<BTreeMap<&'p str, Outcome>, String> {
        let blind = self.ctx.opts.hooks.no_file_identity;
        // A recorded shared file is a file Rezzer wrote from one source file, so it is never
        // larger than the largest file a run reads: its hash is read at most that far.
        let cap = self.ctx.pipeline.config().limits.max_file_bytes;
        let out_root = &self.ctx.out_root;
        let mut outcomes: BTreeMap<&str, Outcome> = BTreeMap::new();
        let mut candidates = Vec::new();
        for path in paths {
            let parts: Vec<&str> = path.split('/').collect();
            let shared = shared_path(&parts, &self.leaf);
            let outcome = if !shared && !movable(&parts, &self.leaf) {
                Outcome::NotOurs
            } else if seen.unknown_at(path) {
                Outcome::Wait
            } else {
                let (name, dirs) = parts.split_last().expect("a movable path has a folder");
                match look(out_root, dirs, name, blind) {
                    Ok(Ok(_))
                        if shared && others.get_or_insert_with(|| self.others()).keeps(path) =>
                    {
                        Outcome::Shared
                    }
                    Ok(Ok((file, folder))) => {
                        // A recorded shared file moves only while it is the recorded file. With
                        // a recorded size, a file of another size is not, without a hash, and
                        // the hash reads no more than that size.
                        let check =
                            shas.get(path.as_str())
                                .filter(|_| shared)
                                .map(|(sha, size)| {
                                    (
                                        sha,
                                        file_sha(
                                            out_root,
                                            dirs,
                                            name,
                                            size.unwrap_or(cap),
                                            size.is_some(),
                                        ),
                                    )
                                });
                        match check {
                            Some((_, Err(e))) => Outcome::Stayed(format!(
                                "cannot check it is the recorded file ({e})"
                            )),
                            Some((sha, Ok(now))) if now.as_deref() != Some(sha.as_str()) => {
                                Outcome::Changed
                            }
                            _ => {
                                candidates.push(Candidate { path, file, folder });
                                continue;
                            }
                        }
                    }
                    Ok(Err(outcome)) => outcome,
                    Err(e) => Outcome::Stayed(e.to_string()),
                }
            };
            outcomes.insert(path, outcome);
        }
        if candidates.is_empty() {
            return Ok(outcomes);
        }
        let folders: HashSet<(u64, u64)> = candidates.iter().map(|c| c.folder).collect();
        // The files another run names are kept too: one of them may be an output to remove
        // under another name (letter case) on this file system.
        let elsewhere = others
            .iter()
            .flat_map(|o| o.named.iter().map(String::as_str));
        let kept = kept_identities(
            out_root,
            self.entries
                .values()
                .flat_map(|e| e.outputs.iter().map(|o| o.path.as_str()))
                .chain(elsewhere),
            &folders,
            blind,
        );
        let mut removed: Option<Folder> = None;
        let mut synced: BTreeSet<Vec<&str>> = BTreeSet::new();
        for c in candidates {
            let outcome = if kept.contains(&c.file) {
                Outcome::Kept
            } else {
                let parts: Vec<&str> = c.path.split('/').collect();
                let (name, dirs) = parts.split_last().expect("a movable path has a folder");
                match self.move_one(state, &mut removed, dirs, name) {
                    Ok(()) => {
                        self.ctx.event(|| format!("remove {}", c.path));
                        synced.insert(dirs.to_vec());
                        Outcome::Moved
                    }
                    Err(error) => Outcome::Stayed(error),
                }
            };
            outcomes.insert(c.path, outcome);
        }
        // The moves are durable before the caller compacts: the folders they went into, then
        // the folders they left.
        if let Some(removed) = &removed {
            for dirs in synced.iter().rev() {
                let folder = open_dirs(removed, dirs)
                    .map_err(|e| format!("cannot open {}: {e}", removed.path().display()))?;
                if let Some(folder) = folder {
                    self.ctx.sync(&folder)?;
                }
            }
        }
        for dirs in synced.iter().rev() {
            match open_dirs(out_root, dirs) {
                Ok(Some(folder)) => self.ctx.sync(&folder)?,
                Ok(None) => {}
                Err(e) => {
                    return Err(format!("cannot open {}: {e}", out_root.path().display()));
                }
            }
        }
        self.remove_emptied(&outcomes);
        Ok(outcomes)
    }

    /// Removes the folders that moves (and outputs found gone) left empty, deepest first, never
    /// the run folder. Best effort: a folder left behind holds no file a line names, and
    /// `remove_dir` leaves a folder with entries alone.
    fn remove_emptied(&self, outcomes: &BTreeMap<&str, Outcome>) {
        let mut emptied: BTreeSet<Vec<&str>> = BTreeSet::new();
        for (path, outcome) in outcomes {
            if !matches!(outcome, Outcome::Moved | Outcome::Gone) {
                continue;
            }
            let parts: Vec<&str> = path.split('/').collect();
            let dirs = &parts[..parts.len() - 1];
            for depth in 2..=dirs.len() {
                emptied.insert(dirs[..depth].to_vec());
            }
        }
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
    }

    /// Moves the output `name` in the folder `dirs` of the output root into the same place
    /// under `.rezzer/removed/` (made with its folders when needed, each new folder's parent
    /// synced). Never through a link. The error is the reason the output stays.
    fn move_one(
        &self,
        state: &Folder,
        removed: &mut Option<Folder>,
        dirs: &[&str],
        name: &str,
    ) -> Result<(), String> {
        let shown = |e: io::Error| e.to_string();
        let from = open_dirs(&self.ctx.out_root, dirs)
            .map_err(shown)?
            .ok_or_else(|| "its folder is gone".to_string())?;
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
        Ok(())
    }
}

/// The SHA-256 (lower case hex) of the file `name` in the folder `dirs` of `root`, read never
/// through a link; `None` when the file has more than `cap` bytes, which the recorded file
/// cannot have (so it differs), or, with `exact` (`cap` is the recorded size), any other
/// number of bytes: then nothing is read. The work is at most `cap + 1` bytes, read only for a
/// recorded shared file about to move. A record of an older Rezzer holds no size: then `cap`
/// is the most bytes such a file can have.
fn file_sha(
    root: &Folder,
    dirs: &[&str],
    name: &str,
    cap: u64,
    exact: bool,
) -> io::Result<Option<String>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let folder = open_dirs(root, dirs)?;
    let file = folder
        .as_ref()
        .unwrap_or(root)
        .open_file(OsStr::new(name))?
        .ok_or_else(|| io::Error::other(NOT_A_FILE))?;
    let len = file.metadata()?.len();
    if len > cap || (exact && len != cap) {
        return Ok(None);
    }
    count_recorded_hash();
    let mut hasher = Sha256::new();
    // One byte past the cap tells a file that grew since its length was read.
    let mut reader = io::BufReader::new(file.take(cap.saturating_add(1)));
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > cap {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
    }
    Ok(Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

#[cfg(debug_assertions)]
thread_local! {
    static RECORDED_HASHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one hash of a recorded shared file on this thread.
fn count_recorded_hash() {
    #[cfg(debug_assertions)]
    RECORDED_HASHES.with(|n| n.set(n.get().saturating_add(1)));
}

/// How many recorded shared files the removal steps of this thread hashed so far to check they
/// are the files their records name; `None` in a release build, which does not count them. A
/// test reads it before and after a run.
pub fn recorded_hashes() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(RECORDED_HASHES.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The hash and, when the record has it, the size a record gives a shared file.
type Recorded = (String, Option<u64>);

/// The identities of an output that may move and of its folder.
type Ids = ((u64, u64), (u64, u64));

/// Looks at the output `name` in the folder `dirs` of `root`, never through a link: its file
/// and folder identities when it may move, else its outcome.
fn look(root: &Folder, dirs: &[&str], name: &str, blind: bool) -> io::Result<Result<Ids, Outcome>> {
    let folder = match open_dirs(root, dirs) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Ok(Err(Outcome::Gone)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(Outcome::Gone)),
        Err(e) => return Err(e),
    };
    let meta = match folder.meta(OsStr::new(name))? {
        None => return Ok(Err(Outcome::Gone)),
        Some(meta) if meta.kind != EntryKind::File => {
            return Ok(Err(Outcome::Stayed(NOT_A_FILE.to_string())));
        }
        Some(meta) => meta,
    };
    let folder_id = folder.self_meta().ok().and_then(|m| identity(&m, blind));
    match (identity(&meta, blind), folder_id) {
        (Some(file), Some(folder)) => Ok(Ok((file, folder))),
        _ => Ok(Err(Outcome::Stayed(NO_IDENTITY.to_string()))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::at_or_under as under;
    use super::*;

    #[test]
    fn levels_match_by_whole_segments() {
        assert!(under("src/sub", "src/sub"));
        assert!(under("src/sub/b.txt", "src/sub"));
        assert!(under("src/sub//x", "src/sub"));
        assert!(!under("src/subway", "src/sub"));
        assert!(!under("src", "src/sub"));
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
    fn shared_paths_are_plain_paths_in_mail_or_attachment() {
        let ok = |p: &str| shared_path(&p.split('/').collect::<Vec<_>>(), "src");
        assert_eq!(ok("mail/k1.md"), SHARED_RULE);
        assert_eq!(ok("attachment/k.assets/p.png"), SHARED_RULE);
        for bad in [
            "mail",
            "Mail/k1.md",
            "ATTACHMENT/k.md",
            "mailbox/k.md",
            "src/a.txt.md",
            "mail/../x.md",
            "mail//k.md",
            "mail/.rezzer/run.json",
            "attachment/x/.REZZER/y.md",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        // A run folder named like a shared folder in another case is that run's, not shared.
        assert!(!shared_path(&["mail", "k.md"], "Mail"));
    }

    /// The hash of a recorded shared file is read up to the bytes the file can have plus one:
    /// a longer file is not the recorded one (`None`), without reading it to its end.
    #[test]
    fn a_file_hash_is_read_only_up_to_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f"), b"0123456789").unwrap();
        let root = Folder::open(dir.path()).unwrap().unwrap();
        let whole = file_sha(&root, &[], "f", 10, false).unwrap();
        assert_eq!(whole.as_deref().map(str::len), Some(64));
        assert_eq!(file_sha(&root, &[], "f", 11, false).unwrap(), whole);
        assert_eq!(file_sha(&root, &[], "f", 9, false).unwrap(), None);
        assert_eq!(file_sha(&root, &[], "f", 0, false).unwrap(), None);
        // A recorded size: only that size is the recorded file, and another is not hashed.
        let before = recorded_hashes().unwrap();
        assert_eq!(file_sha(&root, &[], "f", 10, true).unwrap(), whole);
        assert_eq!(file_sha(&root, &[], "f", 11, true).unwrap(), None);
        assert_eq!(file_sha(&root, &[], "f", 9, true).unwrap(), None);
        assert_eq!(recorded_hashes().unwrap() - before, 1);
    }

    #[test]
    fn a_taken_name_gets_a_number_before_its_extension() {
        assert_eq!(numbered("b.txt.md", 2), "b.txt (2).md");
        assert_eq!(numbered("notes", 3), "notes (3)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn a_numbered_name_fits_the_name_limit_both_ways() {
        // Room to spare: the stem stays whole.
        let short = format!("{}.md", "a".repeat(NAME_MAX_BYTES - 3 - " (2)".len()));
        assert_eq!(
            numbered(&short, 2),
            format!("{} (2).md", "a".repeat(NAME_MAX_BYTES - 3 - " (2)".len()))
        );
        assert_eq!(numbered(&short, 2).len(), NAME_MAX_BYTES);
        // One byte more: the stem is cut by one.
        let long = format!("{}.md", "a".repeat(NAME_MAX_BYTES - 2 - " (2)".len()));
        let got = numbered(&long, 2);
        assert_eq!(got.len(), NAME_MAX_BYTES);
        assert!(got.ends_with("a (2).md"), "{got}");
        // Cut on a character boundary (each of these takes 3 bytes).
        let wide = format!("{}.md", "\u{20ac}".repeat(84));
        let got = numbered(&wide, 1000);
        assert!(got.len() <= NAME_MAX_BYTES, "{}", got.len());
        assert!(got.ends_with("\u{20ac} (1000).md"), "{got}");
        // An extension too long to keep.
        let ext = format!("a.{}", "b".repeat(NAME_MAX_BYTES));
        assert!(numbered(&ext, 7).len() <= NAME_MAX_BYTES);
        assert!(numbered(&ext, 7).ends_with(" (7)"));
    }

    #[test]
    fn a_long_name_still_moves_aside_when_taken() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let name = format!("{}.md", "a".repeat(NAME_MAX_BYTES - 3));
        std::fs::write(to.join(&name), "old").unwrap();
        std::fs::write(from.join(&name), "new").unwrap();
        let from_f = Folder::open(&from).unwrap().unwrap();
        let to_f = Folder::open(&to).unwrap().unwrap();
        let got = move_aside(&from_f, &name, &to_f).unwrap();
        assert_eq!(got, numbered(&name, 2));
        assert_eq!(std::fs::read_to_string(to.join(&got)).unwrap(), "new");
    }

    #[test]
    fn no_identity_means_no_move() {
        let meta = Meta {
            kind: EntryKind::File,
            symlink: false,
            size: 1,
            modified_ns: 0,
            dev: 7,
            ino: 0,
        };
        assert_eq!(identity(&meta, false), None);
        let meta = Meta { ino: 9, ..meta };
        assert_eq!(identity(&meta, false), Some((7, 9)));
        assert_eq!(identity(&meta, true), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_kept_identities_tell_links_from_copies() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("run/d");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("one.md"), "x").unwrap();
        std::fs::write(d.join("copy.md"), "x").unwrap();
        std::fs::hard_link(d.join("one.md"), d.join("link.md")).unwrap();
        let root = Folder::open(dir.path()).unwrap().unwrap();
        let folder = Folder::open(&d).unwrap().unwrap();
        let id = |name: &str| identity(&folder.meta(OsStr::new(name)).unwrap().unwrap(), false);
        let d_id = identity(&folder.self_meta().unwrap(), false).unwrap();
        let kept = kept_identities(
            &root,
            ["run/d/one.md"].into_iter(),
            &HashSet::from([d_id]),
            false,
        );
        assert!(kept.contains(&id("link.md").unwrap()));
        assert!(!kept.contains(&id("copy.md").unwrap()));
        // Only the folders asked for are looked at.
        let other = kept_identities(&root, ["run/d/one.md"].into_iter(), &HashSet::new(), false);
        assert!(other.is_empty());
        // Without identities nothing is found to keep (`look` keeps such outputs in place).
        let blind = kept_identities(&root, ["run/d/one.md"].into_iter(), &HashSet::new(), true);
        assert!(blind.is_empty());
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
