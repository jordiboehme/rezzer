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
//!
//! A thread overview (`<run>/_threads/<thread key>.md`, spec section 7) is written for every
//! thread of the mails the journal holds: the run's own reads and the lines it carried, so an
//! incremental run writes the pages a fresh run would. Each is the output of a line of its
//! own, of kind [`JournalKind::Page`], at its address without `.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::io::{self, Read};

use rezzer_pipeline::{ATTACHMENT_DIR, Folder, MAIL_DIR, WriteMode, Written};
use rezzer_render::{
    ChildRef, LevelFacts, MailChild, MailLevelFacts, NotReadLine, ThreadFacts, ThreadMail,
    format_name, not_read_file, not_read_row, render_level_overview, render_not_read,
    render_thread_overview,
};
use sha2::{Digest, Sha256};

use crate::journal::{Entry, JournalKind, LinePart, MailLine, Output, PartRank};

pub use rezzer_render::LIST_CAP;

/// How many children one page of a level's listing holds (spec section 7). The overview shows
/// fewer, see [`rezzer_render::OVERVIEW_ITEMS`].
pub const PAGE_ITEMS: usize = 100;

/// The file name of every level's overview.
pub const OVERVIEW_FILE: &str = "_overview.md";

/// The folder of the thread overviews in the run root (`threads` is a reserved slug, see
/// [`crate::RESERVED_IN_LEVEL`]).
pub const THREADS_DIR: &str = "_threads";

/// The longest thread key that names a page. Rezzer's keys have 24 characters
/// (`mailstore::KEY_HEX`); a journal on disk may hold anything, and a longer key is no key
/// Rezzer made.
const THREAD_KEY_MAX: usize = 64;

/// Whether `key` may name a thread page or stand in a wikilink of one: a key as Rezzer makes
/// it, lower case ASCII letters and digits only, so it is one plain path component that no file
/// system folds onto another and holds no `|` or `]]`. A thread line of a journal edited by
/// hand gets no page, and a mail key of one is in no thread.
fn is_thread_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= THREAD_KEY_MAX
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
}

/// Why a unit or level line stays after its source is gone: its outputs could not all move to
/// `.rezzer/removed/` yet. Such a line is no unit or level of the collection; it is counted as
/// removed, not moved yet, and listed on the not-read pages with the paths still in place, so
/// a stale file is never silent. After a failed move the reason follows (see [`removed_why`]).
pub(crate) const REMOVED_WHY: &str = "removed from the source; its outputs move to .rezzer/removed";

/// The `why` of a removed line: [`REMOVED_WHY`], and after a move that failed, why.
pub(crate) fn removed_why(reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{REMOVED_WHY}; not moved yet: {reason}"),
        None => REMOVED_WHY.to_string(),
    }
}

/// The name of the format of a unit that has none (its file could not be opened as any).
const UNKNOWN_FORMAT: &str = "unknown";

/// The `generated:` time is not counted when the not-read pages are cut: a time of up to this
/// many characters takes the place of this many, so the page borders do not move when only
/// the time changes (an RFC 3339 time with fractions and an offset has 35).
const GENERATED_RESERVE: usize = 64;

/// How the line `e` counts in the mail counts of a run, its summary and its overviews alike:
/// `None` for a line that is no mail unit; else the mail read from it (`None` for a copy line,
/// `same_as`, whose mail is counted where it was read) and how many copies it stands for (a
/// copy line one, and each further copy folded into the line of its mailbox, the copies part
/// of its stamp).
pub(crate) fn mail_count(e: &Entry) -> Option<(Option<&MailLine>, u64)> {
    let mail = e.mail.as_ref().filter(|_| e.kind == JournalKind::Unit)?;
    let folded = crate::walk::stamp_copies(&e.stamp).saturating_sub(1);
    Some(if mail.same_as.is_some() {
        (None, 1 + folded)
    } else {
        (Some(mail), folded)
    })
}

/// The line a mail unit `e` was read from: `e` itself when it is a read mail line, for a copy
/// line (`same_as`) the read mail line it names, found with `read`; `None` for a line that is
/// no mail unit or a copy whose read line is not a read mail line.
pub(crate) fn read_line<'a>(
    e: &'a Entry,
    read: impl FnOnce(&str) -> Option<&'a Entry>,
) -> Option<&'a Entry> {
    let (mail, _) = mail_count(e)?;
    match mail {
        Some(_) => Some(e),
        None => e
            .mail
            .as_ref()
            .and_then(|m| m.same_as.as_deref())
            .and_then(read)
            .filter(|r| matches!(mail_count(r), Some((Some(_), _)))),
    }
}

/// Where a child of a level goes in its list, in an overview and in `rezzer list` alike: levels
/// and other files first, in address order (the sort is stable), then the mails by their
/// instant (`utc_seconds` of their read line, `read`, so dates with other offsets compare as
/// instants and a copy sorts with its mail) and address, the mails without a date last by
/// address.
pub(crate) fn date_order<'a>(e: &'a Entry, read: Option<&Entry>) -> (u8, i64, &'a str) {
    if e.mail.is_none() {
        return (0, 0, "");
    }
    match read
        .and_then(|r| r.mail.as_ref())
        .and_then(|m| m.utc_seconds)
    {
        Some(at) => (1, at, e.address.as_str()),
        None => (2, 0, e.address.as_str()),
    }
}

/// The attachment documents (`attachment/<key>`) a read mail names, at any depth.
pub(crate) fn attachment_parts(mail: &MailLine) -> impl Iterator<Item = &LinePart> {
    mail.parts.iter().filter(|p| {
        p.id.strip_prefix(ATTACHMENT_DIR)
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Whether `e` is the line of a removed unit or level that waits for its outputs to move.
pub(crate) fn is_removed_marker(e: &Entry) -> bool {
    e.why.as_deref().is_some_and(|w| w.starts_with(REMOVED_WHY))
}

fn is_failed(e: &Entry) -> bool {
    e.kind == JournalKind::Unit && e.completeness.as_deref() == Some("failed")
}

/// Whether `e` is counted as not read.
fn is_not_read(e: &Entry) -> bool {
    (e.kind == JournalKind::NotRead && !is_removed_marker(e)) || is_failed(e)
}

/// Whether `e` belongs on the not-read pages: not read, or removed with outputs still in
/// place.
fn is_listed(e: &Entry) -> bool {
    is_not_read(e) || is_removed_marker(e)
}

/// Whether `level` is `up` or lies under it, by whole segments.
fn at_or_under(level: &str, up: &str) -> bool {
    level
        .strip_prefix(up)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `level` and every level above it, innermost first: `a/b/c`, `a/b`, `a`.
fn ancestors(level: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(level), |l| l.rsplit_once('/').map(|(up, _)| up))
}

/// How many levels below the run root `level` is.
fn depth(level: &str) -> usize {
    level.matches('/').count()
}

/// The relative path from the folder of `level` to not-read page `page` at the run root.
fn not_read_href(level: &str, page: usize) -> String {
    format!("{}{}", "../".repeat(depth(level)), not_read_file(page))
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

/// The mail counts of one level's subtree. The mails are the distinct mail keys held there, by
/// a read line or a copy line, each with the facts of its read line; the copies are the copy
/// lines there and the copies folded into its lines (see [`mail_count`]). So a mailbox of
/// copies counts its mails, a store counts each mail once, and the counts of mailboxes may sum
/// above their store's. At the run root each key has its one read line, so the root counts as
/// the run's summary does.
#[derive(Default)]
struct MailAgg<'a> {
    /// Mail unit lines counted, copy lines too: the level holds mail when this is not 0.
    lines: u64,
    /// The mail keys counted, each once.
    keys: BTreeSet<&'a str>,
    copies: u64,
    threads: BTreeSet<&'a str>,
    /// The first and the last dated mail by instant, then address: (seconds, address, date).
    first: Option<(i64, &'a str, &'a str)>,
    last: Option<(i64, &'a str, &'a str)>,
    senders: BTreeMap<&'a str, u64>,
    recipients: BTreeMap<&'a str, u64>,
    /// Each attachment document once, with the smallest rank any mail here gives it, so its
    /// type does not depend on the order of the lines.
    attachments: BTreeMap<&'a str, &'a PartRank>,
}

impl<'a> MailAgg<'a> {
    /// Adds a mail unit line that stands for `copies` copies, read from the line `read` (a copy
    /// line whose read line is not in the journal adds its copies only).
    fn add(&mut self, read: Option<&'a Entry>, copies: u64) {
        self.lines += 1;
        self.copies += copies;
        let Some((e, mail)) = read.and_then(|r| r.mail.as_ref().map(|m| (r, m))) else {
            return;
        };
        if !self.keys.insert(mail.key.as_str()) {
            return;
        }
        if let Some(thread) = mail.thread.as_deref() {
            self.threads.insert(thread);
        }
        if let (Some(at), Some(date)) = (mail.utc_seconds, mail.date.as_deref()) {
            let this = (at, e.address.as_str(), date);
            // Ties go to the smaller address, so the pick does not depend on the line order.
            if self.first.is_none_or(|f| (at, this.1) < (f.0, f.1)) {
                self.first = Some(this);
            }
            if self
                .last
                .is_none_or(|l| at > l.0 || (at == l.0 && this.1 < l.1))
            {
                self.last = Some(this);
            }
        }
        // Each address once per mail.
        let once = |list: &'a [String]| list.iter().map(String::as_str).collect::<BTreeSet<_>>();
        for address in once(&mail.from) {
            *self.senders.entry(address).or_default() += 1;
        }
        for address in once(&mail.to) {
            *self.recipients.entry(address).or_default() += 1;
        }
        for p in attachment_parts(mail) {
            let rank = self.attachments.entry(p.id.as_str()).or_insert(&p.rank);
            if p.rank < **rank {
                *rank = &p.rank;
            }
        }
    }

    /// The facts, counted in the run `run`; `None` when the level holds no mail.
    fn facts(&self, run: &str) -> Option<MailLevelFacts> {
        if self.lines == 0 {
            return None;
        }
        let mut types: BTreeMap<&str, u64> = BTreeMap::new();
        for rank in self.attachments.values() {
            *types.entry(rank.mime.as_str()).or_default() += 1;
        }
        Some(MailLevelFacts {
            run: run.to_string(),
            mails: self.keys.len() as u64,
            threads: self.threads.len() as u64,
            copies: self.copies,
            first_date: self.first.map(|f| f.2.to_string()),
            last_date: self.last.map(|l| l.2.to_string()),
            top_senders: top(&self.senders, LIST_CAP),
            senders: self.senders.len() as u64,
            top_recipients: top(&self.recipients, LIST_CAP),
            recipients: self.recipients.len() as u64,
            attachments_by_type: top(&types, usize::MAX),
            attachments: self.attachments.len() as u64,
        })
    }
}

/// The first `cap` names of `counts`, count descending, then name bytes.
fn top(counts: &BTreeMap<&str, u64>, cap: usize) -> Vec<(String, u64)> {
    let mut list: Vec<(&str, u64)> = counts.iter().map(|(k, n)| (*k, *n)).collect();
    list.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.as_bytes().cmp(b.0.as_bytes()))
    });
    list.into_iter()
        .take(cap)
        .map(|(k, n)| (k.to_string(), n))
        .collect()
}

/// The counts of one level's subtree.
#[derive(Default)]
struct Agg<'a> {
    units: u64,
    levels: u64,
    size: u64,
    losses: u64,
    not_read: u64,
    /// Removed units and levels whose outputs are still in place.
    removed: u64,
    formats: BTreeMap<String, u64>,
    first: Option<&'a str>,
    last: Option<&'a str>,
    /// The largest units, at most [`LIST_CAP`], size descending, then address bytes; a mail
    /// key once, by its largest unit (a read line and its copy lines are one mail).
    largest: Vec<&'a Entry>,
    /// The units that are no mail unit: with `mail_keys` the units `largest` picks from.
    plain_units: u64,
    /// The keys of the mail units, copy lines too, each once.
    mail_keys: BTreeSet<&'a str>,
    newest: Option<&'a Entry>,
    oldest: Option<&'a Entry>,
    mail: MailAgg<'a>,
}

impl<'a> Agg<'a> {
    /// Adds the unit `e`, a mail unit read from the line `read` (see [`read_line`]).
    fn add_unit(&mut self, e: &'a Entry, read: Option<&'a Entry>) {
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
        let key = e.mail.as_ref().map(|m| m.key.as_str());
        match key {
            Some(key) => {
                self.mail_keys.insert(key);
            }
            None => self.plain_units += 1,
        }
        // A mail key is listed once, by its largest unit: a smaller unit of a listed key stays
        // out, a larger one takes its place. The pick does not depend on the line order: a unit
        // cut from the list had LIST_CAP larger units of other keys before it.
        let listed = key.and_then(|key| {
            self.largest
                .iter()
                .position(|x| x.mail.as_ref().is_some_and(|m| m.key == key))
        });
        let wins = listed.is_none_or(|i| size_key(e) < size_key(self.largest[i]));
        if wins {
            if let Some(i) = listed {
                self.largest.remove(i);
            }
            let at = self.largest.partition_point(|x| size_key(x) < size_key(e));
            if at < LIST_CAP {
                self.largest.insert(at, e);
                self.largest.truncate(LIST_CAP);
            }
        }
        if let Some((_, copies)) = mail_count(e) {
            self.mail.add(read, copies);
        }
    }
}

/// The levels of a journal with their counts and direct children, built in one pass over the
/// lines (each line is added to its level and the levels above it).
struct Index<'a> {
    levels: BTreeMap<&'a str, (&'a Entry, Agg<'a>)>,
    /// The direct unit and level children of each level, in list order ([`date_order`]).
    children: BTreeMap<&'a str, Vec<&'a Entry>>,
    /// The first not-read page that holds a line at or under each level (page 1 when unset).
    first_page: HashMap<&'a str, usize>,
    /// The not-read page of each listed line, by its journal key.
    line_page: HashMap<&'a str, usize>,
    /// Levels whose contents this run could not read.
    unknown: Vec<String>,
    /// The mail unit lines that were read (not copy lines), by address: a copy line's subject,
    /// date and counted facts are its read copy's.
    read_mails: HashMap<&'a str, &'a Entry>,
}

impl<'a> Index<'a> {
    /// Builds the index over `entries`, the journal lines in key order.
    fn build(entries: &[&'a Entry]) -> Index<'a> {
        let mut levels: BTreeMap<&str, (&Entry, Agg)> = entries
            .iter()
            .copied()
            .filter(|e| e.kind == JournalKind::Level && !is_removed_marker(e))
            .map(|e| (e.address.as_str(), (e, Agg::default())))
            .collect();
        let mut children: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        // The read lines first, so a copy line finds its read line whatever the line order.
        let read_mails: HashMap<&str, &Entry> = entries
            .iter()
            .copied()
            .filter(|e| matches!(mail_count(e), Some((Some(_), _))))
            .map(|e| (e.address.as_str(), e))
            .collect();
        for &e in entries {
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
                JournalKind::Level | JournalKind::NotRead if is_removed_marker(e) => {
                    for up in ancestors(&e.parent) {
                        if let Some((_, agg)) = levels.get_mut(up) {
                            agg.removed += 1;
                        }
                    }
                }
                JournalKind::Level => {}
                JournalKind::Unit => {
                    children.entry(e.parent.as_str()).or_default().push(e);
                    let read = read_line(e, |a| read_mails.get(a).copied());
                    for up in ancestors(&e.parent) {
                        if let Some((_, agg)) = levels.get_mut(up) {
                            agg.add_unit(e, read);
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
                JournalKind::NotRead | JournalKind::Page => {}
            }
        }
        for list in children.values_mut() {
            list.sort_by_key(|e| date_order(e, read_line(e, |a| read_mails.get(a).copied())));
        }
        Index {
            levels,
            children,
            first_page: HashMap::new(),
            line_page: HashMap::new(),
            unknown: Vec::new(),
            read_mails,
        }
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
        // A mail's document lies in `mail/` under the output root, above the level folders. A
        // copy that was not read (`same_as`) links the document of the copy that was.
        let mail = e
            .mail
            .as_ref()
            .map(|m| (format!("{MAIL_DIR}/{}.md", m.key), m.same_as.is_some()))
            .filter(|(path, copy)| *copy || e.outputs.iter().any(|o| o.path == *path))
            .map(|(path, _)| path);
        let read = self.read_of(e);
        // The mail is linked only when its read line holds the document, so the link goes to
        // a file the run wrote; never by a relative path into `mail/`.
        let held = mail
            .as_ref()
            .filter(|path| read.is_some_and(|r| r.outputs.iter().any(|o| o.path == **path)));
        let linked = held.and(e.mail.as_ref()).map(|m| MailChild {
            key: m.key.clone(),
            subject: read.and_then(|r| r.title.clone()),
        });
        let href = if e.outputs.iter().any(|o| o.path == main) {
            format!("{rel}.md")
        } else if let Some(path) = held {
            format!("{}{path}", "../".repeat(level.split('/').count()))
        } else {
            // No file of its own: it is checked on the not-read page that holds its line. A
            // copy whose read copy wrote no document is on no page itself: its read line's page.
            let same_as = e.mail.as_ref().and_then(|m| m.same_as.as_deref());
            let page = self
                .line_page
                .get(e.address.as_str())
                .or_else(|| same_as.and_then(|a| self.line_page.get(a)))
                .copied();
            not_read_href(level, page.unwrap_or(1))
        };
        ChildRef {
            name: e.address.rsplit('/').next().unwrap_or_default().to_string(),
            href,
            kind: "unit",
            size: e.size,
            // A mail's date is its `Date` as the mail writes it; a copy's is its read copy's.
            date: match &e.mail {
                Some(_) => read
                    .and_then(|r| r.mail.as_ref())
                    .and_then(|m| m.date.clone())
                    .or_else(|| e.date.clone()),
                None => e.date.clone(),
            },
            losses: e.losses,
            mail: linked,
        }
    }

    /// The line the mail unit `e` was read from (see [`read_line`]).
    fn read_of<'b>(&'b self, e: &'b Entry) -> Option<&'b Entry> {
        read_line(e, |a| self.read_mails.get(a).copied())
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
            not_read_href: (agg.not_read + agg.removed > 0).then(|| {
                let page = self.first_page.get(level).copied();
                not_read_href(level, page.unwrap_or(1))
            }),
            by_format,
            first_date: agg.first.map(str::to_string),
            last_date: agg.last.map(str::to_string),
            largest: agg
                .largest
                .iter()
                .map(|e| self.unit_ref(level, e))
                .collect(),
            largest_total: agg.plain_units + agg.mail_keys.len() as u64,
            newest: agg.newest.map(|e| self.unit_ref(level, e)),
            oldest: agg.oldest.map(|e| self.unit_ref(level, e)),
            children,
            children_total: all.len() as u64,
            pages: all.len().div_ceil(page_items) as u64,
            removed: agg.removed,
            contents_unknown: self.unknown.iter().any(|u| at_or_under(level, u)),
            mail: agg.mail.facts(ancestors(level).last().unwrap_or(level)),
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
            mail: None,
        }
    }
}

/// The counted facts of `level`: counts over its whole subtree; `children` is the first page of
/// its direct children (units and levels, in list order), `page_items` long.
pub fn facts(entries: &BTreeMap<String, Entry>, level: &str, page_items: usize) -> LevelFacts {
    let list: Vec<&Entry> = entries.values().collect();
    Index::build(&list).facts(level, page_items)
}

/// The mails of one thread, each key once, from its read line.
#[derive(Default)]
struct ThreadAgg<'a> {
    /// The read lines by mail key.
    mails: BTreeMap<&'a str, &'a Entry>,
}

impl ThreadAgg<'_> {
    fn facts(&self, key: &str, run: &str) -> ThreadFacts {
        let mut lines: Vec<&Entry> = self.mails.values().copied().collect();
        lines.sort_by_key(|e| date_order(e, Some(e)));
        let mut first: Option<(i64, &str, &str)> = None;
        let mut last: Option<(i64, &str, &str)> = None;
        let mut people: BTreeMap<&str, u64> = BTreeMap::new();
        for e in &lines {
            let Some(mail) = e.mail.as_ref() else {
                continue;
            };
            if let (Some(at), Some(date)) = (mail.utc_seconds, mail.date.as_deref()) {
                let this = (at, e.address.as_str(), date);
                // Ties go to the smaller address, as in the level overviews.
                if first.is_none_or(|f| (at, this.1) < (f.0, f.1)) {
                    first = Some(this);
                }
                if last.is_none_or(|l| at > l.0 || (at == l.0 && this.1 < l.1)) {
                    last = Some(this);
                }
            }
            // Each address once per mail.
            let once: BTreeSet<&str> = mail
                .from
                .iter()
                .chain(&mail.to)
                .map(String::as_str)
                .collect();
            for address in once {
                *people.entry(address).or_default() += 1;
            }
        }
        let mails: Vec<ThreadMail> = lines
            .iter()
            .take(LIST_CAP)
            .filter_map(|e| {
                let mail = e.mail.as_ref()?;
                Some(ThreadMail {
                    key: mail.key.clone(),
                    date: mail.date.clone(),
                    from: mail.from.first().cloned(),
                    subject: e.title.clone(),
                    replies_to: mail.replies_to.clone().filter(|r| is_thread_key(r)),
                })
            })
            .collect();
        let participants: Vec<String> =
            top(&people, LIST_CAP).into_iter().map(|(a, _)| a).collect();
        ThreadFacts {
            key: key.to_string(),
            run: run.to_string(),
            more: (lines.len() - mails.len()) as u64,
            more_participants: (people.len() - participants.len()) as u64,
            mails,
            participants,
            first_date: first.map(|f| f.2.to_string()),
            last_date: last.map(|l| l.2.to_string()),
        }
    }
}

/// The threads of the mail read lines of `entries`, by thread key: each mail key once (a copy
/// line's mail is its read line's). Lines without a thread key, or with one that may not name
/// a file ([`is_thread_key`]), are in no thread.
fn threads<'a>(entries: &[&'a Entry]) -> BTreeMap<&'a str, ThreadAgg<'a>> {
    let mut threads: BTreeMap<&str, ThreadAgg> = BTreeMap::new();
    for &e in entries {
        let Some((Some(mail), _)) = mail_count(e) else {
            continue;
        };
        let Some(thread) = mail.thread.as_deref().filter(|t| is_thread_key(t)) else {
            continue;
        };
        if !is_thread_key(&mail.key) {
            continue;
        }
        // Lines come in key order: the first read line of a key is the one listed.
        threads
            .entry(thread)
            .or_default()
            .mails
            .entry(mail.key.as_str())
            .or_insert(e);
    }
    threads
}

/// The facts of every thread of the mails in `entries` (see [`THREADS_DIR`]), counted in the
/// run `run`, by thread key.
pub fn thread_facts(entries: &BTreeMap<String, Entry>, run: &str) -> Vec<ThreadFacts> {
    let list: Vec<&Entry> = entries.values().collect();
    threads(&list)
        .iter()
        .map(|(key, agg)| agg.facts(key, run))
        .collect()
}

/// One page of the direct children of `level` (units and levels, in list order), `page`
/// 1-based, with the journal entry of each and how many children the level has.
pub(crate) fn child_page<'a>(
    entries: &'a BTreeMap<String, Entry>,
    level: &str,
    page_items: usize,
    page: usize,
) -> (Vec<(&'a Entry, ChildRef)>, u64) {
    let list: Vec<&Entry> = entries.values().collect();
    let index = Index::build(&list);
    let all = index.children.get(level).map_or(&[][..], Vec::as_slice);
    let page_items = page_items.max(1);
    let items = all
        .iter()
        .skip(page.saturating_sub(1).saturating_mul(page_items))
        .take(page_items)
        .map(|c| (*c, index.child_ref(level, c)))
        .collect();
    (items, all.len() as u64)
}

/// The not-read lines of the journal, in key order. A walk loss shows the level it belongs to,
/// never its journal key.
fn not_read_lines<'a>(entries: &[&'a Entry], root_title: &str) -> Vec<(&'a Entry, NotReadLine)> {
    entries
        .iter()
        .copied()
        .filter(|e| is_listed(e))
        .map(|e| {
            let what = if is_removed_marker(e) {
                // The files still in place, so the stale ones are named where they are.
                e.outputs
                    .iter()
                    .chain(&e.pending)
                    .map(|o| o.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                e.what.clone().unwrap_or_else(|| {
                    (if e.kind == JournalKind::Unit {
                        "file"
                    } else {
                        ""
                    })
                    .to_string()
                })
            };
            let line = NotReadLine {
                address: if e.address.contains("//") {
                    e.parent.clone()
                } else {
                    e.address.clone()
                },
                source: resource(root_title, &e.source),
                what,
                why: e.why.clone().unwrap_or_else(|| {
                    e.completeness
                        .clone()
                        .map_or_else(String::new, |c| format!("read {c}"))
                }),
            };
            (e, line)
        })
        .collect()
}

/// The not-read lines cut into pages: a page closes before the line that would bring its
/// estimate (`rezzer_render::estimate_tokens`, characters divided by four) to the part size. A
/// page holds at least one line, so a single line longer than a page makes a page of its own
/// over the size. `part_size == 0` is one page.
fn cut_pages<T>(
    lines: Vec<(T, NotReadLine)>,
    part_size: usize,
    run_title: &str,
    rezzer_version: &str,
) -> Vec<Vec<(T, NotReadLine)>> {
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
        let row = not_read_row(&line.1).chars().count();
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

/// The not-read pages of the run `run_leaf`, counted from `entries` and rendered as the end of
/// a run renders them (see [`Pages::prepare`]), without writing them: for a navigation of a run
/// that is not finished, or whose page file is missing. Empty when nothing was left unread.
pub(crate) fn not_read_pages(
    entries: &BTreeMap<String, Entry>,
    run_leaf: &str,
    part_size: usize,
    generated_at: &str,
) -> Vec<String> {
    let version = rezzer_pipeline::VERSION;
    let list: Vec<&Entry> = entries.values().collect();
    let run_title = Index::build(&list).root_title(run_leaf);
    let pages = cut_pages(
        not_read_lines(&list, &run_title),
        part_size,
        &run_title,
        version,
    );
    let count = pages.len();
    pages
        .into_iter()
        .enumerate()
        .map(|(i, page)| {
            let lines: Vec<NotReadLine> = page.into_iter().map(|(_, line)| line).collect();
            render_not_read(&lines, i + 1, count, &run_title, generated_at, version)
        })
        .collect()
}

/// The lines of `a` and `b` in key order (the keys of the two are distinct).
fn merged<'a>(a: &'a BTreeMap<String, Entry>, b: &'a BTreeMap<String, Entry>) -> Vec<&'a Entry> {
    let mut list: Vec<(&String, &Entry)> = a.iter().chain(b.iter()).collect();
    if !b.is_empty() {
        list.sort_by(|x, y| x.0.cmp(y.0));
    }
    list.into_iter().map(|(_, e)| e).collect()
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
        size: None,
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
        unknown: &[],
    };
    let prepared = pages.prepare(entries, &BTreeMap::new());
    let (outputs, mut failed) = pages.write(&prepared);
    if failed.is_empty() {
        Ok(outputs)
    } else {
        Err(io::Error::other(failed.remove(0)))
    }
}

/// The address of the folder of thread overviews of the run `run_leaf`; the pages in it are
/// `<that>/<key>.md`, each the output of the [`JournalKind::Page`] line `<that>/<key>`.
pub(crate) fn threads_address(run_leaf: &str) -> String {
    format!("{run_leaf}/{THREADS_DIR}")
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
    /// Levels whose contents this run could not read: their overviews and those below say
    /// so ([`rezzer_render::LABEL_NOT_READ_THIS_RUN`]).
    pub(crate) unknown: &'a [String],
}

/// The pages of a run, rendered and not written yet: per level address, the file names and
/// their Markdown. The thread overviews are under [`threads_address`], which is no level.
pub(crate) struct Prepared {
    files: BTreeMap<String, Vec<(String, String)>>,
}

impl Prepared {
    /// The output paths each level will name, so a caller can journal them before they are
    /// written.
    pub(crate) fn planned(&self) -> impl Iterator<Item = (&str, Vec<String>)> {
        self.files.iter().map(|(address, files)| {
            let paths = files
                .iter()
                .map(|(name, _)| format!("{address}/{name}"))
                .collect();
            (address.as_str(), paths)
        })
    }
}

impl Pages<'_> {
    /// Counts and renders every page: an overview per level, the not-read pages at the run
    /// root and a thread overview per thread. A level's not-read link goes to the first page
    /// that holds a line of it.
    ///
    /// `extra` holds lines that are not in `entries` but count as if they were (the lines of
    /// removed files that are expected to stay in place, see the engine); their keys are not
    /// in `entries`.
    pub(crate) fn prepare(
        &self,
        entries: &BTreeMap<String, Entry>,
        extra: &BTreeMap<String, Entry>,
    ) -> Prepared {
        let version = rezzer_pipeline::VERSION;
        let list = merged(entries, extra);
        let entries = &list[..];
        let mut index = Index::build(entries);
        index.unknown = self.unknown.to_vec();
        let run_title = index.root_title(self.run_leaf);
        let pages = cut_pages(
            not_read_lines(entries, &run_title),
            self.part_size,
            &run_title,
            version,
        );
        for (i, page) in pages.iter().enumerate() {
            for (e, _) in page {
                index.line_page.insert(e.address.as_str(), i + 1);
                for up in ancestors(&e.parent) {
                    index.first_page.entry(up).or_insert(i + 1);
                }
            }
        }
        let mut files: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for &address in index.levels.keys() {
            let facts = index.facts(address, PAGE_ITEMS);
            let md = render_level_overview(&facts, self.finished, self.generated_at, version);
            files
                .entry(address.to_string())
                .or_default()
                .push((OVERVIEW_FILE.to_string(), md));
        }
        let count = pages.len();
        for (i, page) in pages.into_iter().enumerate() {
            let lines: Vec<NotReadLine> = page.into_iter().map(|(_, line)| line).collect();
            let md = render_not_read(&lines, i + 1, count, &run_title, self.generated_at, version);
            files
                .entry(self.run_leaf.to_string())
                .or_default()
                .push((not_read_file(i + 1), md));
        }
        for (key, agg) in threads(entries) {
            let facts = agg.facts(key, self.run_leaf);
            let md = render_thread_overview(&facts, self.finished, self.generated_at, version);
            files
                .entry(threads_address(self.run_leaf))
                .or_default()
                .push((format!("{key}.md"), md));
        }
        Prepared { files }
    }

    /// Writes every page it can. Gives the outputs per level address, sorted by path, and what
    /// could not be written (`<path>: <error>`). A level with a page that could not be written
    /// is left out of the outputs, so its line keeps naming what it named.
    pub(crate) fn write(
        &self,
        prepared: &Prepared,
    ) -> (BTreeMap<String, Vec<Output>>, Vec<String>) {
        let mut outputs: BTreeMap<String, Vec<Output>> = BTreeMap::new();
        let mut failed: Vec<String> = Vec::new();
        let mut any = false;
        let threads_at = threads_address(self.run_leaf);
        for (address, files) in &prepared.files {
            if *address == threads_at {
                // Each thread overview is its own line's output: one that cannot be written
                // leaves the others named.
                let (mut list, wrote, mut bad) = self.put_each(address, files);
                any |= wrote;
                failed.append(&mut bad);
                if !list.is_empty() {
                    list.sort_by(|a, b| a.path.cmp(&b.path));
                    outputs.insert(address.clone(), list);
                }
                continue;
            }
            match self.put(address, files) {
                Ok((mut list, wrote)) => {
                    any |= wrote;
                    list.sort_by(|a, b| a.path.cmp(&b.path));
                    outputs.insert(address.clone(), list);
                }
                Err((name, e)) => failed.push(format!("{address}/{name}: {e}")),
            }
        }
        if any
            && let Some(tmp) = self.tmp
            && let Err(e) = tmp.sync()
        {
            // The pages are in place, but their names may not survive a crash: the lines keep
            // naming them as pending, and the next run writes them again.
            failed.push(format!("{}: {e}", tmp.path().display()));
            return (BTreeMap::new(), failed);
        }
        (outputs, failed)
    }

    /// As [`Pages::put`], but a file that cannot be written does not stop the others: gives
    /// the outputs written, whether one was written, and what could not be written
    /// (`<path>: <error>`). The folder is synced once.
    fn put_each(
        &self,
        address: &str,
        files: &[(String, String)],
    ) -> (Vec<Output>, bool, Vec<String>) {
        let mut failed = Vec::new();
        let folder = match level_folder(self.out_root, address) {
            Ok(folder) => folder,
            Err(e) => {
                let first = files.first().map(|(n, _)| n.as_str()).unwrap_or_default();
                return (Vec::new(), false, vec![format!("{address}/{first}: {e}")]);
            }
        };
        let mut wrote = false;
        let mut list = Vec::new();
        for (name, md) in files {
            match place(&folder, self.tmp, address, name, md.as_bytes(), &mut wrote) {
                Ok(out) => list.push(out),
                Err(e) => failed.push(format!("{address}/{name}: {e}")),
            }
        }
        if wrote && let Err(e) = folder.sync() {
            // The names may not survive a crash: the lines keep them pending.
            failed.push(format!("{address}: {e}"));
            return (Vec::new(), false, failed);
        }
        (list, wrote, failed)
    }

    /// Writes `files` (name, Markdown) into the folder of `address` and syncs it when one was
    /// written. Gives the outputs and whether one was written; the error names the file.
    fn put(
        &self,
        address: &str,
        files: &[(String, String)],
    ) -> Result<(Vec<Output>, bool), (String, io::Error)> {
        let first = files.first().map(|(n, _)| n.clone()).unwrap_or_default();
        let folder = level_folder(self.out_root, address).map_err(|e| (first.clone(), e))?;
        let mut wrote = false;
        let mut list = Vec::new();
        for (name, md) in files {
            let out = place(&folder, self.tmp, address, name, md.as_bytes(), &mut wrote)
                .map_err(|e| (name.clone(), e))?;
            list.push(out);
        }
        if wrote {
            folder.sync().map_err(|e| (first, e))?;
        }
        Ok((list, wrote))
    }
}
