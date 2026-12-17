// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Overview, list and read over a converted collection (the output folder of one or more
//! folder runs).
//!
//! An address is `/`-separated plain names: the run folder, then the levels and the unit
//! below it (`run/sub/b`), or a part of a unit (its output path without `.md`). Every
//! segment must be one plain path component, so an address never leaves the output folder.
//! Files are reached from the output root one segment at a time without following a
//! symlink, so a link someone planted reads no byte.
//!
//! Children come from the journal's `parent` field, not from a folder scan, so a level can
//! list documents that live elsewhere (mail documents in `mail/`). The order is by address
//! bytes, but a list puts the mails of a level after its other children, by date. A copy of a
//! mail that was not read (`same_as`) lists in its own level and reads the read copy's document.
//!
//! The output folder and its journal may have been changed by someone else. A journal entry
//! whose address, parent or outputs are not plain paths is skipped and counted, never
//! followed. A journal is read once per call and only up to the lines its run file says it may
//! hold, at least `max_container_entries`; when there is more, the list, the overview and the
//! read say so, never silently. The number of lines read is the counted work
//! ([`Nav::entries_read`]).
//!
//! A page of a list holds [`PAGE_ITEMS`] items. The spec names `page_items` as a setting; it
//! stays a constant in 0.2.0.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rezzer_limits::Limits;
use rezzer_pipeline::{EntryKind, Folder, is_plain_component, parts_folder};
use rezzer_render::render_level_overview;
use serde::Serialize;

use crate::journal::{BoundedLoad, Entry, JournalKind, load_bounded};
use crate::overview::{
    OVERVIEW_FILE, PAGE_ITEMS, THREADS_DIR, child_page, facts, is_removed_marker, not_read_pages,
};
use crate::state::{RUN_FILE, RunFile, RunStatus, STATE_DIR};

/// What is said wherever a journal was not read to its end.
pub const JOURNAL_CUT_WHY: &str = "the journal has more entries than the limit; they were not read";

/// The longest journal line read; a longer one is skipped and counted as not read.
const JOURNAL_LINE_MAX: usize = 4 * 1024 * 1024;
/// The largest file read for one `read` call.
const READ_MAX: u64 = 256 * 1024 * 1024;

/// Why an overview, a list or a read failed. Each message names the address and says what to
/// do.
#[derive(Debug, thiserror::Error)]
pub enum NavError {
    /// The output folder does not exist or cannot be opened.
    #[error("{} cannot be opened as an output folder ({why}); give the folder a Rezzer run wrote into", path.display())]
    Output {
        /// The output folder.
        path: PathBuf,
        /// What went wrong.
        why: String,
    },
    /// The output folder holds no run.
    #[error(
        "{} holds no converted run; give the output folder a Rezzer folder run wrote into",
        path.display()
    )]
    NoRuns {
        /// The output folder.
        path: PathBuf,
    },
    /// The address is not a path inside the output.
    #[error("the address {address:?} is not valid: {why}; use an address from a list")]
    BadAddress {
        /// The address as given.
        address: String,
        /// Why it is refused.
        why: String,
    },
    /// Nothing is at the address.
    #[error("nothing is at {address:?}; list the level above it to see its addresses{hint}")]
    NotFound {
        /// The address.
        address: String,
        /// What exists, when known (starts with `: `), else empty.
        hint: String,
    },
    /// The address is of another kind than the call needs.
    #[error("{address:?} is {is}; {advice}")]
    WrongKind {
        /// The address.
        address: String,
        /// What it is.
        is: &'static str,
        /// What to do instead.
        advice: &'static str,
    },
    /// The page is not there.
    #[error("{}", page_message(.address, *.page, *.pages))]
    PageOutOfRange {
        /// The address.
        address: String,
        /// The page asked for.
        page: usize,
        /// How many pages there are.
        pages: usize,
    },
    /// The run folder is a link.
    #[error(
        "the run {run:?} is a link (its folder or its state folder), and Rezzer does not follow links; give the real folder as the output folder"
    )]
    Link {
        /// The run folder name.
        run: String,
    },
    /// The run's state cannot be read.
    #[error("the run {run:?} cannot be read: {why}; convert the source again to rebuild it")]
    Run {
        /// The run folder name.
        run: String,
        /// What went wrong.
        why: String,
    },
    /// The unit has no output file.
    #[error(
        "{address:?} was not converted ({why}); read {pages:?} for what was not read in its run"
    )]
    NotConverted {
        /// The address.
        address: String,
        /// The journal's reason.
        why: String,
        /// The address of the run's first not-read page.
        pages: String,
    },
    /// The address is not in the part of the journal that was read.
    #[error(
        "{address:?} is not in the part of the journal that was read: {JOURNAL_CUT_WHY}, so it may be there; try again when no run is working on it, and if it stays, convert the source again to rewrite the journal"
    )]
    JournalCut {
        /// The address.
        address: String,
    },
    /// A file the journal names cannot be read.
    #[error("{address:?} cannot be read: {why}; convert the source again to rewrite it")]
    Unreadable {
        /// The address.
        address: String,
        /// What went wrong.
        why: String,
    },
}

fn page_message(address: &str, page: usize, pages: usize) -> String {
    let what = if address.is_empty() {
        "the list of runs".to_string()
    } else {
        format!("{address:?}")
    };
    if pages == 1 {
        format!("{what} has 1 page; page {page} is not there, ask for page 1")
    } else {
        format!(
            "{what} has {pages} pages; page {page} is not there, ask for a page from 1 to {pages}"
        )
    }
}

/// What an address is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The output folder with several runs.
    Root,
    /// A run root or a level below it.
    Level(String),
    /// A converted file or member.
    Unit(String),
    /// A part file of a unit.
    Part(String),
    /// A not-read page of a run: `<run>/_not-read`, `<run>/_not-read-2` and so on (the file
    /// name without `.md`, as the overview links it).
    NotReadPage(String),
    /// The thread overviews of a run, `<run>/_threads`: a list of pages, no level. Each page,
    /// `<run>/_threads/<thread key>`, is read as a [`Target::Unit`].
    Threads(String),
}

/// One page of Markdown.
#[derive(Debug, Clone, Serialize)]
pub struct Paged {
    pub address: String,
    /// 1-based.
    pub page: usize,
    pub pages: usize,
    pub markdown: String,
    /// The journal was cut (see [`ListPage::journal_cut`]): what the page was found or counted
    /// from may miss entries.
    pub journal_cut: bool,
}

/// One child in a list.
#[derive(Debug, Clone, Serialize)]
pub struct ListItem {
    pub address: String,
    /// `run`, `level`, `unit`, `part` or `thread`.
    pub kind: String,
    pub name: String,
    pub size: u64,
    pub date: Option<String>,
    pub losses: u64,
}

/// One page of children.
#[derive(Debug, Clone, Serialize)]
pub struct ListPage {
    pub address: String,
    /// 1-based.
    pub page: usize,
    pub pages: usize,
    /// All children of the address.
    pub total: u64,
    pub items: Vec<ListItem>,
    /// The journal has more lines than its run file says it may hold (at least
    /// `max_container_entries`), or a line longer than the line limit: the rest was not read,
    /// so its children may be missing from the list.
    pub journal_cut: bool,
    /// Journal entries skipped because they name a path that is not plain.
    pub entries_skipped: u64,
    /// The address of the first not-read page of the run, when the level (or the unit) counts
    /// something that was not read.
    pub not_read: Option<String>,
}

impl ListPage {
    /// A table of the items and a line `Page 1 of 3, 245 items`.
    pub fn to_markdown(&self) -> String {
        let mut out = format!("# {}\n\n", cell(&self.address));
        out.push_str("| Address | Kind | Size | Date | Losses |\n|---|---|---|---|---|\n");
        for i in &self.items {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} |",
                cell(&i.address),
                cell(&i.kind),
                i.size,
                i.date.as_deref().map_or_else(String::new, cell),
                i.losses
            );
        }
        let _ = write!(
            out,
            "\nPage {} of {}, {} items\n",
            self.page, self.pages, self.total
        );
        if self.journal_cut {
            out.push_str(&journal_cut_note());
        }
        if self.entries_skipped > 0 {
            let _ = write!(
                out,
                "\n{} journal entries were skipped because they name a path that is not safe.\n",
                self.entries_skipped
            );
        }
        if let Some(pages) = &self.not_read {
            out.push_str(&not_read_note(pages));
        }
        out
    }
}

/// The line that names the not-read pages of a run, after a list or an overview that counts
/// something not read: the overview links the page as a file, this says its address.
/// The line said after a page or a list read from a journal that was cut.
pub fn journal_cut_note() -> String {
    let mut why = JOURNAL_CUT_WHY.to_string();
    if let Some(first) = why.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!("\n{why}.\n")
}

fn not_read_note(pages: &str) -> String {
    format!("\nWhat was not read, and why, is on the not-read pages of the run: read {pages}.\n")
}

/// The address of the first not-read page of the run `run` (the page `_not-read.md` at the
/// run root, without `.md`).
fn not_read_address(run: &str) -> String {
    format!("{run}/{}", NOT_READ_STEM)
}

/// The file name of the first not-read page without `.md`; later pages add `-<n>`.
const NOT_READ_STEM: &str = "_not-read";

/// The page number of a not-read page's leaf: `_not-read` is 1, `_not-read-<n>` is n for n of
/// 2 or more, written without a leading zero (the only names the end of a run writes).
fn not_read_page_number(leaf: &str) -> Option<usize> {
    if leaf == NOT_READ_STEM {
        return Some(1);
    }
    let digits = leaf.strip_prefix(NOT_READ_STEM)?.strip_prefix('-')?;
    let n: usize = digits.parse().ok()?;
    (n >= 2 && n.to_string() == digits).then_some(n)
}

/// `note` as a line of its own right after the frontmatter of `md` (at the start when there is
/// none).
fn with_note(mut md: String, note: &str) -> String {
    match md.get(4..).and_then(|t| t.find("\n---\n")) {
        Some(end) if md.starts_with("---\n") => {
            let at = 4 + end + "\n---\n".len();
            md.insert_str(at, &format!("\n{note}\n"));
        }
        _ => md.insert_str(0, &format!("{note}\n\n")),
    }
    md
}

/// A table cell: one line, the bar escaped.
fn cell(text: &str) -> String {
    text.replace(['\n', '\r'], " ").replace('|', "\\|")
}

/// A run folder of an output root, as [`runs_in_root`] found it.
pub(crate) struct RunInfo {
    pub(crate) name: String,
    /// `Err` holds why `run.json` could not be read.
    pub(crate) file: Result<RunFile, String>,
    /// The run folder (or its state folder) is a link: refused, never followed.
    pub(crate) link: bool,
    /// A state folder without `run.json` (a first run that has not stored it yet, or one that
    /// stopped before): no run for navigation, but its lock may be held.
    pub(crate) fresh: bool,
}

/// Why a fresh run (see [`RunInfo::fresh`]) has no run file to read.
const NO_RUN_FILE: &str = "it has no run.json yet";

/// The runs of the output root `root`, by name in byte order: the plain-named subfolders whose
/// state folder holds `run.json` (its content or why it cannot be read), the links that lead to
/// one (refused, never followed), and the subfolders with a state folder but no `run.json`
/// (marked `fresh`; navigation leaves them out).
/// Navigation and the removal step of a run both find the other runs with this, so they agree
/// on what a run is. Fails only when `root` cannot be listed.
pub(crate) fn runs_in_root(root: &Folder) -> io::Result<Vec<RunInfo>> {
    let mut names: Vec<(String, EntryKind)> = root
        .entries()?
        .into_iter()
        .filter(|(_, kind)| *kind != EntryKind::File)
        .filter_map(|(name, kind)| name.into_string().ok().map(|n| (n, kind)))
        .filter(|(name, _)| plain(name))
        .collect();
    names.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut runs = Vec::new();
    for (name, kind) in names {
        let link = |name: String| RunInfo {
            file: Err(LINK_WHY.to_string()),
            link: true,
            fresh: false,
            name,
        };
        if kind != EntryKind::Dir {
            // A link: never followed. It is listed as refused when it leads to a run.
            if root
                .path()
                .join(&name)
                .join(STATE_DIR)
                .join(RUN_FILE)
                .exists()
            {
                runs.push(link(name));
            }
            continue;
        }
        let Ok(folder) = root.sub(&name, false) else {
            continue;
        };
        let Ok(state) = folder.sub(STATE_DIR, false) else {
            if folder.kind(OsStr::new(STATE_DIR)).ok().flatten() == Some(EntryKind::Other) {
                runs.push(link(name));
            }
            continue;
        };
        match RunFile::load(&state) {
            Ok(Some(file)) => runs.push(RunInfo {
                link: false,
                fresh: false,
                name,
                file: Ok(file),
            }),
            Ok(None) => runs.push(RunInfo {
                link: false,
                fresh: true,
                name,
                file: Err(NO_RUN_FILE.to_string()),
            }),
            Err(e) => runs.push(RunInfo {
                link: false,
                fresh: false,
                name,
                file: Err(e.to_string()),
            }),
        }
    }
    Ok(runs)
}

/// How many journal lines of `run` are read: as many as its run file says the journal may hold
/// (a run may journal more lines than `max_container_entries`: each archive has its own entry
/// limit on top of the folder walk's, and a run appends to the old lines), and at least
/// `floor` (`max_container_entries`), the bound of a run file that does not say (one made by
/// hand, or by a run that never got to store it). A line past it is not the run's.
fn max_lines(run: &RunInfo, floor: u64) -> u64 {
    let said = run.file.as_ref().ok().and_then(|f| f.journal_lines);
    said.unwrap_or(0).max(floor)
}

/// Reads the journal of the run `run` of the output root `root`, up to [`max_lines`] with
/// `floor`, a line longer than [`JOURNAL_LINE_MAX`] ending the read. Never through a link. The
/// lines read are the counted work of the caller. The one reader of another run's journal:
/// navigation and the removal step both use it.
pub(crate) fn load_run_journal(
    root: &Folder,
    run: &RunInfo,
    floor: u64,
) -> io::Result<BoundedLoad> {
    if run.link {
        return Err(io::Error::other(LINK_WHY));
    }
    let state = root.sub(&run.name, false)?.sub(STATE_DIR, false)?;
    load_bounded(&state, max_lines(run, floor), JOURNAL_LINE_MAX)
        .map_err(|e| io::Error::other(e.to_string()))
}

/// Said in a counted overview of a finished run whose overview file cannot be used.
const MISSING_OVERVIEW: &str = "The overview file of this level is missing or was refused (it is not a regular file). This overview is counted from the journal.";

/// Said in a counted not-read page of a finished run whose page file cannot be used.
const MISSING_NOT_READ: &str = "The file of this not-read page is missing or was refused (it is not a regular file). This page is counted from the journal.";

const LINK_WHY: &str =
    "it is a link, and Rezzer does not follow links; give the real folder as the output";

/// A journal read for one call.
struct View {
    entries: BTreeMap<String, Entry>,
    cut: bool,
    skipped: u64,
}

/// Navigation over an output folder.
pub struct Nav {
    path: PathBuf,
    root: Folder,
    runs: Vec<RunInfo>,
    page_tokens: usize,
    /// The part size the live not-read pages are cut at.
    part_size: usize,
    max_entries: u64,
    read: AtomicU64,
    generated_at: Option<String>,
}

impl std::fmt::Debug for Nav {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Nav").field("path", &self.path).finish()
    }
}

fn plain(segment: &str) -> bool {
    is_plain_component(OsStr::new(segment))
}

fn all_plain(path: &str) -> bool {
    path.split('/').all(plain)
}

/// Whether the journal line of `e` names only plain paths. A walk loss is keyed
/// `<level>//<name>` (see the engine): a journal key, not an address. Its level must be its
/// plain `parent`; the name after `//` is a label (an archive entry's raw name may hold `..` or
/// `/`), never split, joined or opened. Only a not-read line may have such a key.
fn safe(e: &Entry) -> bool {
    let outputs = || e.outputs.iter().all(|o| all_plain(&o.path));
    if e.address.contains("//") {
        return e.kind == JournalKind::NotRead
            && !e.parent.is_empty()
            && all_plain(&e.parent)
            && e.address
                .strip_prefix(e.parent.as_str())
                .is_some_and(|rest| rest.starts_with("//"))
            && outputs();
    }
    all_plain(&e.address) && (e.parent.is_empty() || all_plain(&e.parent)) && outputs()
}

/// The main Markdown file of a unit: `<address>.md` when it is an output, else the first
/// Markdown output that is in no parts folder (a mail document's file lives in `mail/`). A
/// thread overview's page is `<address>.md`, also while its line names it as pending only:
/// from the write-ahead before the page is written to the end of the run.
fn main_output(e: &Entry) -> Option<&str> {
    let own = format!("{}.md", e.address);
    if e.kind == JournalKind::Page {
        return e.named_paths().find(|p| *p == own);
    }
    let in_parts = |p: &str| {
        p.rsplit_once('/')
            .is_some_and(|(dir, _)| dir.ends_with(&parts_folder("")))
    };
    e.outputs
        .iter()
        .map(|o| o.path.as_str())
        .find(|p| *p == own)
        .or_else(|| {
            e.outputs
                .iter()
                .map(|o| o.path.as_str())
                .find(|p| p.ends_with(".md") && !in_parts(p))
        })
}

/// The part files of a unit as `(address, path)`: the Markdown files in the parts folder
/// of its main file (`<dir>/<parts_folder(stem)>/`), the address being the path without `.md`.
fn parts_of(e: &Entry) -> Vec<(&str, &str)> {
    let Some(main) = main_output(e) else {
        return Vec::new();
    };
    let Some((dir, file)) = main.rsplit_once('/') else {
        return Vec::new();
    };
    let stem = file.strip_suffix(".md").unwrap_or(file);
    let prefix = format!("{dir}/{}/", parts_folder(stem));
    e.outputs
        .iter()
        .map(|o| o.path.as_str())
        .filter(|p| p.starts_with(&prefix) && !p[prefix.len()..].contains('/'))
        .filter_map(|p| p.strip_suffix(".md").map(|a| (a, p)))
        .collect()
}

/// The folders every run shares at the output root (mail design, section 4).
const SHARED: [&str; 2] = ["mail", "attachment"];

/// Whether a unit of run `run` may read `path`: inside its own run folder or under a shared
/// folder of the output root (unless a run has that name), and never in a state folder.
/// Another run's folder is refused.
fn readable_path(path: &str, run: &str, runs: &[&str]) -> bool {
    // The names are compared without regard to letter case: a file system may ignore it. The
    // folders reached are also checked by identity in `read_text`.
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or_default();
    let shared = SHARED.contains(&first)
        && !runs
            .iter()
            .any(|r| r.to_lowercase() == first.to_lowercase());
    (first == run || shared) && parts.all(|p| !p.eq_ignore_ascii_case(STATE_DIR))
}

/// The run folders of the output root as they are now (a folder with a state folder), never
/// from a list kept since `Nav::open`: a run made later counts at once.
fn current_runs(
    root: &Folder,
    listing: io::Result<Vec<(std::ffi::OsString, EntryKind)>>,
    max_entries: u64,
) -> Result<Vec<(String, Folder)>, String> {
    let entries = listing.map_err(|e| format!("the output folder could not be listed: {e}"))?;
    if entries.len() as u64 > max_entries {
        return Err(
            "the output folder has more entries than the limit, so its run folders cannot be listed"
                .to_string(),
        );
    }
    Ok(entries
        .into_iter()
        .filter(|(_, kind)| *kind == EntryKind::Dir)
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| plain(name))
        .filter_map(|name| {
            let folder = root.sub(&name, false).ok()?;
            (folder.kind(OsStr::new(STATE_DIR)).ok().flatten() == Some(EntryKind::Dir))
                .then_some((name, folder))
        })
        .collect())
}

/// The `(device, inode)` of every state folder and of every run folder but `own`: folders a
/// read of a unit of `own` must never enter, whatever name reached them. Where the system
/// gives no identity (0), nothing is listed and the names are the only guard.
fn forbidden_folders(runs: &[(String, Folder)], own: &str) -> Vec<(u64, u64)> {
    let mut ids = Vec::new();
    for (name, folder) in runs {
        if name != own
            && let Ok(m) = folder.self_meta()
        {
            ids.push((m.dev, m.ino));
        }
        if let Ok(state) = folder.sub(STATE_DIR, false)
            && let Ok(m) = state.self_meta()
        {
            ids.push((m.dev, m.ino));
        }
    }
    ids.retain(|(_, ino)| *ino != 0);
    ids
}

fn page_count(total: usize, per_page: usize) -> usize {
    total.div_ceil(per_page.max(1)).max(1)
}

impl Nav {
    /// Opens the output folder and finds its runs: the subfolders that hold
    /// `.rezzer/run.json`. Keeps `page_tokens` and `max_container_entries` from `limits`.
    pub fn open(output: &Path, limits: &Limits) -> Result<Nav, NavError> {
        Nav::open_at(output, limits, None)
    }

    /// As [`Nav::open`], with the time a live overview is stamped with (`generated.at`); with
    /// `None`, the time of [`rezzer_pipeline::GENERATED_AT_ENV`], else now.
    pub fn open_at(
        output: &Path,
        limits: &Limits,
        generated_at: Option<String>,
    ) -> Result<Nav, NavError> {
        let out_err = |why: String| NavError::Output {
            path: output.to_path_buf(),
            why,
        };
        let root = Folder::open(output)
            .map_err(|e| out_err(e.to_string()))?
            .ok_or_else(|| out_err("it does not exist".to_string()))?;
        let mut runs = runs_in_root(&root).map_err(|e| out_err(e.to_string()))?;
        runs.retain(|r| !r.fresh);
        if runs.is_empty() {
            return Err(NavError::NoRuns {
                path: output.to_path_buf(),
            });
        }
        Ok(Nav {
            path: output.to_path_buf(),
            root,
            runs,
            page_tokens: limits.page_tokens,
            part_size: limits.part_size,
            max_entries: limits.max_container_entries,
            read: AtomicU64::new(0),
            generated_at,
        })
    }

    /// How many journal lines were read by all calls so far: the counted work.
    pub fn entries_read(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    /// The names of the runs, in address order.
    pub fn runs(&self) -> Vec<&str> {
        self.runs.iter().map(|r| r.name.as_str()).collect()
    }

    fn split<'a>(&self, address: &'a str) -> Result<Vec<&'a str>, NavError> {
        let bad = |why: &str| NavError::BadAddress {
            address: address.to_string(),
            why: why.to_string(),
        };
        if address.is_empty() {
            return Err(bad("it is empty"));
        }
        if address.contains('\0') {
            return Err(bad("it contains a NUL byte"));
        }
        let parts: Vec<&str> = address.split('/').collect();
        match parts.iter().copied().find(|p| !plain(p)) {
            None => Ok(parts),
            Some("") => Err(bad("it has an empty part")),
            Some(p) => Err(bad(&format!("{p:?} is not a plain name"))),
        }
    }

    fn run(&self, name: &str, address: &str) -> Result<&RunInfo, NavError> {
        self.runs
            .iter()
            .find(|r| r.name == name)
            .ok_or_else(|| NavError::NotFound {
                address: address.to_string(),
                hint: format!(": the runs are {}", self.runs().join(", ")),
            })
    }

    fn run_file<'a>(&self, run: &'a RunInfo) -> Result<&'a RunFile, NavError> {
        if run.link {
            return Err(NavError::Link {
                run: run.name.clone(),
            });
        }
        run.file.as_ref().map_err(|why| NavError::Run {
            run: run.name.clone(),
            why: why.clone(),
        })
    }

    /// Reads the journal of `run` once, bounded, and drops the entries that are not safe.
    fn view(&self, run: &RunInfo) -> Result<View, NavError> {
        let run_err = |why: String| NavError::Run {
            run: run.name.clone(),
            why,
        };
        let loaded = load_run_journal(&self.root, run, self.max_entries)
            .map_err(|e| run_err(e.to_string()))?;
        self.read.fetch_add(loaded.lines_read, Ordering::Relaxed);
        let mut skipped = 0;
        let entries = loaded
            .loaded
            .entries
            .into_iter()
            .filter(|(_, e)| {
                let ok = safe(e);
                if !ok {
                    skipped += 1;
                }
                ok
            })
            .collect();
        Ok(View {
            entries,
            cut: loaded.cut || loaded.lines_too_long > 0,
            skipped,
        })
    }

    /// What `address` is. With no address: the only run's root, or with several runs the
    /// listing of runs.
    pub fn resolve(&self, address: Option<&str>) -> Result<Target, NavError> {
        let Some(address) = address else {
            return Ok(self.root_target());
        };
        let parts = self.split(address)?;
        let run = self.run(parts[0], address)?;
        self.run_file(run)?;
        if parts.len() == 1 {
            return Ok(Target::Level(address.to_string()));
        }
        let view = self.view(run)?;
        self.resolve_in(&view, address)
    }

    fn root_target(&self) -> Target {
        match self.runs.as_slice() {
            [only] => Target::Level(only.name.clone()),
            _ => Target::Root,
        }
    }

    fn resolve_in(&self, view: &View, address: &str) -> Result<Target, NavError> {
        let not_found = || NavError::NotFound {
            address: address.to_string(),
            hint: String::new(),
        };
        if !address.contains('/') {
            return Ok(Target::Level(address.to_string()));
        }
        if let Some(e) = view.entries.get(address) {
            if is_removed_marker(e) {
                return Err(not_found());
            }
            return match e.kind {
                JournalKind::Level => Ok(Target::Level(address.to_string())),
                // A thread overview reads as a file: its page is its one output.
                JournalKind::Unit | JournalKind::Page => Ok(Target::Unit(address.to_string())),
                JournalKind::NotRead => Err(not_converted(address, e)),
            };
        }
        let (parent, leaf) = address.rsplit_once('/').unwrap_or_default();
        // The folder of the thread overviews lives at the run root; no level has its name (it
        // is reserved, see `crate::RESERVED_IN_LEVEL`).
        if !parent.contains('/') && leaf == THREADS_DIR {
            return Ok(Target::Threads(address.to_string()));
        }
        // The not-read pages live at the run root; a unit never has their name (it is
        // reserved, see `crate::RESERVED_IN_LEVEL`).
        if !parent.contains('/') && not_read_page_number(leaf).is_some() {
            return Ok(Target::NotReadPage(address.to_string()));
        }
        let is_part = view
            .entries
            .values()
            .filter(|e| e.kind == JournalKind::Unit && !is_removed_marker(e))
            .any(|e| parts_of(e).iter().any(|(a, _)| *a == address));
        if is_part {
            return Ok(Target::Part(address.to_string()));
        }
        // An entry the walk did not read (a link, a hidden file) has the journal key
        // `<level>//<name>`: its source name answers with the reason.
        if let Some(e) = view.entries.get(&format!("{parent}//{leaf}"))
            && e.kind == JournalKind::NotRead
            && !is_removed_marker(e)
        {
            return Err(not_converted(address, e));
        }
        if view.cut {
            return Err(NavError::JournalCut {
                address: address.to_string(),
            });
        }
        Err(not_found())
    }

    /// Page `page` of `markdown`; `cut` says the journal it came from was cut.
    fn paged(
        &self,
        address: &str,
        page: usize,
        markdown: &str,
        cut: bool,
    ) -> Result<Paged, NavError> {
        let pages = rezzer_render::paginate(markdown, self.page_tokens);
        let count = pages.len().max(1);
        if page == 0 || page > count {
            return Err(NavError::PageOutOfRange {
                address: address.to_string(),
                page,
                pages: count,
            });
        }
        Ok(Paged {
            address: address.to_string(),
            page,
            pages: count,
            markdown: pages.into_iter().nth(page - 1).unwrap_or_default(),
            journal_cut: cut,
        })
    }

    /// The overview of a level. A level of a finished run gives its `_overview.md`. When that
    /// file is missing or refused, or the run is not finished, the overview is counted live
    /// from the journal: marked as not finished only when the run is not.
    pub fn overview(&self, address: Option<&str>, page: usize) -> Result<Paged, NavError> {
        let Some(address) = address else {
            return match self.root_target() {
                Target::Level(a) => self.level_overview(&a, None, page),
                _ => self.paged("", page, &self.runs_markdown(), false),
            };
        };
        let parts = self.split(address)?;
        let run = self.run(parts[0], address)?;
        self.run_file(run)?;
        if parts.len() == 1 {
            return self.level_overview(address, None, page);
        }
        let view = self.view(run)?;
        match self.resolve_in(&view, address)? {
            Target::Level(a) => self.level_overview(&a, Some(view), page),
            Target::Unit(a) | Target::Part(a) => Err(NavError::WrongKind {
                address: a,
                is: "a file, not a level",
                advice: "it has no overview; read it with read",
            }),
            Target::NotReadPage(a) => Err(NavError::WrongKind {
                address: a,
                is: "a not-read page, not a level",
                advice: "it has no overview; read it with read",
            }),
            Target::Threads(a) => Err(NavError::WrongKind {
                address: a,
                is: "the folder of the run's thread overviews, not a level",
                advice: "list it with list and read a thread overview with read",
            }),
            Target::Root => unreachable_root(address),
        }
    }

    fn level_overview(
        &self,
        level: &str,
        view: Option<View>,
        page: usize,
    ) -> Result<Paged, NavError> {
        let name = level.split('/').next().unwrap_or_default();
        let run = self.run(name, level)?;
        let done = self.run_file(run)?.status == RunStatus::Done;
        // Read once: the counts of a live overview, and for every overview whether the level
        // counts something not read, so the answer can name the page that says what and why.
        let view = match view {
            Some(v) => v,
            None => self.view(run)?,
        };
        let facts = facts(&view.entries, level, PAGE_ITEMS);
        let mut md = match self.overview_file(level).filter(|_| done) {
            Some(text) => text,
            None => {
                let at = self.generated_at();
                let md = render_level_overview(&facts, done, &at, rezzer_pipeline::VERSION);
                if done {
                    with_note(md, MISSING_OVERVIEW)
                } else {
                    md
                }
            }
        };
        if facts.not_read + facts.removed > 0 {
            md.push_str(&not_read_note(&not_read_address(name)));
        }
        self.paged(level, page, &md, view.cut)
    }

    /// A not-read page of the run `run`. A finished run gives the page file it wrote. When that
    /// file is missing or refused, or the run is not finished, the page is counted live from
    /// the journal, as the end of the run would write it.
    fn not_read_page(
        &self,
        run: &RunInfo,
        view: &View,
        address: &str,
        page: usize,
    ) -> Result<Paged, NavError> {
        let leaf = address.rsplit('/').next().unwrap_or_default();
        let n = not_read_page_number(leaf).unwrap_or(1);
        let done = self.run_file(run)?.status == RunStatus::Done;
        let path = format!("{address}.md");
        let named = view.entries.get(&run.name).is_some_and(|e| {
            e.kind == JournalKind::Level && e.outputs.iter().any(|o| o.path == path)
        });
        if done && named {
            let runs = self.guard_runs(address)?;
            if let Ok(text) = self.read_text(address, &path, &run.name, &runs) {
                return self.paged(address, page, &text, view.cut);
            }
        }
        let pages = not_read_pages(
            &view.entries,
            &run.name,
            self.part_size,
            &self.generated_at(),
        );
        let Some(md) = pages.into_iter().nth(n - 1) else {
            return Err(NavError::NotFound {
                address: address.to_string(),
                hint: match n {
                    1 => ": nothing was left unread in this run".to_string(),
                    _ => format!(
                        ": the not-read pages start at {}",
                        not_read_address(&run.name)
                    ),
                },
            });
        };
        let note = if done {
            MISSING_NOT_READ
        } else {
            rezzer_render::LABEL_NOT_FINISHED
        };
        self.paged(address, page, &with_note(md, note), view.cut)
    }

    /// The time a live overview is stamped with.
    fn generated_at(&self) -> String {
        self.generated_at
            .clone()
            .or_else(|| {
                std::env::var(rezzer_pipeline::GENERATED_AT_ENV)
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            })
            .or_else(|| rezzer_detect::rfc3339(std::time::SystemTime::now()))
            .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
    }

    /// The `_overview.md` of a level of a finished run, when it is there and readable.
    fn overview_file(&self, level: &str) -> Option<String> {
        let path = format!("{level}/{OVERVIEW_FILE}");
        let own = level.split('/').next().unwrap_or_default();
        let runs = self.guard_runs(level).ok()?;
        self.read_text(level, &path, own, &runs).ok()
    }

    fn runs_markdown(&self) -> String {
        let mut out = String::from("# Runs\n\n| Run | Status |\n|---|---|\n");
        for r in &self.runs {
            let status = match &r.file {
                Ok(f) => format!("{:?}", f.status).to_lowercase(),
                Err(_) => "unreadable".to_string(),
            };
            let _ = writeln!(out, "| {} | {status} |", cell(&r.name));
        }
        out
    }

    /// The run folders as they are now, for the read guards; an error when the output root
    /// cannot be listed or the listing is past the bound (a guard that cannot see fails closed).
    fn guard_runs(&self, address: &str) -> Result<Vec<(String, Folder)>, NavError> {
        self.guard_runs_with(address, self.root.entries())
    }

    fn guard_runs_with(
        &self,
        address: &str,
        listing: io::Result<Vec<(std::ffi::OsString, EntryKind)>>,
    ) -> Result<Vec<(String, Folder)>, NavError> {
        current_runs(&self.root, listing, self.max_entries).map_err(|why| NavError::Unreadable {
            address: address.to_string(),
            why: format!("{why}; check the output folder and try again"),
        })
    }

    /// Reads the file at `path` (relative to the output root) without following a symlink.
    fn read_text(
        &self,
        address: &str,
        path: &str,
        own: &str,
        runs: &[(String, Folder)],
    ) -> Result<String, NavError> {
        let unreadable = |why: String| NavError::Unreadable {
            address: address.to_string(),
            why,
        };
        let (dirs, name) = path
            .rsplit_once('/')
            .ok_or_else(|| unreadable("its path has no folder".to_string()))?;
        if !all_plain(path) {
            return Err(unreadable("its path is not safe".to_string()));
        }
        let forbidden = forbidden_folders(runs, own);
        let mut folder: Option<Folder> = None;
        for segment in dirs.split('/') {
            let next = folder
                .as_ref()
                .unwrap_or(&self.root)
                .sub(segment, false)
                .map_err(|e| unreadable(format!("{segment:?} cannot be opened: {e}")))?;
            if let Ok(m) = next.self_meta()
                && forbidden.contains(&(m.dev, m.ino))
            {
                return Err(unreadable(format!(
                    "{segment:?} is a state folder or the folder of another run"
                )));
            }
            folder = Some(next);
        }
        let file = folder
            .as_ref()
            .unwrap_or(&self.root)
            .open_file(OsStr::new(name))
            .map_err(|e| unreadable(e.to_string()))?
            .ok_or_else(|| unreadable("it is a link or not a regular file".to_string()))?;
        let mut bytes = Vec::new();
        file.take(READ_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| unreadable(e.to_string()))?;
        if bytes.len() as u64 > READ_MAX {
            return Err(unreadable(format!("it is larger than {READ_MAX} bytes")));
        }
        String::from_utf8(bytes).map_err(|_| unreadable("it is not UTF-8 text".to_string()))
    }

    /// The size of the file at `path` in bytes; 0 when it cannot be opened.
    fn file_size(&self, path: &str) -> u64 {
        let Some((dirs, name)) = path.rsplit_once('/') else {
            return 0;
        };
        let mut folder: Option<Folder> = None;
        for segment in dirs.split('/') {
            let Ok(next) = folder.as_ref().unwrap_or(&self.root).sub(segment, false) else {
                return 0;
            };
            folder = Some(next);
        }
        folder
            .as_ref()
            .unwrap_or(&self.root)
            .open_file(OsStr::new(name))
            .ok()
            .flatten()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len())
    }

    /// A page of the children of `address`: the runs at the root, the units and levels of a
    /// level (from the journal's `parent`), the parts of a unit.
    pub fn list(&self, address: Option<&str>, page: usize) -> Result<ListPage, NavError> {
        let (target, view) = match address {
            None => (self.root_target(), None),
            Some(a) => {
                let parts = self.split(a)?;
                let run = self.run(parts[0], a)?;
                self.run_file(run)?;
                let view = self.view(run)?;
                (self.resolve_in(&view, a)?, Some(view))
            }
        };
        let bad_page = |address: &str, pages: usize| NavError::PageOutOfRange {
            address: address.to_string(),
            page,
            pages,
        };
        match target {
            Target::Root => {
                let total = self.runs.len();
                let pages = page_count(total, PAGE_ITEMS);
                if page == 0 || page > pages {
                    return Err(bad_page("", pages));
                }
                let items = self
                    .runs
                    .iter()
                    .skip((page - 1) * PAGE_ITEMS)
                    .take(PAGE_ITEMS)
                    .map(|r| ListItem {
                        address: r.name.clone(),
                        kind: "run".to_string(),
                        name: r.name.clone(),
                        size: 0,
                        date: None,
                        losses: 0,
                    })
                    .collect();
                Ok(ListPage {
                    address: String::new(),
                    page,
                    pages,
                    total: total as u64,
                    items,
                    journal_cut: false,
                    entries_skipped: 0,
                    not_read: None,
                })
            }
            Target::Level(a) => {
                let view = match view {
                    Some(v) => v,
                    None => self.view(self.run(a.split('/').next().unwrap_or_default(), &a)?)?,
                };
                // Every child, in the order the overview shows them (mails by date, see
                // `overview::date_order`), cut into pages here.
                let (children, total) = child_page(&view.entries, &a, usize::MAX, 1);
                let pages = page_count(total as usize, PAGE_ITEMS);
                if page == 0 || page > pages {
                    return Err(bad_page(&a, pages));
                }
                let items = children
                    .into_iter()
                    .skip((page - 1) * PAGE_ITEMS)
                    .take(PAGE_ITEMS)
                    .map(|(e, c)| ListItem {
                        address: e.address.clone(),
                        kind: c.kind.to_string(),
                        name: c.name,
                        size: c.size,
                        date: c.date,
                        losses: c.losses,
                    })
                    .collect();
                let counted = facts(&view.entries, &a, 1);
                let not_read = (counted.not_read + counted.removed > 0)
                    .then(|| not_read_address(a.split('/').next().unwrap_or_default()));
                Ok(ListPage {
                    address: a,
                    page,
                    pages,
                    total,
                    items,
                    journal_cut: view.cut,
                    entries_skipped: view.skipped,
                    not_read,
                })
            }
            Target::Unit(a) => {
                let view = view.unwrap_or(View {
                    entries: BTreeMap::new(),
                    cut: false,
                    skipped: 0,
                });
                let mut parts: Vec<(String, String)> = view
                    .entries
                    .get(&a)
                    .map(|e| {
                        parts_of(e)
                            .into_iter()
                            .map(|(a, p)| (a.to_string(), p.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                parts.sort();
                parts.dedup();
                let total = parts.len();
                let pages = page_count(total, PAGE_ITEMS);
                if page == 0 || page > pages {
                    return Err(bad_page(&a, pages));
                }
                let items = parts
                    .into_iter()
                    .skip((page - 1) * PAGE_ITEMS)
                    .take(PAGE_ITEMS)
                    .map(|(address, path)| ListItem {
                        name: address.rsplit('/').next().unwrap_or_default().to_string(),
                        size: self.file_size(&path),
                        address,
                        kind: "part".to_string(),
                        date: None,
                        losses: 0,
                    })
                    .collect();
                Ok(ListPage {
                    address: a,
                    page,
                    pages,
                    total: total as u64,
                    items,
                    journal_cut: view.cut,
                    entries_skipped: view.skipped,
                    not_read: None,
                })
            }
            Target::Part(a) => Err(NavError::WrongKind {
                address: a,
                is: "a part of a file",
                advice: "it has no children; read it with read",
            }),
            Target::NotReadPage(a) => Err(NavError::WrongKind {
                address: a,
                is: "a not-read page",
                advice: "it has no children; read it with read",
            }),
            Target::Threads(a) => {
                let view = view.unwrap_or(View {
                    entries: BTreeMap::new(),
                    cut: false,
                    skipped: 0,
                });
                // The pages in address order, which is thread key order.
                let all: Vec<&Entry> = view
                    .entries
                    .values()
                    .filter(|e| {
                        e.kind == JournalKind::Page && e.parent == a && main_output(e).is_some()
                    })
                    .collect();
                let total = all.len();
                let pages = page_count(total, PAGE_ITEMS);
                if page == 0 || page > pages {
                    return Err(bad_page(&a, pages));
                }
                let items = all
                    .into_iter()
                    .skip((page - 1) * PAGE_ITEMS)
                    .take(PAGE_ITEMS)
                    .map(|e| ListItem {
                        address: e.address.clone(),
                        kind: "thread".to_string(),
                        name: e.address.rsplit('/').next().unwrap_or_default().to_string(),
                        size: main_output(e).map_or(0, |p| self.file_size(p)),
                        date: None,
                        losses: 0,
                    })
                    .collect();
                Ok(ListPage {
                    address: a,
                    page,
                    pages,
                    total: total as u64,
                    items,
                    journal_cut: view.cut,
                    entries_skipped: view.skipped,
                    not_read: None,
                })
            }
        }
    }

    /// A page of the main file of a unit, or of a part file.
    pub fn read(&self, address: &str, page: usize) -> Result<Paged, NavError> {
        let parts = self.split(address)?;
        let run = self.run(parts[0], address)?;
        self.run_file(run)?;
        let view = self.view(run)?;
        let path = match self.resolve_in(&view, address)? {
            Target::Unit(a) => {
                let entry = copy_of(&view, &a)?;
                match main_output(entry) {
                    Some(path) => path.to_string(),
                    None => {
                        return Err(NavError::NotConverted {
                            address: a,
                            why: entry
                                .why
                                .clone()
                                .unwrap_or_else(|| "it has no output".to_string()),
                            pages: not_read_address(parts[0]),
                        });
                    }
                }
            }
            Target::Part(a) => format!("{a}.md"),
            Target::NotReadPage(a) => return self.not_read_page(run, &view, &a, page),
            Target::Threads(a) => {
                return Err(NavError::WrongKind {
                    address: a,
                    is: "the folder of the run's thread overviews, not a file",
                    advice: "list it with list and read a thread overview with read",
                });
            }
            Target::Level(_) | Target::Root => {
                return Err(NavError::WrongKind {
                    address: address.to_string(),
                    is: "a level, not a file",
                    advice: "list it with list or read its overview with overview",
                });
            }
        };
        let runs = self.guard_runs(address)?;
        let now: Vec<&str> = runs.iter().map(|(n, _)| n.as_str()).collect();
        if !readable_path(&path, parts[0], &now) {
            return Err(NavError::Unreadable {
                address: address.to_string(),
                why: format!(
                    "the journal names {path:?}, which is not inside the run folder {:?}, nor in the shared mail or attachment folder, or is in a state folder",
                    parts[0]
                ),
            });
        }
        let text = self.read_text(address, &path, parts[0], &runs)?;
        self.paged(address, page, &text, view.cut)
    }
}

/// The line whose main output `read` gives for the unit `address`: its own, or for a copy of a
/// mail that was not read (`same_as`, no outputs) the line of the copy that was read. One step
/// only: a `same_as` that names a line missing from the journal, a line that is no unit, or
/// another copy is an error naming it.
fn copy_of<'v>(view: &'v View, address: &str) -> Result<&'v Entry, NavError> {
    let entry = &view.entries[address];
    let Some(primary) = entry.mail.as_ref().and_then(|m| m.same_as.as_deref()) else {
        return Ok(entry);
    };
    match view.entries.get(primary) {
        Some(p)
            if p.kind == JournalKind::Unit
                && !is_removed_marker(p)
                && p.mail.as_ref().is_none_or(|m| m.same_as.is_none()) =>
        {
            Ok(p)
        }
        _ => Err(NavError::Unreadable {
            address: address.to_string(),
            why: format!(
                "it is a copy of the mail at {primary:?} (same_as), which is not a read mail in the journal{}",
                if view.cut {
                    format!(" ({JOURNAL_CUT_WHY})")
                } else {
                    String::new()
                }
            ),
        }),
    }
}

/// The error of an address whose journal line says it was not read.
fn not_converted(address: &str, e: &Entry) -> NavError {
    NavError::NotConverted {
        address: address.to_string(),
        why: e.why.clone().unwrap_or_else(|| "not read".to_string()),
        pages: not_read_address(address.split('/').next().unwrap_or_default()),
    }
}

/// `resolve_in` never gives the root; this keeps that from being a panic.
fn unreachable_root(address: &str) -> Result<Paged, NavError> {
    Err(NavError::NotFound {
        address: address.to_string(),
        hint: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn readable_path_names_table() {
        let runs = ["a", "Mail", "b"];
        let ok = [
            ("a/x.md", "a"),
            ("a/sub/x.md", "a"),
            ("attachment/h.md", "a"),
            ("mail/sub/k.md", "b"),
        ];
        // `mail` is a run in this table only where listed below.
        let no_mail = ["a", "b"];
        for (path, run) in ok {
            assert!(readable_path(path, run, &no_mail), "{path}");
        }
        let refused: [(&str, &str, &[&str]); 12] = [
            ("a/.rezzer/x.md", "a", &no_mail),
            ("a/.REZZER/x.md", "a", &no_mail),
            ("a/.Rezzer/x.md", "a", &no_mail),
            ("mail/.REZZER/x.md", "a", &no_mail),
            ("attachment/.rezzer/x.md", "a", &no_mail),
            ("b/x.md", "a", &no_mail),
            ("MAIL/x.md", "a", &no_mail),
            ("mail/z.md", "a", &runs),
            ("attachment/z.md", "a", &["a", "ATTACHMENT"]),
            ("attachment/z.md", "a", &["a", "attachment"]),
            ("mail/z.md", "a", &["MAIL"]),
            ("mailbox/z.md", "a", &no_mail),
        ];
        for (path, run, runs) in refused {
            assert!(!readable_path(path, run, runs), "{path} with {runs:?}");
        }
        // A run reads its own folder even when it is named like a shared one.
        assert!(readable_path("mail/x.md", "mail", &["mail"]));
    }

    fn folder_with(files: &[&str]) -> (tempfile::TempDir, Nav) {
        let dir = tempfile::tempdir().unwrap();
        for run in ["a", "b"] {
            std::fs::create_dir_all(dir.path().join(run).join(STATE_DIR)).unwrap();
            let f = RunFile {
                v: RunFile::VERSION,
                source: "/s".to_string(),
                source_kind: crate::state::SourceKind::Folder,
                source_sha256: None,
                settings: "s".to_string(),
                status: RunStatus::Done,
                message: None,
                last: None,
                journal_lines: None,
            };
            let state = Folder::open(&dir.path().join(run).join(STATE_DIR))
                .unwrap()
                .unwrap();
            f.store(&state).unwrap();
        }
        for f in files {
            let p = dir.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "TEXT\n").unwrap();
        }
        let nav = Nav::open(dir.path(), &Limits::default()).unwrap();
        (dir, nav)
    }

    /// `read_text` alone, with no name guard in front of it: only the identity check can
    /// refuse another run's folder or a state folder.
    #[cfg_attr(
        windows,
        ignore = "Folder metadata has no identity on Windows (dev and ino are 0)"
    )]
    #[test]
    fn the_identity_check_refuses_on_its_own() {
        let (_dir, nav) = folder_with(&["a/ok.md", "b/y.md", "a/.rezzer/note.md"]);
        let runs = nav.guard_runs("x").unwrap();
        assert_eq!(nav.read_text("x", "a/ok.md", "a", &runs).unwrap(), "TEXT\n");
        for path in ["b/y.md", "a/.rezzer/note.md"] {
            let err = nav.read_text("x", path, "a", &runs).unwrap_err();
            assert!(
                err.to_string()
                    .contains("state folder or the folder of another run"),
                "{path}: {err}"
            );
        }
    }

    /// A root listing that fails, or is past the bound, refuses the read: a guard that cannot
    /// see the run folders must not let a read through.
    #[test]
    fn a_read_is_refused_when_the_root_cannot_be_listed() {
        let (_dir, nav) = folder_with(&["a/ok.md"]);
        let failed: io::Result<Vec<(std::ffi::OsString, EntryKind)>> =
            Err(io::Error::other("listing failed"));
        let err = nav.guard_runs_with("a/u", failed).unwrap_err();
        assert!(matches!(err, NavError::Unreadable { .. }), "{err}");
        let text = err.to_string();
        assert!(
            text.contains("a/u") && text.contains("could not be listed"),
            "{text}"
        );
        // Past the bound (the test Nav has the default bound; shrink it).
        let mut small = nav;
        small.max_entries = 1;
        let many: io::Result<Vec<(std::ffi::OsString, EntryKind)>> = Ok(vec![
            ("a".into(), EntryKind::Dir),
            ("b".into(), EntryKind::Dir),
        ]);
        let err = small.guard_runs_with("a/u", many).unwrap_err();
        assert!(
            err.to_string().contains("more entries than the limit"),
            "{err}"
        );
        // A listing within the bound gives the runs.
        let ok = small.root.entries();
        small.max_entries = 100;
        assert_eq!(small.guard_runs_with("a/u", ok).unwrap().len(), 2);
    }
}
