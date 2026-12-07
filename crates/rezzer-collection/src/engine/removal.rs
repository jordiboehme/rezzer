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
//! `Summary::shared_kept`. After the removals, a file there that no line of any journal names
//! (an orphan: left by a cut read or a crash) is moved the same way and counted as removed.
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
use crate::state::{RunStatus, STATE_DIR};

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
}

impl Others {
    fn held(why: String) -> Others {
        Others {
            named: HashSet::new(),
            hold: Some(why),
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
    /// in `shared_kept` and its line goes all the same. With `scan`, the orphans in the shared
    /// folders are moved after that (see [`Run::orphans`]).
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
        scan: bool,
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
        let outcomes = self.move_all(state, seen, &paths, &mut others)?;
        let stays = |path: &str| outcomes.get(path).is_some_and(Outcome::stays);
        let held = outcomes.values().filter(|o| **o == Outcome::Shared).count() as u64;
        self.summary.shared_kept += held;
        if let Some(why) = others
            .as_ref()
            .and_then(|o| o.hold.as_ref())
            .filter(|_| held > 0)
        {
            notes.push(format!(
                "{held} files in the shared folders {MAIL_DIR}/ and {ATTACHMENT_DIR}/ that no line \
                 of this run names any more stay in place, because {why}; a later run moves the \
                 ones that no journal names"
            ));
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
        if scan {
            self.orphans(state, seen, &mut others, notes)?;
        }
        Ok(())
    }

    /// Moves the orphans: the regular files in the shared folders that no line of this run (as
    /// it stands after the removals) and no line of another run names. They move like removed
    /// outputs and count as removed; while another run works or cannot be read they all stay,
    /// and the run says so. The scan is work bounded
    /// by the entries of the two folders: past `max_container_entries` entries or
    /// `max_walk_depth` levels nothing is moved and the run says so.
    fn orphans(
        &mut self,
        state: &Folder,
        seen: &Seen,
        others: &mut Option<Others>,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        if !SHARED_RULE {
            return Ok(());
        }
        let limits = &self.ctx.pipeline.config().limits;
        let files = match shared_files(
            &self.ctx.out_root,
            &self.leaf,
            limits.max_container_entries,
            limits.max_walk_depth,
        ) {
            Ok(files) => files,
            Err(why) => {
                notes.push(format!(
                    "the shared folders {MAIL_DIR}/ and {ATTACHMENT_DIR}/ were not searched for \
                     files that no journal names: {why}"
                ));
                return Ok(());
            }
        };
        let named: HashSet<&str> = self.entries.values().flat_map(Entry::named_paths).collect();
        let orphans: Vec<String> = files
            .into_iter()
            .filter(|p| !named.contains(p.as_str()))
            .collect();
        drop(named);
        if orphans.is_empty() {
            return Ok(());
        }
        let known = others.get_or_insert_with(|| self.others());
        if let Some(why) = &known.hold {
            // Without the other runs' journals an orphan cannot be told from a file another
            // run names, so none is counted as kept: the run only says it did not look.
            notes.push(format!(
                "files in the shared folders {MAIL_DIR}/ and {ATTACHMENT_DIR}/ that no journal \
                 names were not moved, because {why}; a later run moves them"
            ));
            return Ok(());
        }
        let orphans: Vec<String> = orphans
            .into_iter()
            .filter(|p| !known.named.contains(p))
            .collect();
        let outcomes = self.move_all(state, seen, &orphans, others)?;
        let mut stayed = Vec::new();
        for (path, outcome) in &outcomes {
            match outcome {
                Outcome::Moved => self.summary.removed += 1,
                Outcome::Stayed(why) => stayed.push(format!("{path} ({why})")),
                _ => {}
            }
        }
        if !stayed.is_empty() {
            notes.push(format!(
                "{} files in the shared folders that no journal names could not be moved to \
                 {STATE_DIR}/{REMOVED_DIR}; they stay in place, and the next run tries again: {}",
                stayed.len(),
                capped(&stayed)
            ));
        }
        Ok(())
    }

    /// Reads what the other runs of the output root say about the shared folders: their run
    /// files first (a run that is working, is a link, cannot be read or has the name of a shared
    /// folder holds every shared file), then their journals, each as navigation reads it (up to
    /// the lines its run file allows, at least `max_container_entries`). The lines read are
    /// counted work: each journal gives the event `journal <run> <lines read>`.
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
        for r in &runs {
            if SHARED_DIRS.iter().any(|d| r.name.eq_ignore_ascii_case(d)) {
                return Others::held(format!(
                    "the run folder {} has the name of a shared folder",
                    r.name
                ));
            }
            let why = match &r.file {
                _ if r.link => Some("is a link".to_string()),
                Err(why) => Some(format!("cannot be read ({why})")),
                Ok(f) if f.status == RunStatus::Running => Some("is running".to_string()),
                Ok(_) => None,
            };
            if let Some(why) = why {
                return Others::held(format!("the run {} {why}", r.name));
            }
        }
        let mut named = HashSet::new();
        for r in runs {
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
        Others { named, hold: None }
    }

    /// Moves every output of `paths` that may go, syncs the folders of the moves, removes the
    /// folders that left empty, and gives the outcome per path.
    fn move_all<'p>(
        &self,
        state: &Folder,
        seen: &Seen,
        paths: &'p [String],
        others: &mut Option<Others>,
    ) -> Result<BTreeMap<&'p str, Outcome>, String> {
        let blind = self.ctx.opts.hooks.no_file_identity;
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
                        candidates.push(Candidate { path, file, folder });
                        continue;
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

/// The regular files in the shared folders of `root` as output paths (`mail/...`), sorted.
/// Never through a link (a link there is left alone), never into a state folder, and not in
/// the run folder `leaf` should it carry a shared folder's name in another case. An error says
/// why the folders were not searched: one could not be read, or they hold more than
/// `max_entries` entries or nest deeper than `max_depth` levels.
fn shared_files(
    root: &Folder,
    leaf: &str,
    max_entries: u64,
    max_depth: u32,
) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut entries: u64 = 0;
    for top in SHARED_DIRS {
        if top.eq_ignore_ascii_case(leaf) {
            continue;
        }
        let folder = match root.sub(top, false) {
            Ok(folder) => folder,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{top}/ cannot be opened ({e})")),
        };
        let mut stack = vec![(folder, top.to_string(), 0u32)];
        while let Some((folder, path, depth)) = stack.pop() {
            let list = folder
                .entries()
                .map_err(|e| format!("{path}/ cannot be listed ({e})"))?;
            for (name, kind) in list {
                entries += 1;
                if entries > max_entries {
                    return Err(format!(
                        "they hold more than {max_entries} entries (max_container_entries)"
                    ));
                }
                let Some(name) = name.to_str().filter(|n| is_plain_component(OsStr::new(n))) else {
                    continue;
                };
                match kind {
                    EntryKind::File => found.push(format!("{path}/{name}")),
                    EntryKind::Dir if !name.eq_ignore_ascii_case(STATE_DIR) => {
                        if depth + 1 > max_depth {
                            return Err(format!(
                                "they nest deeper than {max_depth} levels (max_walk_depth)"
                            ));
                        }
                        let sub = folder
                            .sub(name, false)
                            .map_err(|e| format!("{path}/{name}/ cannot be opened ({e})"))?;
                        stack.push((sub, format!("{path}/{name}"), depth + 1));
                    }
                    _ => {}
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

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
