// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The overview of every level and the not-read pages, counted from the journal and written at
//! the end of a run (spec sections 5 and 6). `rezzer_render` writes the Markdown; this module
//! counts and places the files.
//!
//! What counts where:
//! - a unit line counts as a unit of its level and of every level above it (size, losses,
//!   format, date); a failed read is a unit and also a not-read line
//! - a not-read line counts at the level in its `parent` field, never at its key: a walk loss
//!   is keyed `<level>//<name>`, which is a journal key and not an address
//! - the line of a removed unit or level whose outputs could not move yet (see
//!   [`REMOVED_WHY`]) counts nowhere and has no overview
//!
//! The pages are written with `WriteMode::ReplaceIfChanged`: a page that is the same but for
//! its `generated:` line keeps its old bytes and time. The run root's overview and the not-read
//! pages are outputs of the run root's level line, every other overview of its own level line.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::{self, Read};

use rezzer_pipeline::{Folder, WriteMode, Written};
use rezzer_render::{
    ChildRef, LevelFacts, NotReadLine, format_name, not_read_file, not_read_row,
    render_level_overview, render_not_read,
};
use sha2::{Digest, Sha256};

use crate::journal::{Entry, JournalKind, Output};

pub use rezzer_render::LIST_CAP;

/// How many children one page of a level's listing holds (spec section 7). The overview shows
/// fewer, see [`rezzer_render::OVERVIEW_ITEMS`].
pub const PAGE_ITEMS: usize = 100;

/// The file name of every level's overview.
pub const OVERVIEW_FILE: &str = "_overview.md";

/// Why a unit or level line stays after its source is gone: its outputs could not all move to
/// `.rezzer/removed/` yet. Such a line is no unit, level or not-read entry of the collection.
pub(crate) const REMOVED_WHY: &str = "removed from the source; its outputs move to .rezzer/removed";

/// The name of the format of a unit that has none (its file could not be opened as any).
const UNKNOWN_FORMAT: &str = "unknown";

/// The `generated:` time is not counted when the not-read pages are cut: a time of up to this
/// many characters takes the place of this many, so the page borders do not move when only
/// the time changes (an RFC 3339 time with fractions and an offset has 35).
const GENERATED_RESERVE: usize = 64;

/// Whether `e` is the line of a removed unit or level that waits for its outputs to move.
pub(crate) fn is_removed_marker(e: &Entry) -> bool {
    e.why.as_deref() == Some(REMOVED_WHY)
}

fn is_failed(e: &Entry) -> bool {
    e.kind == JournalKind::Unit && e.completeness.as_deref() == Some("failed")
}

/// Whether `e` belongs on the not-read pages.
fn is_not_read(e: &Entry) -> bool {
    (e.kind == JournalKind::NotRead && !is_removed_marker(e)) || is_failed(e)
}

/// `level` and every level above it, innermost first: `a/b/c`, `a/b`, `a`.
fn ancestors(level: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(level), |l| l.rsplit_once('/').map(|(up, _)| up))
}

/// How many levels below the run root `level` is.
fn depth(level: &str) -> usize {
    level.matches('/').count()
}

/// The relative path from the folder of `level` to the first not-read page at the run root.
fn not_read_href(level: &str) -> String {
    format!("{}{}", "../".repeat(depth(level)), not_read_file(1))
}

/// The source path shown for a level or line: the run root's title, then the path in the
/// source.
fn resource(root_title: &str, source: &str) -> String {
    if source.is_empty() {
        root_title.to_string()
    } else {
        format!("{root_title}/{source}")
    }
}

/// The order of the largest list: size descending, then address bytes (`str` compares bytes).
fn size_key(e: &Entry) -> (std::cmp::Reverse<u64>, &str) {
    (std::cmp::Reverse(e.size), e.address.as_str())
}

/// The counts of one level's subtree.
#[derive(Default)]
struct Agg<'a> {
    units: u64,
    levels: u64,
    size: u64,
    losses: u64,
    not_read: u64,
    formats: BTreeMap<String, u64>,
    first: Option<&'a str>,
    last: Option<&'a str>,
    /// The largest units, at most [`LIST_CAP`], size descending, then address bytes.
    largest: Vec<&'a Entry>,
    newest: Option<&'a Entry>,
    oldest: Option<&'a Entry>,
}

impl<'a> Agg<'a> {
    fn add_unit(&mut self, e: &'a Entry) {
        self.units += 1;
        self.size += e.size;
        self.losses += e.losses;
        let format = e
            .format
            .map_or_else(|| UNKNOWN_FORMAT.to_string(), format_name);
        *self.formats.entry(format).or_default() += 1;
        if let Some(date) = e.date.as_deref() {
            if self.first.is_none_or(|f| date < f) {
                self.first = Some(date);
            }
            if self.last.is_none_or(|l| date > l) {
                self.last = Some(date);
            }
            // Ties go to the smaller address, so the pick does not depend on the line order.
            let wins = |other: Option<&Entry>, later: bool| {
                other.is_none_or(|o| {
                    let theirs = o.date.as_deref().unwrap_or_default();
                    let ahead = if later { date > theirs } else { date < theirs };
                    ahead || (date == theirs && e.address < o.address)
                })
            };
            if wins(self.newest, true) {
                self.newest = Some(e);
            }
            if wins(self.oldest, false) {
                self.oldest = Some(e);
            }
        }
        let at = self.largest.partition_point(|x| size_key(x) < size_key(e));
        if at < LIST_CAP {
            self.largest.insert(at, e);
            self.largest.truncate(LIST_CAP);
        }
    }
}

/// The levels of a journal with their counts and direct children, built in one pass over the
/// lines (each line is added to its level and the levels above it).
struct Index<'a> {
    levels: BTreeMap<&'a str, (&'a Entry, Agg<'a>)>,
    /// The direct unit and level children of each level, in address order.
    children: BTreeMap<&'a str, Vec<&'a Entry>>,
}

impl<'a> Index<'a> {
    fn build(entries: &'a BTreeMap<String, Entry>) -> Index<'a> {
        let mut levels: BTreeMap<&str, (&Entry, Agg)> = entries
            .values()
            .filter(|e| e.kind == JournalKind::Level && !is_removed_marker(e))
            .map(|e| (e.address.as_str(), (e, Agg::default())))
            .collect();
        let mut children: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for e in entries.values() {
            match e.kind {
                JournalKind::Level if levels.contains_key(e.address.as_str()) => {
                    if !e.parent.is_empty() {
                        children.entry(e.parent.as_str()).or_default().push(e);
                        for up in ancestors(&e.parent) {
                            if let Some((_, agg)) = levels.get_mut(up) {
                                agg.levels += 1;
                            }
                        }
                    }
                }
                JournalKind::Level => {}
                JournalKind::Unit => {
                    children.entry(e.parent.as_str()).or_default().push(e);
                    for up in ancestors(&e.parent) {
                        if let Some((_, agg)) = levels.get_mut(up) {
                            agg.add_unit(e);
                            if is_failed(e) {
                                agg.not_read += 1;
                            }
                        }
                    }
                }
                JournalKind::NotRead if is_not_read(e) => {
                    for up in ancestors(&e.parent) {
                        if let Some((_, agg)) = levels.get_mut(up) {
                            agg.not_read += 1;
                        }
                    }
                }
                JournalKind::NotRead => {}
            }
        }
        Index { levels, children }
    }

    /// The title of the run root that holds `level`.
    fn root_title(&self, level: &str) -> String {
        let root = ancestors(level).last().unwrap_or(level);
        self.levels
            .get(root)
            .and_then(|(e, _)| e.title.clone())
            .unwrap_or_else(|| root.to_string())
    }

    /// The reference to the unit `e` from the folder of `level` (an ancestor of it).
    fn unit_ref(&self, level: &str, e: &Entry) -> ChildRef {
        let rel = e
            .address
            .strip_prefix(level)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or(&e.address);
        let main = format!("{}.md", e.address);
        let href = if e.outputs.iter().any(|o| o.path == main) {
            format!("{rel}.md")
        } else {
            // No file of its own: it is checked on the not-read pages.
            not_read_href(level)
        };
        ChildRef {
            name: e.address.rsplit('/').next().unwrap_or_default().to_string(),
            href,
            kind: "unit",
            size: e.size,
            date: e.date.clone(),
            losses: e.losses,
        }
    }

    fn facts(&self, level: &str, page_items: usize) -> LevelFacts {
        let empty = Agg::default();
        let (entry, agg) = match self.levels.get(level) {
            Some((e, agg)) => (Some(*e), agg),
            None => (None, &empty),
        };
        let leaf = level.rsplit('/').next().unwrap_or(level);
        let title = entry
            .and_then(|e| e.title.clone())
            .unwrap_or_else(|| leaf.to_string());
        let source = entry.map_or("", |e| e.source.as_str());
        let mut by_format: Vec<(String, u64)> =
            agg.formats.iter().map(|(f, n)| (f.clone(), *n)).collect();
        by_format.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.as_bytes().cmp(b.0.as_bytes()))
        });
        let all = self.children.get(level).map_or(&[][..], Vec::as_slice);
        let page_items = page_items.max(1);
        let children = all
            .iter()
            .take(page_items)
            .map(|c| self.child_ref(level, c))
            .collect();
        LevelFacts {
            address: level.to_string(),
            title,
            resource: resource(&self.root_title(level), source),
            units: agg.units,
            levels: agg.levels,
            total_size: agg.size,
            losses: agg.losses,
            not_read: agg.not_read,
            not_read_href: (agg.not_read > 0).then(|| not_read_href(level)),
            by_format,
            first_date: agg.first.map(str::to_string),
            last_date: agg.last.map(str::to_string),
            largest: agg
                .largest
                .iter()
                .map(|e| self.unit_ref(level, e))
                .collect(),
            newest: agg.newest.map(|e| self.unit_ref(level, e)),
            oldest: agg.oldest.map(|e| self.unit_ref(level, e)),
            children,
            children_total: all.len() as u64,
            pages: all.len().div_ceil(page_items) as u64,
        }
    }

    fn child_ref(&self, level: &str, c: &Entry) -> ChildRef {
        if c.kind != JournalKind::Level {
            return self.unit_ref(level, c);
        }
        let leaf = c.address.rsplit('/').next().unwrap_or_default();
        let agg = self.levels.get(c.address.as_str()).map(|(_, a)| a);
        ChildRef {
            name: leaf.to_string(),
            href: format!("{leaf}/{OVERVIEW_FILE}"),
            kind: "level",
            size: agg.map_or(0, |a| a.size),
            date: agg.and_then(|a| a.last).map(str::to_string),
            losses: agg.map_or(0, |a| a.losses),
        }
    }
}

/// The counted facts of `level`: counts over its whole subtree; `children` is the first page of
/// its direct children (units and levels, in address order), `page_items` long.
pub fn facts(entries: &BTreeMap<String, Entry>, level: &str, page_items: usize) -> LevelFacts {
    Index::build(entries).facts(level, page_items)
}

/// The not-read lines of the journal, in key order. A walk loss shows the level it belongs to,
/// never its journal key.
fn not_read_lines(entries: &BTreeMap<String, Entry>, root_title: &str) -> Vec<NotReadLine> {
    entries
        .values()
        .filter(|e| is_not_read(e))
        .map(|e| NotReadLine {
            address: if e.address.contains("//") {
                e.parent.clone()
            } else {
                e.address.clone()
            },
            source: resource(root_title, &e.source),
            what: e.what.clone().unwrap_or_else(|| {
                (if e.kind == JournalKind::Unit {
                    "file"
                } else {
                    ""
                })
                .to_string()
            }),
            why: e.why.clone().unwrap_or_else(|| {
                e.completeness
                    .clone()
                    .map_or_else(String::new, |c| format!("read {c}"))
            }),
        })
        .collect()
}

/// The not-read lines cut into pages: a page closes before the line that would bring its
/// estimate (`rezzer_render::estimate_tokens`, characters divided by four) to the part size. A
/// page holds at least one line, so a single line longer than a page makes a page of its own
/// over the size. `part_size == 0` is one page.
fn cut_pages(
    lines: Vec<NotReadLine>,
    part_size: usize,
    run_title: &str,
    rezzer_version: &str,
) -> Vec<Vec<NotReadLine>> {
    if part_size == 0 || lines.is_empty() {
        return if lines.is_empty() {
            Vec::new()
        } else {
            vec![lines]
        };
    }
    // The frame of a page at its largest: the most page digits, both page links and a time
    // of the reserved length.
    let n = lines.len() + 1;
    let frame = render_not_read(
        &[],
        n,
        n + 1,
        run_title,
        &"0".repeat(GENERATED_RESERVE),
        rezzer_version,
    );
    // The frame was made with no lines: room for the digits of the page's line count.
    let frame_chars = frame.chars().count() + n.to_string().len();
    let mut pages = Vec::new();
    let mut page = Vec::new();
    let mut chars = frame_chars;
    for line in lines {
        let row = not_read_row(&line).chars().count();
        if !page.is_empty() && (chars + row) / 4 >= part_size {
            pages.push(std::mem::take(&mut page));
            chars = frame_chars;
        }
        chars += row;
        page.push(line);
    }
    pages.push(page);
    pages
}

/// Opens the folder of `address` (its segments under `out_root`), making missing folders and
/// syncing the parent of each one made, never through a link.
fn level_folder(out_root: &Folder, address: &str) -> io::Result<Folder> {
    let mut folder: Option<Folder> = None;
    for seg in address.split('/') {
        let parent = folder.as_ref().unwrap_or(out_root);
        let made = parent.kind(OsStr::new(seg))?.is_none();
        let next = parent.sub(seg, true)?;
        if made {
            parent.sync()?;
        }
        folder = Some(next);
    }
    folder.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "an empty level address"))
}

/// The SHA-256 (lower case hex) of the file `name` in `folder`.
fn file_sha256(folder: &Folder, name: &str) -> io::Result<String> {
    let mut file = folder
        .open_file(OsStr::new(name))?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, name.to_string()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(hex(&Sha256::digest(&bytes)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `bytes` as `name` in `folder` unless it holds them already (but for the `generated:`
/// line), and gives the output with the hash of what is on disk then.
fn place(
    folder: &Folder,
    tmp: Option<&Folder>,
    address: &str,
    name: &str,
    bytes: &[u8],
    wrote: &mut bool,
) -> io::Result<Output> {
    let written = folder.write_atomic(name, bytes, WriteMode::ReplaceIfChanged, tmp)?;
    let sha256 = if written == Written::Unchanged {
        file_sha256(folder, name)?
    } else {
        *wrote = true;
        hex(&Sha256::digest(bytes))
    };
    Ok(Output {
        path: format!("{address}/{name}"),
        sha256,
    })
}

/// Writes the overview of every level of `entries` and the not-read pages at the run root
/// (`<run_leaf>/_not-read.md`, then `_not-read-<n>.md`, cut at `part_size`), and gives the
/// outputs per level address, sorted by path. `finished == false` marks every overview as
/// counts so far ([`rezzer_render::LABEL_NOT_FINISHED`]). Every folder a page went into is
/// synced. The first page that cannot be written is the error.
pub fn write_overviews(
    out_root: &Folder,
    run_leaf: &str,
    entries: &BTreeMap<String, Entry>,
    part_size: usize,
    generated_at: &str,
    finished: bool,
) -> io::Result<BTreeMap<String, Vec<Output>>> {
    let pages = Pages {
        out_root,
        tmp: None,
        run_leaf,
        part_size,
        generated_at,
        finished,
    };
    let (outputs, mut failed) = pages.write(entries);
    if failed.is_empty() {
        Ok(outputs)
    } else {
        Err(io::Error::other(failed.remove(0)))
    }
}

/// Where and how the pages of a run are written.
pub(crate) struct Pages<'a> {
    pub(crate) out_root: &'a Folder,
    /// The run's `.rezzer/tmp/` for the temporary files (a later run cleans it), instead of
    /// the level folders; synced when a page was written.
    pub(crate) tmp: Option<&'a Folder>,
    pub(crate) run_leaf: &'a str,
    pub(crate) part_size: usize,
    pub(crate) generated_at: &'a str,
    pub(crate) finished: bool,
}

impl Pages<'_> {
    /// Writes every page it can. Gives the outputs per level address, sorted by path, and what
    /// could not be written (`<path>: <error>`). A level with a page that could not be written
    /// is left out of the outputs, so its line keeps naming what it named.
    pub(crate) fn write(
        &self,
        entries: &BTreeMap<String, Entry>,
    ) -> (BTreeMap<String, Vec<Output>>, Vec<String>) {
        let version = rezzer_pipeline::VERSION;
        let index = Index::build(entries);
        let mut outputs: BTreeMap<String, Vec<Output>> = BTreeMap::new();
        let mut failed: Vec<String> = Vec::new();
        let mut broken: BTreeSet<String> = BTreeSet::new();
        let mut any = false;
        let shown = |address: &str, name: &str, e: io::Error| format!("{address}/{name}: {e}");
        for &address in index.levels.keys() {
            let facts = index.facts(address, PAGE_ITEMS);
            let md = render_level_overview(&facts, self.finished, self.generated_at, version);
            match self.put(address, &[(OVERVIEW_FILE.to_string(), md)]) {
                Ok((list, wrote)) => {
                    any |= wrote;
                    outputs.entry(address.to_string()).or_default().extend(list);
                }
                Err(e) => {
                    failed.push(shown(address, OVERVIEW_FILE, e));
                    broken.insert(address.to_string());
                }
            }
        }
        let run_title = index.root_title(self.run_leaf);
        let pages = cut_pages(
            not_read_lines(entries, &run_title),
            self.part_size,
            &run_title,
            version,
        );
        let count = pages.len();
        let files: Vec<(String, String)> = pages
            .iter()
            .enumerate()
            .map(|(i, lines)| {
                let md =
                    render_not_read(lines, i + 1, count, &run_title, self.generated_at, version);
                (not_read_file(i + 1), md)
            })
            .collect();
        if !files.is_empty() {
            match self.put(self.run_leaf, &files) {
                Ok((list, wrote)) => {
                    any |= wrote;
                    outputs
                        .entry(self.run_leaf.to_string())
                        .or_default()
                        .extend(list);
                }
                Err(e) => {
                    failed.push(shown(self.run_leaf, &not_read_file(1), e));
                    broken.insert(self.run_leaf.to_string());
                }
            }
        }
        if any
            && let Some(tmp) = self.tmp
            && let Err(e) = tmp.sync()
        {
            // The pages are in place, but their names may not survive a crash: no line names
            // them yet, so the next run writes them again.
            failed.push(format!("{}: {e}", tmp.path().display()));
            return (BTreeMap::new(), failed);
        }
        for address in &broken {
            outputs.remove(address);
        }
        for list in outputs.values_mut() {
            list.sort_by(|a, b| a.path.cmp(&b.path));
        }
        (outputs, failed)
    }

    /// Writes `files` (name, Markdown) into the folder of `address` and syncs it when one was
    /// written. Gives the outputs and whether one was written.
    fn put(&self, address: &str, files: &[(String, String)]) -> io::Result<(Vec<Output>, bool)> {
        let folder = level_folder(self.out_root, address)?;
        let mut wrote = false;
        let mut list = Vec::new();
        for (name, md) in files {
            list.push(place(
                &folder,
                self.tmp,
                address,
                name,
                md.as_bytes(),
                &mut wrote,
            )?);
        }
        if wrote {
            folder.sync()?;
        }
        Ok((list, wrote))
    }
}
