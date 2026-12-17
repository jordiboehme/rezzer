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
//! A [`Journal`] appends through a handle on the file; [`compact`] replaces the file, so it
//! takes the handle and gives back a new one (an old handle would append to the unlinked
//! file and lose the lines). [`rewrite`] is for the time when no handle is open.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::time::{Duration, Instant};

use rezzer_limits::Clock;
use rezzer_model::FormatId;
use rezzer_pipeline::{ATTACHMENT_DIR, Folder, MAIL_DIR, WriteMode, is_plain_component};
use serde::{Deserialize, Serialize};

use crate::error::ConvertError;
use crate::state::{STATE_DIR, tmp_folder};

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
    /// A page the run writes itself that belongs to no level: a thread overview,
    /// `<run>/_threads/<thread key>`, its one output the page. Counted nowhere; written again
    /// at the end of every run, and moved like the run's other pages when its thread is gone.
    Page,
}

/// An output file of a unit, relative to the output root (so mail outputs at `mail/<key>.md`
/// fit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub path: String,
    pub sha256: String,
    /// The bytes of the file `sha256` is of, when the run that wrote it knew them: a file of
    /// another size is not the recorded file, without a hash. Written only when known, so a
    /// line of an older Rezzer reads as before (no size: the file is hashed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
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
    /// for a level that is not a container. A not-read line of a unit keeps the stamp of the
    /// unit's last read (empty when it was never read).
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
    /// The last read of a unit was cut by a stop that depends on time (the time limit, a
    /// reader's own share of it, a cancel). Its result depends on the machine's load, so the
    /// unit is read again on every run until a read is not cut. Written only when set, so the
    /// other lines keep their bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub time_cut: bool,
    /// The last read of a unit was not complete because the file is protected with a password
    /// (the read gave a loss with the reason `encrypted`). When a request has a password the
    /// unit is read again, so a wrong password is corrected by running again with the right
    /// one; without a password it stays as it is. Only this flag is stored, never a password
    /// or anything made from one. Written only when set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
    /// A not-read line whose reason depends only on the source's bytes (its `stamp`) and the
    /// settings: an archive member past a limit, with damaged data, or an archive inside that
    /// cannot be read. It is not read again while its stamp and the settings stay, so an
    /// unchanged archive is not opened for it. Causes that can pass (an I/O error, a held
    /// output, a file that changed while read) never set it. Written only when set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    /// Outputs an earlier line named that this line does not, and that are not moved into
    /// `.rezzer/removed/` yet: the old picture of a unit read again without it, or the outputs
    /// of a unit whose source is gone. Written with the line that stops naming them, so a run
    /// that ends early (a stop, a cut walk, a crash) never loses track of them; the end of a
    /// run on a complete walk moves them and clears the list. Written only when not empty, so
    /// the other lines keep their bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Output>,
    /// The mail of a mail unit: what the mail's overviews, order and copies need without
    /// opening its document. A mail unit's outputs lie under the output root (`mail/<key>.md`,
    /// `attachment/<key>.md` and their parts and assets, see [`unit_outputs`]), and they are
    /// every file the mail's read made: its attachments, forwards and the files in those have
    /// no lines of their own. Written only for a mail, so the other lines keep their bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailLine>,
    /// The message file the walk hashed for this unit's stamp (an Apple Mail `.emlx`): a later
    /// walk that finds that file at the same file stamp takes the hash from here instead of
    /// reading the whole message again, so a flag change (Apple Mail rewrites the property
    /// list after the message) hashes only the files it changed. A line without it (another
    /// kind of unit, or a line of an older Rezzer) makes the walk hash the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<SeenFile>,
}

/// A message file as the walk saw it when it hashed the message (see [`Entry::seen`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenFile {
    /// Its source-relative path.
    pub source: String,
    /// Its file stamp (`f:<size>:<modified_ns>`) from the open file the hash was read from.
    pub stamp: String,
    /// The SHA-256 (lower case hex) of the message it holds (of an `.emlx`, the counted
    /// message).
    pub sha256: String,
}

/// The mail of a journal line (see [`Entry::mail`]). Only the mail's own header facts are
/// kept, never the account's addresses: `direction` is the only trace of them. Empty fields are
/// left out of the line, and a field a later Rezzer adds reads as empty from an older line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MailLine {
    /// The mail's key: its document is `mail/<key>.md`.
    pub key: String,
    /// The address of the line of the copy that was read, on the line of a copy that was not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_as: Option<String>,
    /// On the line of the copy that was read: the SHA-256 of the sorted addresses of the
    /// copies and the read copy's address, so a copy that comes or goes is seen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The thread key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The `From` addresses, lowercased, without display names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// The `To` and then the `Cc` addresses, lowercased, without display names, at most
    /// `mimeparts::Caps::max_list_items` (overviews cap their own lists).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    /// The `Date` as RFC 3339 with the mail's own offset, as in the document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// The instant of `date` in seconds since 1970, for date order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utc_seconds: Option<i64>,
    /// The copy lies in a Sent mailbox of a known layout (Maildir, Apple Mail, Thunderbird, an
    /// mbox file) or is a message of a Takeout mbox with the Gmail `Sent` label: its `from`
    /// addresses are the account's, also while its mailbox is carried.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub in_sent: bool,
    /// The account folder the store layout shows, as the document's `mail_account`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// `sent` or `received`, as the document says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    /// The key of the mail named by `In-Reply-To` (the first one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replies_to: Option<String>,
    /// The attachments, one per key, in mail order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<LineAttachment>,
    /// The keys of the forwarded mails, in mail order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<String>,
    /// Every derived document the mail's read gave, at any depth (attachments, forwards and
    /// the parts in those), by id: the names the mail's own parts give it and the rank of its
    /// best holder in the mail. A later run takes the names of the mails it does not read from
    /// here, and sees when a shared part's names or best holder change.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<LinePart>,
    /// The key of every forwarded mail met at any depth, read or not (a forward whose key is
    /// a unit of the run is that unit's): a later run reads the mail again when such a unit
    /// comes or goes. Sorted, each once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forward_keys: Vec<String>,
}

/// A derived document of a mail line (see [`MailLine::parts`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LinePart {
    /// The document without `.md`: `attachment/<key>` or `mail/<key>`.
    pub id: String,
    /// The names the mail's own parts give it, sorted, each once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// The facts of the mail's best holder of it (the smallest rank).
    pub rank: PartRank,
}

/// The facts a holder gives a derived part that its read depends on, in the order that picks
/// the holder whose facts a part is read with: the shallowest, then the smallest hash, media
/// type, chain of mail keys, part id, partial files and mail format. Fields are compared in
/// this order, so one holder is picked whatever the order the holders were met in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PartRank {
    pub depth: u32,
    pub sha256: String,
    pub mime: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The source folders, the message stem and the part id prefix of a partial `.emlx`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<u8>,
}

/// An attachment of a mail line: its key (`attachment/<key>.md`), the first name the mail gives
/// its bytes (every name is in the attachment's document) and its media type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LineAttachment {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub mime: String,
}

/// The output paths a unit's read wrote (`written`: path, SHA-256 and size when known, relative
/// to where the read wrote) as its journal line names them, and the paths that are refused, in
/// order.
///
/// Any other unit writes into its level folder `parent`: a plain relative path, journalled as
/// `<parent>/<path>`. A mail unit (`mail`) writes under the output root: exactly the folders
/// `mail/` and `attachment/` (`MAIL_DIR`, `ATTACHMENT_DIR`, as written, in this case) and a plain path inside one, journalled as it is. A refused path is not journalled;
/// the read that wrote it fails.
pub fn unit_outputs(
    parent: &str,
    mail: bool,
    written: &[(String, String, Option<u64>)],
) -> (Vec<Output>, Vec<String>) {
    let mut outputs = Vec::new();
    let mut refused = Vec::new();
    for (path, sha256, size) in written {
        let parts: Vec<&str> = path.split('/').collect();
        let plain = parts.iter().all(|p| is_plain_component(OsStr::new(p)));
        let at_root = |first: &str| first == MAIL_DIR || first == ATTACHMENT_DIR;
        let ok = plain && (!mail || (parts.len() >= 2 && at_root(parts[0])));
        if !ok {
            refused.push(path.clone());
            continue;
        }
        let path = if mail {
            path.clone()
        } else {
            format!("{parent}/{path}")
        };
        outputs.push(Output {
            path,
            sha256: sha256.clone(),
            size: *size,
        });
    }
    (outputs, refused)
}

impl Entry {
    /// The version written into new entries.
    pub const VERSION: u32 = ENTRY_VERSION;

    /// Every output path the line names: its outputs and its pending outputs. A file a line
    /// names this way is still claimed by it; this is the one test of that, for the clean-up
    /// of a failed read and for the removal step across runs.
    pub(crate) fn named_paths(&self) -> impl Iterator<Item = &str> {
        self.outputs
            .iter()
            .chain(&self.pending)
            .map(|o| o.path.as_str())
    }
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
    folder_syncs: u64,
    /// The clock reading at the last sync (or at the start).
    last_sync: Duration,
    unsynced: u64,
    syncs: u64,
}

impl Journal {
    /// Opens `journal.jsonl` for appending, made when missing, and syncs the state folder so
    /// that the new file's name survives a crash (the loss bound of the sync rule holds from
    /// the first line).
    pub fn open(state: &Folder, clock: Clock) -> io::Result<Journal> {
        let file = state.open_append(JOURNAL_FILE)?;
        state.sync()?;
        Ok(Journal {
            file,
            folder_syncs: 1,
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
    /// (which [`Journal::open`] does).
    pub fn finish(&mut self) -> io::Result<()> {
        let now = self.last_sync;
        self.sync(now)
    }

    /// How many times the state folder was synced by opening (one per open).
    pub fn folder_syncs(&self) -> u64 {
        self.folder_syncs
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

/// What a journal line that does not read as an [`Entry`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TornOrNot {
    /// Cut by a crash while it was written: no newline, and no complete JSON value. Only the
    /// last line can be torn.
    Torn,
    /// A complete JSON object that is no entry this Rezzer knows (a kind, a shape or a version
    /// of a newer Rezzer): whole, so it is refused, never dropped.
    Unknown,
    /// Anything else whole that does not read (damaged bytes, not an object).
    Damaged,
}

/// What the line `raw` (without its newline; `ended` says it had one) that did not read is.
fn torn_or_not(raw: &[u8], ended: bool) -> TornOrNot {
    match serde_json::from_slice::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Object(_)) => TornOrNot::Unknown,
        Ok(_) => TornOrNot::Damaged,
        Err(_) if ended => TornOrNot::Damaged,
        Err(_) => TornOrNot::Torn,
    }
}

/// The journal read back with a bound on its lines (see [`load_bounded`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BoundedLoad {
    /// The lines that were read.
    pub loaded: Loaded,
    /// How many lines were read and parsed (the counted work of one read).
    pub lines_read: u64,
    /// The bytes taken from the file by line reads (the counted work of the bound on time).
    pub bytes_read: u64,
    /// How many lines longer than the line bound were found (the read stops at the first).
    pub lines_too_long: u64,
    /// The bound on lines was reached and the file has more: the rest was not scanned, so
    /// it is not counted (an exact count would need time without a bound).
    pub cut: bool,
}

/// Reads the journal: the last line per address wins. A torn last line (a crash while it was
/// written: no newline, and no complete JSON value) is dropped and sets `torn`; a last line
/// without its newline that reads sets `torn` too. Any other line that does not read, the last
/// one included, is [`ConvertError::State`] naming the line: a whole line of a kind, shape or
/// version this Rezzer does not know was written by a newer one, and dropping it would lose
/// the outputs it names (see [`TornOrNot`]).
pub fn load(state: &Folder) -> Result<Loaded, ConvertError> {
    load_inner(state, u64::MAX, usize::MAX).map(|b| b.loaded)
}

/// As [`load`], for a journal that someone else may have grown: at most `max_lines` lines are
/// parsed, and a line longer than `max_line_bytes` ends the read there (it is never read to its end). What was
/// left out is said in `lines_too_long` and `cut`, so a caller can say it. The memory held is bounded
/// by the entries read and one line, and the time by the bytes up to the line bound.
pub fn load_bounded(
    state: &Folder,
    max_lines: u64,
    max_line_bytes: usize,
) -> Result<BoundedLoad, ConvertError> {
    load_inner(state, max_lines, max_line_bytes)
}

fn load_inner(
    state: &Folder,
    max_lines: u64,
    max_line_bytes: usize,
) -> Result<BoundedLoad, ConvertError> {
    let state_err = |what: String| ConvertError::State(format!("{JOURNAL_FILE}: {what}"));
    let file = match state.open_file(JOURNAL_FILE.as_ref()) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(BoundedLoad::default()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BoundedLoad::default()),
        Err(e) => return Err(state_err(e.to_string())),
    };
    let mut reader = io::BufReader::new(file);
    let mut out = BoundedLoad::default();
    let mut buf = Vec::new();
    let mut index = 0u64;
    loop {
        if out.lines_read >= max_lines {
            // Stop here: whether there is more is all that is said.
            out.cut = !reader
                .fill_buf()
                .map_err(|e| state_err(e.to_string()))?
                .is_empty();
            break;
        }
        buf.clear();
        let cap = max_line_bytes.saturating_add(1) as u64;
        let n = (&mut reader)
            .take(cap)
            .read_until(b'\n', &mut buf)
            .map_err(|e| state_err(e.to_string()))?;
        out.bytes_read += n as u64;
        if n == 0 {
            break;
        }
        index += 1;
        let ended = buf.last() == Some(&b'\n');
        if !ended && buf.len() as u64 >= cap {
            // Longer than the bound: the read stops here and never goes to its end, so the
            // time of one read is bounded by the lines and the line bound, not by the file.
            out.lines_too_long += 1;
            out.cut = true;
            break;
        }
        let at_end = reader
            .fill_buf()
            .map_err(|e| state_err(e.to_string()))?
            .is_empty();
        let last = at_end;
        if !ended {
            out.loaded.torn = true;
        }
        let raw = if ended {
            &buf[..buf.len() - 1]
        } else {
            &buf[..]
        };
        let parsed = std::str::from_utf8(raw)
            .map_err(|e| e.to_string())
            .and_then(parse);
        out.lines_read += 1;
        match parsed {
            Ok(entry) => {
                out.loaded.entries.insert(entry.address.clone(), entry);
            }
            Err(_) if last && torn_or_not(raw, ended) == TornOrNot::Torn => {
                out.loaded.torn = true;
            }
            Err(why) if torn_or_not(raw, ended) == TornOrNot::Unknown => {
                return Err(state_err(format!(
                    "line {index}: {why}. The line is whole, but this Rezzer does not know it: \
                     a newer Rezzer wrote it, so update Rezzer and run again. The journal \
                     stays as it is"
                )));
            }
            Err(why) => {
                return Err(state_err(format!(
                    "line {index}: {why}. The journal cannot be read past this line. Deleting \
                     {STATE_DIR}/{JOURNAL_FILE} makes the next run convert everything again"
                )));
            }
        }
    }
    Ok(out)
}

/// Rewrites the journal sorted by address, one line per address, atomically (unless it holds
/// these bytes already), and syncs the folder; then opens a new handle on the new file, on the
/// same clock. The old handle is finished and dropped (taken by value, so it cannot be used
/// after the file was replaced).
/// The same entries give the same bytes whatever order they were appended in.
pub fn compact(
    state: &Folder,
    entries: &BTreeMap<String, Entry>,
    mut journal: Journal,
) -> io::Result<Journal> {
    journal.finish()?;
    rewrite(state, entries)?;
    let (clock, syncs, folder_syncs) = (journal.clock.clone(), journal.syncs, journal.folder_syncs);
    drop(journal);
    let mut next = Journal::open(state, clock)?;
    next.syncs = syncs;
    next.folder_syncs += folder_syncs;
    Ok(next)
}

/// As [`compact`], for the time when no [`Journal`] is open (after [`load`], before
/// [`Journal::open`]). Do not call it while a handle is open: use [`compact`].
pub fn rewrite(state: &Folder, entries: &BTreeMap<String, Entry>) -> io::Result<()> {
    let mut bytes = Vec::new();
    for e in entries.values() {
        bytes.extend_from_slice(&line_of(e)?);
    }
    // The temporary file goes to tmp/, so a crash leaves it where `open_tmp` cleans. A
    // journal that already holds these bytes stays as it is (its time too), so a re-run with
    // nothing changed changes no file.
    let tmp = tmp_folder(state)?;
    state.write_atomic(
        JOURNAL_FILE,
        &bytes,
        WriteMode::ReplaceIfChanged,
        Some(&tmp),
    )?;
    state.sync()
}

/// The output paths that `before` names and `after` no longer does, sorted. A path that any
/// entry of `after` still names stays (a shared output is removed only when nothing names it).
/// Only `outputs` count on both sides: put the paths to remove into the `outputs` of `before`.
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
