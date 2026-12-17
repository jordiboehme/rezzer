// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mailbox walks: the messages of a Maildir or an Apple Mail mailbox as units, each named by
//! its mail key.
//!
//! A Maildir message is a file in `cur/` or `new/` (`tmp/` holds mail still being written and
//! is never listed). Its identity is its unique name (the file name before `:2,`, `!2,` or
//! `;2,`, [`mailstore::INFO_SEPARATORS`]), so a flag change or a move from `new/` to `cur/`
//! keeps the unit, its source path and its stamp.
//!
//! The walk reads each message's header block, at most `max_header_bytes` (plan's call: the
//! one exception to the walk that opens no content), because the copy choice and the folder
//! list need every copy's key before any read. A message without a Message-ID has a content
//! key, made from its first body part as well: only then the whole message is read, within
//! `max_file_bytes`. A message whose header block is too large or cannot be read is a not-read
//! line with the reason, and the walk goes on.
//!
//! The mailbox's name ([`MailboxPath`]) comes from [`mailstore::mailbox_path`] over the
//! folders of the walk; the unit's address comes from the walk on disk, never from the name.
//!
//! An Apple Mail mailbox (`<name>.mbox/`) keeps its messages as `<n>.emlx` and
//! `<n>.partial.emlx` files in `Messages/` folders: right in the mailbox (older stores) or at
//! any depth under its `<uuid>/Data/` folder (V3 and later). A partial message's large parts
//! are files in the `Attachments/<n>/<part>/` folder next to its `Messages/`. The walk reads
//! each `.emlx` up to the end of its counted message (never the property list after it) and
//! hashes that range: the unit's stamp is the hash (`e:`), and for a partial message also the
//! listing of its attachment folder, so a flag change, which rewrites only the property list,
//! keeps the unit, while a change of the message or of a part file reads it again.
//!
//! Every walk of a mailbox's messages first lists its message folders and makes the mailbox's
//! stamp ([`mailbox_stamp`]) from every entry listed there. A mailbox the journal holds at that
//! stamp, unchanged, is carried ([`super::MailboxCheck`]): no header block is read.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Seek, SeekFrom};

use mailstore::{
    DirEntry, DirKind, GmailLabel, MailboxPath, MailboxRole, emlx_count_line, gmail_label, id_key,
    mailbox_role, normalize_id, parse_gmail_labels,
};
use mailstore::{MboxCaps, MboxEntry, MboxEvent, Splitter};
use mimeparts::Caps;
use rezzer_limits::Limits;
use rezzer_model::MailCopies;
use rezzer_pipeline::{EntryKind, Folder, Meta, is_plain_component};
use rezzer_read_mail::SourceFormat;
use sha2::{Digest, Sha256};

use super::{
    At, COPIES_MARK, ContainerReader, HIDDEN_WHY, LevelItem, MailboxCheck, MailboxStamp, UnitItem,
    WalkLoss, WalkOptions, Walked, file_stamp, message_stamp,
};

/// The mail facts of a message, read from its header block by the walk of its mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailItem {
    /// The mail key, the unit's leaf: the key the read gives (`mail/<key>.md`).
    pub key: String,
    /// The mailbox's name as the mail program shows it; empty when it is not known.
    pub folder: MailboxPath,
    /// The mailbox's role ([`mailbox_role`] of a recognized layout).
    pub role: MailboxRole,
    /// The format of the mailbox the message came from.
    pub source_format: SourceFormat,
    /// The date of the topmost `Received` field, in seconds since 1970 (UTC); `None` without
    /// one or when it does not parse.
    pub delivered_utc: Option<i64>,
    /// The SHA-256 of the message bytes (of an `.emlx`, the counted message), when the walk
    /// read them all; `None` when it read the header block only (a Maildir message with a
    /// Message-ID).
    pub sha256: Option<String>,
    /// The From addresses, lowercased, without display names, at most `max_list_items`.
    pub head_from: Vec<String>,
    /// The labels of `X-Gmail-Labels`, as written, in order: only for a message of a Takeout
    /// export (see [`MailItem::settle_takeout`]); empty for every other copy.
    pub labels: Vec<String>,
    /// The message is one of a Takeout export (`MessageContext::takeout`).
    pub takeout: bool,
    /// The account folder the store layout shows (Apple Mail's `V<n>/<account>/`, Thunderbird's
    /// `Mail/<server>/`); `None` for a Maildir and wherever the layout shows no account.
    pub account: Option<String>,
    /// Set by the copy choice of the run on the copy that is read: how many copies of the mail
    /// the run met and whether their bytes differ; `None` for one copy.
    pub copies: Option<MailCopies>,
    /// Info notes the walk found about the message for its document (an mbox body line that
    /// starts with `From `), each once.
    pub notes: Vec<String>,
    /// The copy's place in its mailbox (a Maildir unique name, an `.emlx` path, an mbox
    /// offset, a loose file's path): only the copy order's last step looks at it, between
    /// copies with equal bytes.
    pub place: String,
    /// The other copies of the mail in this mailbox, before the copy choice: copies of one mail
    /// in one mailbox share the unit's address (the mail key), so the walk gives one unit and
    /// the run's choice may read one of these instead. Empty for one copy.
    pub others: Vec<LevelCopy>,
    /// Set by the copy choice on the copy that is read: the folders of every copy the run met,
    /// sorted, each once.
    pub folders: Vec<MailboxPath>,
    /// Set by the copy choice on the copy that is read: the labels of every copy the run met,
    /// as written, sorted, each once (they join the document's labels as the folders do).
    pub copy_labels: Vec<String>,
    /// Set by the copy choice on the copy that is read: the signature of its copies in other
    /// units (`MailLine::group`); `None` when there are none.
    pub group: Option<String>,
    /// Set by the copy choice on the copy that is read: the direction an earlier read fixed
    /// (`MessageContext::known_direction`).
    pub known_direction: Option<Option<String>>,
    /// Set by the copy choice on the copy that is read: a copy of the mail, walked or carried,
    /// lies in a Sent mailbox (`MessageContext::sent_copy`).
    pub sent_copy: bool,
    /// The item was made from the unit's journal line (a loose file whose line stands): its key
    /// and From addresses only; no header block was read for it.
    pub from_line: bool,
    /// The file stamp (`f:<size>:<modified_ns>`) of the open message file `sha256` is of: set
    /// only for an Apple Mail `.emlx` (see `Entry::seen`).
    pub file: Option<String>,
}

/// A copy of a mail in the same mailbox as its unit's own copy (see [`MailItem::others`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelCopy {
    /// Its mail item (`others` empty).
    pub item: MailItem,
    /// Where it is.
    pub at: At,
    /// Its own stamp, without the copies part.
    pub stamp: String,
    /// Its size in bytes when walked.
    pub size: u64,
    /// Its source path.
    pub source_rel: String,
}

impl MailItem {
    /// An item with the key `key` of a message in `folder` (a mailbox of `role`, `format`),
    /// nothing else known yet.
    pub(crate) fn new(
        key: String,
        folder: MailboxPath,
        role: MailboxRole,
        source_format: SourceFormat,
    ) -> MailItem {
        MailItem {
            key,
            folder,
            role,
            source_format,
            delivered_utc: None,
            sha256: None,
            head_from: Vec::new(),
            labels: Vec::new(),
            takeout: false,
            account: None,
            copies: None,
            notes: Vec::new(),
            place: String::new(),
            others: Vec::new(),
            folders: Vec::new(),
            copy_labels: Vec::new(),
            group: None,
            known_direction: None,
            sent_copy: false,
            from_line: false,
            file: None,
        }
    }

    /// Keeps or drops the labels the mbox walk read for this message, by its file's support:
    /// `takeout` when the file is a Takeout export ([`mailstore::is_takeout`], outside a
    /// Thunderbird profile; spec line 108, plan's call 3). Only there is the field Gmail's own
    /// filing; in a Maildir, an Apple Mail mailbox, a Thunderbird mbox, a loose file or an mbox
    /// without that support it is a header any sender can write, and no label is kept. In a
    /// Takeout export a `Sent` label is Gmail's filing of a mail the account sent, as strong as
    /// a Sent mailbox (plan's call 4): the copy gets the Sent role, so its From addresses are
    /// the account's and the copy order and the lines see it as a Sent copy.
    fn settle_takeout(&mut self, takeout: bool) {
        self.takeout = takeout;
        if !takeout {
            self.labels.clear();
        } else if self
            .labels
            .iter()
            .any(|l| gmail_label(l) == GmailLabel::Sent)
        {
            self.role = MailboxRole::Sent;
        }
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static HEADER_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static MEMBER_UNPACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one unpack of an archive member the copy choice does on this thread (to detect it,
/// key it or hash it).
pub(crate) fn count_member_unpack() {
    #[cfg(debug_assertions)]
    MEMBER_UNPACKS.with(|n| n.set(n.get().saturating_add(1)));
}

/// The archive members the copy choice of this thread unpacked so far (to detect, key or hash
/// them); `None` in a release build, which does not count them. A test reads it before and
/// after a run.
pub fn members_unpacked() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(MEMBER_UNPACKS.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Counts one header block read on this thread.
fn count_header_read() {
    #[cfg(debug_assertions)]
    HEADER_READS.with(|n| n.set(n.get().saturating_add(1)));
}

/// The header blocks the mailbox walks of this thread read so far, the work a mailbox walk
/// does per message; `None` in a release build, which does not count them. A test reads it
/// before and after a walk.
pub fn header_blocks_read() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(HEADER_READS.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static MBOX_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static MESSAGES_HASHED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static MESSAGE_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `n` bytes of mbox messages read on this thread.
#[cfg_attr(not(debug_assertions), allow(unused_variables))]
fn count_message_bytes(n: u64) {
    #[cfg(debug_assertions)]
    MESSAGE_BYTES.with(|c| c.set(c.get().saturating_add(n)));
}

/// The bytes of mbox messages read on this thread so far (a message read again after the
/// split, by a worker or for a content key); `None` in a release build. A test reads it on the
/// calling thread before and after a run: the feeder there reads no message.
pub fn mbox_message_bytes_read() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(MESSAGE_BYTES.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Counts `n` bytes of an mbox file split on this thread.
#[cfg_attr(not(debug_assertions), allow(unused_variables))]
fn count_split(n: u64) {
    #[cfg(debug_assertions)]
    MBOX_BYTES.with(|c| c.set(c.get().saturating_add(n)));
}

/// Counts one message hashed on this thread: to order its copies, or by the walk of an Apple
/// Mail mailbox for the stamp of a message.
pub(crate) fn count_hashed() {
    #[cfg(debug_assertions)]
    MESSAGES_HASHED.with(|c| c.set(c.get().saturating_add(1)));
}

/// The bytes of mbox files the walks of this thread split so far, the work of an mbox walk;
/// `None` in a release build. A test reads it before and after a run.
pub fn mbox_bytes_split() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(MBOX_BYTES.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The messages the walks of this thread hashed so far: to order the copies of one mail (a
/// Maildir message read only for its header block), or for the stamp of an Apple Mail message;
/// `None` in a release build.
pub fn messages_hashed() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(MESSAGES_HASHED.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The stamp of a mailbox from its message list: `b:` and the SHA-256 (lowercase hex) of the
/// entries (unique name, size, modification time in nanoseconds) sorted and without repeats,
/// so the order of a listing never changes it. A message added, removed or changed in size or
/// time changes it; a flag change (a rename that keeps the unique name) does not.
pub fn mailbox_stamp(entries: &[(String, u64, i128)]) -> String {
    let mut sorted: Vec<&(String, u64, i128)> = entries.iter().collect();
    sorted.sort_by(|a, b| (a.0.as_bytes(), a.1, a.2).cmp(&(b.0.as_bytes(), b.1, b.2)));
    sorted.dedup();
    let mut h = Sha256::new();
    for (name, size, modified) in sorted {
        // A listed name holds no NUL, so the fields cannot run together.
        h.update(name.as_bytes());
        h.update(format!("\0{size}\0{modified}\n").as_bytes());
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("b:{hex}")
}

/// A copy of a mail met in one mailbox, before the copy choice: its item (with its place,
/// [`MailItem::place`]) and what the walk makes its unit from.
struct Met<T> {
    item: MailItem,
    data: T,
}

/// The SHA-256 of `bytes`, lowercase hex.
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The SHA-256 of everything `reader` gives, lowercase hex, read in pieces.
fn hash_stream(mut reader: impl Read) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The copies part of the stamp of a unit whose mailbox holds `stamps.len()` copies of its mail
/// (each copy's own stamp): empty for one copy, else the count and a short hash of the sorted
/// stamps, so a copy that comes, goes or changes changes the unit's stamp, whichever copy the
/// run reads. No place is in it: an mbox message keeps its stamp when an earlier one goes.
fn copies_part<'s>(stamps: impl Iterator<Item = &'s str>) -> String {
    let mut all: Vec<&str> = stamps.collect();
    if all.len() < 2 {
        return String::new();
    }
    all.sort_unstable();
    let hash = sha256_hex(all.join("\n").as_bytes());
    format!("{COPIES_MARK}c{}:{}", all.len(), &hash[..16])
}

/// One unit per mail key of `met`, with every copy of that key in the mailbox: the first copy
/// by place is the unit's own, the others go to its [`MailItem::others`] (the run's copy choice
/// picks the one that is read, see `engine::mail::plan_mail`). The unit's stamp is its own
/// copy's stamp and the copies part of all of them ([`copies_part`]). Nothing is hashed or
/// chosen here. `copy_of` gives where a copy is. The units come in the order their keys were
/// first met.
fn units_by_key<T>(
    met: Vec<Met<T>>,
    level: &str,
    mut copy_of: impl FnMut(MailItem, T) -> LevelCopy,
) -> Vec<UnitItem> {
    let mut groups: Vec<Vec<Met<T>>> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for m in met {
        match at.get(&m.item.key) {
            Some(i) => groups[*i].push(m),
            None => {
                at.insert(m.item.key.clone(), groups.len());
                groups.push(vec![m]);
            }
        }
    }
    let mut units = Vec::with_capacity(groups.len());
    for mut group in groups {
        group.sort_by(|a, b| a.item.place.as_bytes().cmp(b.item.place.as_bytes()));
        let mut copies: Vec<LevelCopy> =
            group.into_iter().map(|m| copy_of(m.item, m.data)).collect();
        let part = copies_part(copies.iter().map(|c| c.stamp.as_str()));
        let own = copies.remove(0);
        let mut item = own.item;
        item.others = copies;
        units.push(UnitItem {
            address: format!("{level}/{}", item.key),
            parent: level.to_string(),
            leaf: item.key.clone(),
            source_rel: own.source_rel,
            size: own.size,
            stamp: format!("{}{part}", own.stamp),
            at: own.at,
            mail: Some(Box::new(item)),
        });
    }
    units
}

/// What the stamp of a message of a Takeout export ends with (after `m:<hash>`): the support
/// of its file is part of what its document depends on.
pub(crate) const TAKEOUT_STAMP: &str = "+takeout";

/// What the stamp of a message ends with when its file's labels are not known
/// ([`mailstore::labels_unknown`]): its document holds a note that depends on the file.
pub(crate) const LABELS_UNKNOWN_STAMP: &str = "+labels-unknown";

/// The hash of an mbox message stamp `m:<hash>` (with or without [`TAKEOUT_STAMP`] or
/// [`LABELS_UNKNOWN_STAMP`]).
pub(crate) fn mbox_stamp_hash(stamp: &str) -> Option<&str> {
    let rest = stamp.strip_prefix("m:")?;
    Some(
        rest.strip_suffix(TAKEOUT_STAMP)
            .or_else(|| rest.strip_suffix(LABELS_UNKNOWN_STAMP))
            .unwrap_or(rest),
    )
}

/// The mail item of a loose mail file of a plain folder with the mailbox path `path`, `format`
/// `.eml` or `.emlx`: from its header block (counted in [`header_blocks_read`], at most
/// `max_header_bytes`), the key from its Message-ID. Without one, or when the header block is
/// larger than the cap, the key is the read's own ([`rezzer_read_mail::message_key`] of the
/// message, at most `max_file_bytes`), so a copy folds whatever its header block. An `.emlx`
/// whose count line does not fit its file (0, or more than the file holds) is keyed by the bytes
/// after the count line as a plain message, and one without a count line by the whole file, as
/// its read takes them. The role is `Unknown`: a
/// plain folder is no layout. The error is why no item is made; the file then reads as a unit of
/// its own.
pub(crate) fn loose_item(
    file: &std::fs::File,
    name: &str,
    format: SourceFormat,
    path: &MailboxPath,
    limits: &Limits,
) -> Result<MailItem, String> {
    let size = rezzer_pipeline::file_meta(file)
        .map_err(|e| reason(&e))?
        .size;
    let mut reader = file;
    loose_item_in(&mut reader, size, name, format, path, limits)
}

/// [`loose_item`] of a mail file's bytes (an unpacked archive member): the same key, the same
/// header read (counted), so the walk and the read agree on it.
pub(crate) fn loose_item_bytes(
    bytes: &[u8],
    name: &str,
    format: SourceFormat,
    path: &MailboxPath,
    limits: &Limits,
) -> Result<MailItem, String> {
    let mut reader = io::Cursor::new(bytes);
    loose_item_in(&mut reader, bytes.len() as u64, name, format, path, limits)
}

/// [`loose_item`] of the mail file `reader` of `size` bytes.
fn loose_item_in<R: Read + Seek>(
    reader: &mut R,
    size: u64,
    name: &str,
    format: SourceFormat,
    path: &MailboxPath,
    limits: &Limits,
) -> Result<MailItem, String> {
    let caps = Caps::default();
    count_header_read();
    let io = |e: io::Error| reason(&e);
    let span = emlx_span(reader, size, format).map_err(io)?;
    reader.seek(SeekFrom::Start(span.start)).map_err(io)?;
    let cap = caps.max_header_bytes;
    // An `.emlx` without a count line is keyed by the read's own key of the whole file (below),
    // never by a header block the read may not take as one.
    let head = if span.no_count {
        Head::TooLarge
    } else {
        read_head(&mut reader.by_ref().take(span.len), cap).map_err(io)?
    };
    let message = match head {
        Head::Block(block) => {
            Some(mimeparts::parse(&block, &caps).map_err(|_| WHY_NO_HEADER.to_string())?)
        }
        Head::TooLarge => None,
    };
    if message.as_ref().is_some_and(|m| !has_mail_field(m)) {
        return Err(WHY_NO_HEADER.to_string());
    }
    let id_key_of = |m: &mimeparts::Message| {
        m.envelope
            .message_id
            .as_deref()
            .and_then(normalize_id)
            .map(|id| id_key(&id).as_str().to_string())
    };
    let (key, sha256) = match message.as_ref().and_then(id_key_of) {
        Some(key) => (key, None),
        None => {
            // The read's own key: the counted message with its count line for a sound `.emlx`
            // and the whole file of one without a count line (as the read frames it), else the
            // message bytes as a plain message.
            let (from, key_format) =
                if format == SourceFormat::Emlx && (!span.damaged || span.no_count) {
                    (0, SourceFormat::Emlx)
                } else {
                    (span.start, SourceFormat::Eml)
                };
            let end = span.start.saturating_add(span.len);
            let max = limits.max_file_bytes;
            reader.seek(SeekFrom::Start(from)).map_err(io)?;
            let mut bytes = Vec::new();
            reader
                .by_ref()
                .take(end.saturating_sub(from).min(max.saturating_add(1)))
                .read_to_end(&mut bytes)
                .map_err(io)?;
            if bytes.len() as u64 > max {
                return Err(too_large_for_key(max));
            }
            let key = rezzer_read_mail::message_key(&bytes, name, key_format)
                .ok_or_else(|| WHY_NO_HEADER.to_string())?;
            (key.key, Some(key.sha256))
        }
    };
    let env = message.as_ref().map(|m| &m.envelope);
    let mut item = MailItem::new(key, path.clone(), MailboxRole::Unknown, format);
    item.delivered_utc = env
        .and_then(|e| e.delivered.as_ref())
        .and_then(|d| d.utc_seconds);
    item.sha256 = sha256;
    item.head_from = env.map_or_else(Vec::new, |e| addresses(&e.from, caps.max_list_items));
    Ok(item)
}

/// Where the message of a loose mail file lies.
struct Span {
    start: u64,
    len: u64,
    /// An `.emlx` whose count line does not fit its file: the message is what follows the
    /// count line, read as a plain message.
    damaged: bool,
    /// An `.emlx` without a count line in its first [`EMLX_COUNT_LINE_BYTES`]: the read takes
    /// the whole file as the message (when it starts with a header block), so the span is the
    /// whole file.
    no_count: bool,
}

/// Where the message of a loose mail file starts and how long it is: the whole file for an
/// `.eml` and for an `.emlx` without a count line (as the read takes it), the counted message
/// after the count line for an `.emlx`, or everything after a count line that says 0 or more
/// than the file holds.
fn emlx_span<R: Read + Seek>(reader: &mut R, size: u64, format: SourceFormat) -> io::Result<Span> {
    let whole = |no_count: bool| Span {
        start: 0,
        len: u64::MAX,
        damaged: no_count,
        no_count,
    };
    if format != SourceFormat::Emlx {
        return Ok(whole(false));
    }
    let mut head = Vec::new();
    reader.seek(SeekFrom::Start(0))?;
    reader
        .by_ref()
        .take(EMLX_COUNT_LINE_BYTES)
        .read_to_end(&mut head)?;
    let Some((count, start)) = emlx_count_line(&head) else {
        return Ok(whole(true));
    };
    let start = start as u64;
    let left = size.saturating_sub(start);
    Ok(if count == 0 || count > left {
        Span {
            start,
            len: left,
            damaged: true,
            no_count: false,
        }
    } else {
        Span {
            start,
            len: count,
            damaged: false,
            no_count: false,
        }
    })
}

/// The SHA-256 of the whole file `file`, streamed (a Maildir message).
pub(crate) fn hash_file(file: &std::fs::File) -> io::Result<String> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    hash_stream(reader)
}

/// The SHA-256 of the message of a loose mail file (of an `.emlx`, the counted message), as the
/// read's line has it; the copy choice counts it in [`messages_hashed`].
pub(crate) fn loose_hash(file: &std::fs::File, format: SourceFormat) -> io::Result<String> {
    let size = rezzer_pipeline::file_meta(file)?.size;
    let mut reader = file;
    let span = emlx_span(&mut reader, size, format)?;
    reader.seek(SeekFrom::Start(span.start))?;
    hash_stream(reader.take(span.len))
}

/// [`loose_hash`] of a mail file's bytes (an unpacked archive member).
pub(crate) fn loose_hash_bytes(bytes: &[u8], format: SourceFormat) -> io::Result<String> {
    let mut reader = io::Cursor::new(bytes);
    let span = emlx_span(&mut reader, bytes.len() as u64, format)?;
    reader.seek(SeekFrom::Start(span.start))?;
    hash_stream(reader.take(span.len))
}

/// Walks the messages of the carried mailbox `b` (its folder `folder`) after all, never
/// carrying it: its units, its losses and the addresses of its levels whose contents are not
/// all known.
pub(crate) fn walk_box(
    folder: &Folder,
    b: &super::CarriedBox,
    limits: &Limits,
    opts: &WalkOptions,
) -> BoxWalk {
    let caps = Caps::default();
    let room = limits.max_container_entries;
    let got = if b.apple {
        AppleBox {
            folder,
            address: &b.address,
            dirs: &b.dirs,
            path: &b.path,
            account: b.account.as_deref(),
            caps: &caps,
            limits,
            opts,
            room,
        }
        .walk_with(&mut walk_all)
    } else {
        Maildir {
            folder,
            address: &b.address,
            dirs: &b.dirs,
            path: &b.path,
            caps: &caps,
            limits,
            opts,
            room,
        }
        .walk_with(&mut walk_all)
    };
    BoxWalk {
        units: got.units,
        losses: got.losses,
        unknown: got.unknown,
        hit: got.hit,
        cancelled: got.cancelled,
    }
}

/// What [`walk_box`] gives: the mailbox's units and losses, the addresses of its levels whose
/// contents are not all known, and whether the entry limit cut the walk (`hit`) or a stop
/// ended it (`cancelled`): either way the walk did not see the whole mailbox.
pub(crate) struct BoxWalk {
    pub units: Vec<UnitItem>,
    pub losses: Vec<WalkLoss>,
    pub unknown: Vec<String>,
    pub hit: bool,
    pub cancelled: bool,
}

/// The folders of a Maildir that hold message files, in the order they are walked: a message
/// seen in both (a move caught half-way) is taken from `cur`, its later place.
const MESSAGE_DIRS: [&str; 2] = ["cur", "new"];

/// The mailbox of a Maildir++ account root (Dovecot and Courier name it so).
pub(super) const INBOX: &str = "INBOX";

/// The folders a Maildir keeps for itself: `cur`, `new` and `tmp`. None is a level.
pub(super) const STORAGE_DIRS: [&str; 3] = ["cur", "new", "tmp"];

/// The reason of a file at the top of a Maildir (Dovecot's index files, `maildirfolder`,
/// `subscriptions`): it belongs to the mail program, it is no message.
pub(super) const WHY_PROGRAM_FILE: &str =
    "a file of the mail program next to the Maildir's messages, not read";

/// The reason of a folder in `cur/` or `new/`: the Maildir spec puts only message files there.
const WHY_FOLDER_IN_STORAGE: &str = "a folder inside the cur or new folder of a Maildir, not read";

/// The reason of a message whose bytes hold no header block.
const WHY_NO_HEADER: &str = "no mail header found, not read";

/// The reason on the line of a mailbox whose name is not known.
pub(super) const WHY_FOLDER_UNKNOWN: &str =
    "the mailbox name of this folder is not known; its mails are kept without a folder";

/// A Maildir to walk for its messages.
pub(super) struct Maildir<'a> {
    /// The Maildir folder.
    pub folder: &'a Folder,
    /// The mailbox level's address.
    pub address: &'a str,
    /// The folder names from the walked root to the Maildir, outermost first.
    pub dirs: &'a [OsString],
    /// The mailbox's name.
    pub path: &'a MailboxPath,
    pub caps: &'a Caps,
    pub limits: &'a Limits,
    pub opts: &'a WalkOptions,
    /// Entries the walk may still list before the entry limit.
    pub room: u64,
}

/// What the walk of a Maildir's messages gives.
#[derive(Default)]
pub(super) struct Messages {
    pub units: Vec<UnitItem>,
    pub losses: Vec<WalkLoss>,
    /// Addresses of levels whose contents are not all known (a folder that could not be read).
    pub unknown: Vec<String>,
    /// Entries listed, counted against the entry limit.
    pub counted: u64,
    /// The entry limit cut the listing.
    pub hit: bool,
    /// A cancel ended the walk.
    pub cancelled: bool,
    /// The entries of the message folders, for the mailbox's stamp ([`mailbox_stamp`]).
    stamp_entries: Vec<(String, u64, i128)>,
    /// The mailbox's stamp, when the walk saw its message list whole and read every part of it
    /// it could (no folder or message that could not be read, no cut, no cancel).
    pub stamp: Option<String>,
    /// The mailbox was carried: the output leaves of its message units, from the journal. The
    /// walk gave no message units and no losses of its message folders.
    pub carried: Option<Vec<String>>,
}

impl Messages {
    /// The stamp of the entries listed so far, when the listing was complete and clean; `:h`
    /// added when hidden entries are walked (whether they are is no setting of the
    /// fingerprint, so it is part of what an unchanged mailbox means).
    fn listed_stamp(&self, opts: &WalkOptions) -> Option<String> {
        if self.hit || self.cancelled || !self.unknown.is_empty() {
            return None;
        }
        let stamp = mailbox_stamp(&self.stamp_entries);
        Some(if opts.include_hidden {
            format!("{stamp}:h")
        } else {
            stamp
        })
    }

    /// Asks `check` whether the mailbox at `address` is unchanged at the stamp of its listing;
    /// gives `true` when it is carried (its message losses are then the journal's).
    fn carry(&mut self, address: &str, opts: &WalkOptions, check: &mut MailboxCheck<'_>) -> bool {
        let Some(stamp) = self.listed_stamp(opts) else {
            return false;
        };
        match check(address, &stamp) {
            Some(leaves) => {
                // The losses of the listing stay: the listing was made in this run, and the
                // journal's lines of them are replaced by these (see `Run::walk`).
                self.carried = Some(leaves);
                self.stamp = Some(stamp);
                true
            }
            None => {
                self.stamp = Some(stamp);
                false
            }
        }
    }

    /// Drops the stamp when reading the messages lost part of the mailbox.
    fn settle(&mut self) {
        if self.hit || self.cancelled || !self.unknown.is_empty() {
            self.stamp = None;
        }
    }
}

/// The never-carry check: every mailbox is walked.
fn walk_all(_: &str, _: &str) -> Option<Vec<String>> {
    None
}

/// Why a message is not read.
struct NotRead {
    why: String,
    /// An I/O error: the file may read next time, and its key is not known now.
    io: bool,
}

impl NotRead {
    fn io(e: &io::Error) -> NotRead {
        NotRead {
            why: reason(e),
            io: true,
        }
    }

    fn fixed(why: String) -> NotRead {
        NotRead { why, io: false }
    }
}

/// A message file found in `cur/` or `new/`.
struct Found {
    /// Its folder: `cur` or `new`.
    dir: &'static str,
    name: OsString,
    /// The unique name, read lossily: a label and the last segment of the source path.
    unique: String,
    /// The unique name as the file system has it: the identity of the message.
    unique_raw: OsString,
    meta: Meta,
}

/// The unique name of the file `name` as [`mailstore::unique_name`] cuts it, with the bytes the
/// file system has: two names that differ only in bytes that are not UTF-8 stay apart.
#[cfg(unix)]
fn unique_os(name: &OsStr) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    let bytes = name.as_bytes();
    let cut = mailstore::INFO_SEPARATORS
        .iter()
        .map(|sep| sep.as_bytes())
        .filter_map(|sep| bytes.windows(sep.len()).position(|w| w == sep))
        .min()
        .unwrap_or(bytes.len());
    match &bytes[..cut] {
        b"" | b"." | b".." => name.to_os_string(),
        stem => OsStr::from_bytes(stem).to_os_string(),
    }
}

/// Off Unix a listed name is always Unicode, so the lossy form is the name.
#[cfg(not(unix))]
fn unique_os(name: &OsStr) -> OsString {
    OsString::from(mailstore::unique_name(&name.to_string_lossy()))
}

/// The label of a name in source paths and not-read lines: the name when it is UTF-8; else
/// the name read lossily, `~` and the first 8 hex digits of the SHA-256 of its bytes, so two
/// names that differ only in bytes that are not UTF-8 get two labels.
fn label(raw: &OsStr) -> String {
    match raw.to_str() {
        Some(name) => name.to_string(),
        None => {
            let digest = Sha256::digest(raw.as_encoded_bytes());
            let hex: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
            format!("{}~{hex}", raw.to_string_lossy())
        }
    }
}

/// The most entries of `cur/` and `new/` (the first by name bytes, `cur` first) the support
/// check looks at. The check only has to tell a mail folder from a folder of other files, and
/// the two differ in nearly every file: a Maildir writer names and fills every file the same
/// way, other folders almost never do. 64 entries show that, and they bound the work of a
/// classification to one listing and at most 64 header reads, whatever the folder's size (a
/// plain `new/` of a million files is not opened file by file). If the first 64 are strays of
/// a real Maildir, the folder is read as files: a missed mailbox, never a wrong read. Moved
/// both ways by `the_support_sample_moves_the_choice_both_ways`.
pub(super) const SUPPORT_SAMPLE: usize = 64;

/// `dirs` and `more` joined with `/`, read lossily.
fn rel(dirs: &[OsString], more: &[&OsStr]) -> String {
    dirs.iter()
        .map(OsString::as_os_str)
        .map(|p| p.to_string_lossy().into_owned())
        .chain(more.iter().map(|p| label(p)))
        .collect::<Vec<_>>()
        .join("/")
}

/// A plain reason for an I/O error, without the operating system's number.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::NotFound => "not found".to_string(),
        io::ErrorKind::NotADirectory => "not a folder".to_string(),
        kind => format!("could not be read ({kind})"),
    }
}

/// The end of the header block in `bytes`: the index after the empty line that closes it
/// (`\n\n`, or `\n\r\n` for CRLF), the empty line counted, as the mbox splitter counts a
/// head. `None` when `bytes` hold no empty line.
fn header_end(bytes: &[u8]) -> Option<usize> {
    let lf = bytes.windows(2).position(|w| w == b"\n\n").map(|i| i + 2);
    let crlf = bytes.windows(3).position(|w| w == b"\n\r\n").map(|i| i + 3);
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// What reading a header block gave.
enum Head {
    /// The block, the empty line that closes it included (the whole file when it has none).
    Block(Vec<u8>),
    /// The block is longer than the cap.
    TooLarge,
}

/// Reads the header block of `file`: at most `cap` bytes count, and one more is read to tell
/// a file of exactly `cap` bytes from a longer one.
fn read_head<R: Read>(file: &mut R, cap: usize) -> io::Result<Head> {
    let mut buf = Vec::with_capacity(cap.min(64 << 10).saturating_add(1));
    file.by_ref()
        .take(u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut buf)?;
    let within = &buf[..buf.len().min(cap)];
    if let Some(end) = header_end(within) {
        buf.truncate(end);
        return Ok(Head::Block(buf));
    }
    if buf.len() <= cap {
        // The file ends inside the cap without an empty line: all of it is header.
        return Ok(Head::Block(buf));
    }
    Ok(Head::TooLarge)
}

/// The lowercased addresses of `list`, at most `max`, without repeats.
fn addresses(list: &[mimeparts::Mailbox], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for address in list.iter().filter_map(|m| m.address.as_ref()) {
        if out.len() >= max {
            break;
        }
        let lower = address.to_lowercase();
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    out
}

/// The reason of a message without a Message-ID that is too large to make its key.
fn too_large_for_key(max: u64) -> String {
    format!(
        "has no Message-ID and is larger than max_file_bytes ({max} bytes): its key needs the \
         whole message, not read"
    )
}

impl Maildir<'_> {
    /// A not-read line for `name` (its label in the mailbox level) at `source_rel`.
    fn loss(&self, name: &str, source_rel: String, what: &str, why: String) -> WalkLoss {
        WalkLoss {
            address: format!("{}/{name}", self.address),
            parent: self.address.to_string(),
            source_rel,
            what: what.to_string(),
            why,
        }
    }

    /// Lists the message files of `cur/` and `new/`, `cur` first, each folder sorted by name
    /// bytes. Everything else in them is a not-read line.
    fn list(&self, out: &mut Messages) -> Vec<Found> {
        let mut found: Vec<Found> = Vec::new();
        for dir in MESSAGE_DIRS {
            let dir_os = OsStr::new(dir);
            let here = rel(self.dirs, &[dir_os]);
            let listed = self.folder.sub_os(dir_os).and_then(|sub| {
                let entries = sub.entries()?;
                Ok((sub, entries))
            });
            let (sub, mut entries) = match listed {
                Ok(listed) => listed,
                // The listing showed it; gone since: nothing in it to read.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    out.losses.push(self.loss(dir, here, "folder", reason(&e)));
                    out.unknown.push(self.address.to_string());
                    continue;
                }
            };
            entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
            let room = self.room.saturating_sub(out.counted);
            let room = usize::try_from(room).unwrap_or(usize::MAX);
            if entries.len() > room {
                let more = entries.len() - room;
                entries.truncate(room);
                out.hit = true;
                out.losses.push(WalkLoss {
                    address: self.address.to_string(),
                    parent: self.address.to_string(),
                    source_rel: rel(self.dirs, &[]),
                    what: "entries".to_string(),
                    why: format!(
                        "{more} more {} in {here} not walked; {}",
                        if more == 1 { "entry" } else { "entries" },
                        super::folder::limit_hint(self.limits.max_container_entries)
                    ),
                });
            }
            out.counted += entries.len() as u64;
            for (name, _) in entries {
                // Per message: a stop ends the walk before the next one is looked at.
                if self.opts.cancelled() {
                    out.cancelled = true;
                    return found;
                }
                let shown = format!("{dir}/{}", label(&name));
                match self.entry(&sub, dir, name, out) {
                    Some(f) => found.push(f),
                    // Not a message: a new folder, link or hidden file changes the stamp too.
                    None => out.stamp_entries.push((shown, 0, 0)),
                }
            }
        }
        found
    }

    /// The message file `name` of `sub` (the folder `dir`), or its not-read line in `out`.
    fn entry(
        &self,
        sub: &Folder,
        dir: &'static str,
        name: OsString,
        out: &mut Messages,
    ) -> Option<Found> {
        let lossy = label(&name);
        let at = rel(self.dirs, &[OsStr::new(dir), &name]);
        let mut lose = |what: &str, why: &str| {
            out.losses
                .push(self.loss(&lossy, at.clone(), what, why.to_string()));
        };
        if !is_plain_component(&name) {
            lose(
                "file",
                if name.as_encoded_bytes().contains(&b'\\') {
                    "name holds a backslash, not read"
                } else {
                    "name is not a plain file name, not read"
                },
            );
            return None;
        }
        if !self.opts.include_hidden && name.as_encoded_bytes().first() == Some(&b'.') {
            lose("file", HIDDEN_WHY);
            return None;
        }
        let meta = match sub.meta(&name) {
            Ok(Some(meta)) => meta,
            Ok(None) => {
                lose("file", "gone while the folder was listed");
                return None;
            }
            Err(e) => {
                lose("file", &reason(&e));
                out.unknown.push(self.address.to_string());
                return None;
            }
        };
        if meta.symlink {
            lose("symbolic link", "symbolic link, not followed");
            return None;
        }
        match meta.kind {
            EntryKind::File => {
                let unique_raw = unique_os(&name);
                let unique = label(&unique_raw);
                Some(Found {
                    dir,
                    name,
                    unique,
                    unique_raw,
                    meta,
                })
            }
            EntryKind::Dir => {
                lose("folder", WHY_FOLDER_IN_STORAGE);
                None
            }
            EntryKind::Other => {
                lose("special file", "not a regular file");
                None
            }
        }
    }

    /// Walks the messages: one unit per mail key, with every copy of it (see [`units_by_key`]).
    pub(super) fn walk(&self) -> Messages {
        self.walk_with(&mut walk_all)
    }

    /// [`Maildir::walk`], carrying the mailbox when `check` says it is unchanged.
    pub(super) fn walk_with(&self, check: &mut MailboxCheck<'_>) -> Messages {
        let mut out = Messages::default();
        let listed = self.list(&mut out);
        // One unique name in `cur/` and `new/` at once: one message, taken from `cur/`.
        let mut seen: HashMap<OsString, String> = HashMap::new();
        let mut found: Vec<Found> = Vec::new();
        for f in listed {
            if let Some(first) = seen.get(&f.unique_raw) {
                let why = format!("the same Maildir message as {first}, read once");
                let at = rel(self.dirs, &[OsStr::new(f.dir), &f.name]);
                out.losses.push(self.loss(&f.unique, at, "file", why));
                let shown = format!("{}/{}", f.dir, label(&f.name));
                out.stamp_entries
                    .push((shown, f.meta.size, f.meta.modified_ns));
                continue;
            }
            let shown = format!("{}/{}", f.dir, f.name.to_string_lossy());
            seen.insert(f.unique_raw.clone(), shown);
            // By its unique name: a flag change or a move from `new/` to `cur/` keeps it.
            out.stamp_entries
                .push((f.unique.clone(), f.meta.size, f.meta.modified_ns));
            found.push(f);
        }
        if out.carry(self.address, self.opts, check) {
            return out;
        }
        found.sort_by(|a, b| {
            a.unique_raw
                .as_encoded_bytes()
                .cmp(b.unique_raw.as_encoded_bytes())
        });
        let mut met: Vec<Met<Found>> = Vec::new();
        for f in found {
            if out.cancelled || self.opts.cancelled() {
                out.cancelled = true;
                break;
            }
            let at = rel(self.dirs, &[OsStr::new(f.dir), &f.name]);
            let mut item = match self.read_item(&f) {
                Ok(item) => item,
                Err(not_read) => {
                    if not_read.io {
                        // Its key is not known: the mailbox's old outputs stay.
                        out.unknown.push(self.address.to_string());
                    }
                    out.losses
                        .push(self.loss(&f.unique, at, "file", not_read.why));
                    continue;
                }
            };
            item.place = rel(self.dirs, &[OsStr::new(&f.unique)]);
            met.push(Met { item, data: f });
        }
        out.units = units_by_key(met, self.address, |item, f| {
            let mut dirs = self.dirs.to_vec();
            dirs.push(OsString::from(f.dir));
            LevelCopy {
                source_rel: item.place.clone(),
                item,
                at: At::MailFile { dirs, name: f.name },
                stamp: message_stamp(&f.meta),
                size: f.meta.size,
            }
        });
        out.settle();
        out
    }

    /// Reads the header block of the message `f` and makes its mail item; the error is the
    /// not-read reason.
    fn read_item(&self, f: &Found) -> Result<MailItem, NotRead> {
        let sub = self
            .folder
            .sub_os(OsStr::new(f.dir))
            .map_err(|e| NotRead::io(&e))?;
        let mut file = match sub.open_file(&f.name) {
            Ok(Some(file)) => file,
            Ok(None) => return Err(NotRead::fixed("not a regular file, not read".to_string())),
            Err(e) => return Err(NotRead::io(&e)),
        };
        count_header_read();
        let cap = self.caps.max_header_bytes;
        let block = match read_head(&mut file, cap).map_err(|e| NotRead::io(&e))? {
            Head::Block(block) => block,
            Head::TooLarge => {
                return Err(NotRead::fixed(format!(
                    "its header block is larger than {cap} bytes (max_header_bytes), not read"
                )));
            }
        };
        let message = mimeparts::parse(&block, self.caps)
            .map_err(|_| NotRead::fixed(WHY_NO_HEADER.to_string()))?;
        let env = &message.envelope;
        let (key, sha256) = match env.message_id.as_deref().and_then(normalize_id) {
            // The key the read makes from the same Message-ID.
            Some(id) => (id_key(&id).as_str().to_string(), None),
            None => {
                // A content key needs the first body part: the whole message is read.
                let max = self.limits.max_file_bytes;
                if f.meta.size > max {
                    return Err(NotRead::fixed(too_large_for_key(max)));
                }
                file.seek(SeekFrom::Start(0)).map_err(|e| NotRead::io(&e))?;
                let mut bytes = Vec::new();
                file.take(max.saturating_add(1))
                    .read_to_end(&mut bytes)
                    .map_err(|e| NotRead::io(&e))?;
                if bytes.len() as u64 > max {
                    return Err(NotRead::fixed(too_large_for_key(max)));
                }
                let name = f.name.to_string_lossy();
                let key = rezzer_read_mail::message_key(&bytes, &name, SourceFormat::Maildir)
                    .ok_or_else(|| NotRead::fixed(WHY_NO_HEADER.to_string()))?;
                (key.key, Some(key.sha256))
            }
        };
        let mut item = MailItem::new(
            key,
            self.path.clone(),
            mailbox_role(self.path, true),
            SourceFormat::Maildir,
        );
        item.delivered_utc = env.delivered.as_ref().and_then(|d| d.utc_seconds);
        item.sha256 = sha256;
        item.head_from = addresses(&env.from, self.caps.max_list_items);
        Ok(item)
    }
}

/// The folder of an Apple Mail mailbox that holds its message files.
const MESSAGES_DIR: &str = "Messages";

/// The folder next to `Messages/` that holds the parts Apple Mail keeps outside partial
/// messages (`Attachments/<n>/<part>/`).
const ATTACHMENTS_DIR: &str = "Attachments";

/// The suffix of an Apple Mail message file.
const EMLX_SUFFIX: &str = ".emlx";

/// The suffix of an Apple Mail message whose large parts are kept outside it.
const PARTIAL_SUFFIX: &str = ".partial.emlx";

/// The bytes the count line of an `.emlx` may take: mailstore's bound
/// ([`mailstore::EMLX_COUNT_LINE_BYTES`]), the one every reader of the format frames with, so
/// the walk and the read take the same files as framed.
const EMLX_COUNT_LINE_BYTES: u64 = mailstore::EMLX_COUNT_LINE_BYTES as u64;

/// The file Apple Mail keeps in every mailbox folder (its settings), never a message.
const APPLE_PROGRAM_FILES: [&str; 1] = ["Info.plist"];

/// The reason of a file of Apple Mail in a mailbox folder.
pub(super) const WHY_APPLE_PROGRAM_FILE: &str =
    "a file of the mail program in an Apple Mail mailbox, not read";

/// The reason of a file in `Messages/` that is no `.emlx`.
const WHY_NOT_EMLX: &str =
    "a file in Apple Mail's Messages folder that is no .emlx message, not read";

/// The reason of a folder in `Messages/`.
const WHY_FOLDER_IN_MESSAGES: &str = "a folder inside Apple Mail's Messages folder, not read";

/// The reason of a file in the storage folders of an Apple mailbox outside `Messages/`.
const WHY_STORAGE_FILE: &str =
    "a file in the storage folders of an Apple Mail mailbox that is no message, not read";

/// The reason of an `Attachments/<n>/` folder without the partial message `<n>`.
const WHY_ORPHAN_PARTS: &str = "attachment files of no partial message in this mailbox, not read";

/// The reason of an `.emlx` that does not start with its byte count.
const WHY_NO_COUNT: &str = "no byte count line at its start: not an .emlx frame, not read";

/// Whether `name` ends with `suffix`, ASCII case ignored (APFS ignores it too), with a stem
/// left before it.
fn has_suffix_ci(name: &[u8], suffix: &str) -> bool {
    let suffix = suffix.as_bytes();
    name.len() > suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The stem of a partial message's file name (`4711` of `4711.partial.emlx`), the name of its
/// folder in `Attachments/`; `None` for any other name.
fn partial_stem(name: &OsStr) -> Option<OsString> {
    let bytes = name.as_encoded_bytes();
    if !has_suffix_ci(bytes, PARTIAL_SUFFIX) {
        return None;
    }
    let stem = &bytes[..bytes.len() - PARTIAL_SUFFIX.len()];
    // Off Unix a listed name is Unicode, so the lossy form is the name.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(OsStr::from_bytes(stem).to_os_string())
    }
    #[cfg(not(unix))]
    {
        Some(OsString::from(String::from_utf8_lossy(stem).into_owned()))
    }
}

/// Whether `name` is a UUID as Apple Mail names its account and data folders.
fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(i, b)| {
            matches!(i, 8 | 13 | 18 | 23) == (b == b'-') && (b == b'-' || b.is_ascii_hexdigit())
        })
}

/// Whether the folder `name` in an Apple Mail mailbox is its storage (its `Messages/`, its
/// `Attachments/` or its `<uuid>/` data folder), walked for the mailbox's messages and never a
/// level.
pub(super) fn is_apple_storage(name: &str) -> bool {
    name == MESSAGES_DIR || name == ATTACHMENTS_DIR || is_uuid(name)
}

/// Whether the file `name` in an Apple Mail mailbox folder is Apple Mail's own.
pub(super) fn is_apple_program_file(name: &str) -> bool {
    APPLE_PROGRAM_FILES.contains(&name)
}

/// The name of an Apple mailbox that is the run root: its folder name without `.mbox` (ASCII
/// case ignored), the whole name when no name would be left.
pub(super) fn apple_root_name(name: &str) -> String {
    level_title(name, DirKind::AppleMailbox, None)
}

/// The account of a mailbox, as the store layout shows it: the nearest folder above the
/// mailbox that Apple Mail names by a UUID and that holds mailboxes (an account folder,
/// `V<n>/<uuid>/`, the run root too). `root` is the run root (its name and kind), `chain` the
/// folders below it down to the mailbox itself, each with its kind. `None` when the layout
/// shows no such folder (a single mailbox, a plain folder of mailboxes). A folder with any other
/// name is never an account, even right below `V<n>`: older stores name account folders by
/// type and address (`IMAP-anne@example.org`), and an address is never written as an account;
/// such a folder stays a segment of the mailbox's path.
pub(super) fn apple_account(root: (&str, DirKind), chain: &[(String, DirKind)]) -> Option<String> {
    let all: Vec<(&str, DirKind)> = std::iter::once(root)
        .chain(chain.iter().map(|(n, k)| (n.as_str(), *k)))
        .collect();
    // The folders above the mailbox.
    let above = &all[..all.len().saturating_sub(1)];
    above
        .iter()
        .rev()
        .find(|(name, kind)| *kind == DirKind::AppleStore && is_uuid(name))
        .map(|(name, _)| (*name).to_string())
}

/// What a storage folder of an Apple mailbox holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Store {
    /// Message files (`Messages/`).
    Messages,
    /// The parts of partial messages (`Attachments/`).
    Attachments,
    /// Folders on the way to `Messages/` (`<uuid>/Data/<d>/...`).
    Other,
}

impl Store {
    fn of(name: &OsStr) -> Store {
        match name.to_str() {
            Some(MESSAGES_DIR) => Store::Messages,
            Some(ATTACHMENTS_DIR) => Store::Attachments,
            _ => Store::Other,
        }
    }
}

/// An `.emlx` file found in a `Messages/` folder.
struct EmlxFile {
    /// The folder names from the walked root to its `Messages/` folder.
    dirs: Vec<OsString>,
    name: OsString,
    meta: Meta,
    /// Its source-relative path.
    rel: String,
    /// The hash of the listing of its `Attachments/<stem>/` folder (a partial message whose
    /// folder is there).
    parts: Option<String>,
}

/// An `Attachments/<stem>/` folder.
struct PartsDir {
    /// The folder names from the walked root to the folder that holds `Attachments/`.
    parent: Vec<OsString>,
    stem: OsString,
    rel: String,
    /// Every entry below it (path, size, modification time).
    entries: Vec<(String, u64, i128)>,
    used: bool,
}

/// An Apple Mail mailbox to walk for its messages.
pub(super) struct AppleBox<'a> {
    /// The mailbox folder (`<name>.mbox`).
    pub folder: &'a Folder,
    /// The mailbox level's address.
    pub address: &'a str,
    /// The folder names from the walked root to the mailbox, outermost first.
    pub dirs: &'a [OsString],
    /// The mailbox's name.
    pub path: &'a MailboxPath,
    /// The account the layout shows ([`apple_account`]).
    pub account: Option<&'a str>,
    pub caps: &'a Caps,
    pub limits: &'a Limits,
    pub opts: &'a WalkOptions,
    /// Entries the walk may still list before the entry limit.
    pub room: u64,
}

impl AppleBox<'_> {
    /// A not-read line for `name` (its label in the mailbox level) at `source_rel`.
    fn loss(&self, name: &str, source_rel: String, what: &str, why: &str) -> WalkLoss {
        WalkLoss {
            address: format!("{}/{name}", self.address),
            parent: self.address.to_string(),
            source_rel,
            what: what.to_string(),
            why: why.to_string(),
        }
    }

    /// Lists `entries` of a storage folder against the entry limit: what is past it is cut, with
    /// one line.
    fn count(&self, entries: &mut Vec<(OsString, EntryKind)>, here: &str, out: &mut Messages) {
        entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        let room = self.room.saturating_sub(out.counted);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        if entries.len() > room {
            let more = entries.len() - room;
            entries.truncate(room);
            out.hit = true;
            out.losses.push(WalkLoss {
                address: self.address.to_string(),
                parent: self.address.to_string(),
                source_rel: rel(self.dirs, &[]),
                what: "entries".to_string(),
                why: format!(
                    "{more} more {} in {here} not walked; {}",
                    if more == 1 { "entry" } else { "entries" },
                    super::folder::limit_hint(self.limits.max_container_entries)
                ),
            });
        }
        out.counted += entries.len() as u64;
    }

    /// Lists the storage folders of the mailbox: its message files and the folders of its
    /// partial messages' parts. Everything else in them is a not-read line, and every entry
    /// listed is in the stamp.
    fn scan(&self, out: &mut Messages) -> (Vec<EmlxFile>, Vec<PartsDir>) {
        let mut found = Vec::new();
        let mut parts = Vec::new();
        let entries = match self.folder.entries() {
            Ok(entries) => entries,
            Err(e) => {
                // The mailbox folder itself: its line is the level's own, as the entry limit's.
                out.losses.push(WalkLoss {
                    address: self.address.to_string(),
                    parent: self.address.to_string(),
                    source_rel: rel(self.dirs, &[]),
                    what: "folder".to_string(),
                    why: reason(&e),
                });
                out.unknown.push(self.address.to_string());
                return (found, parts);
            }
        };
        // Only the storage folders: the folder walk names the mailbox's other entries.
        let mut storage: Vec<OsString> = entries
            .into_iter()
            .filter(|(n, k)| *k == EntryKind::Dir && n.to_str().is_some_and(is_apple_storage))
            .map(|(n, _)| n)
            .collect();
        storage.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
        for name in storage {
            if out.cancelled {
                break;
            }
            let mut dirs = self.dirs.to_vec();
            dirs.push(name.clone());
            match self.folder.sub_os(&name) {
                Ok(sub) => {
                    let store = Store::of(&name);
                    self.scan_dir(&sub, dirs, store, out, &mut found, &mut parts);
                }
                Err(e) => {
                    let at = rel(self.dirs, &[&name]);
                    out.losses
                        .push(self.loss(&label(&name), at, "folder", &reason(&e)));
                    out.unknown.push(self.address.to_string());
                }
            }
        }
        (found, parts)
    }

    /// Lists the storage folder `folder` (reached through `dirs`) holding `store`.
    fn scan_dir(
        &self,
        folder: &Folder,
        dirs: Vec<OsString>,
        store: Store,
        out: &mut Messages,
        found: &mut Vec<EmlxFile>,
        parts: &mut Vec<PartsDir>,
    ) {
        if self.opts.cancelled() {
            out.cancelled = true;
            return;
        }
        let here = rel(&dirs, &[]);
        let label_here = label(dirs.last().map_or(OsStr::new(""), OsString::as_os_str));
        if dirs.len() as u64 > u64::from(self.limits.max_walk_depth) {
            let why = format!("folder deeper than {} levels", self.limits.max_walk_depth);
            out.losses
                .push(self.loss(&label_here, here.clone(), "folder", &why));
            out.stamp_entries.push((here, 0, 0));
            return;
        }
        let mut entries = match folder.entries() {
            Ok(entries) => entries,
            Err(e) => {
                out.losses
                    .push(self.loss(&label_here, here, "folder", &reason(&e)));
                out.unknown.push(self.address.to_string());
                return;
            }
        };
        self.count(&mut entries, &here, out);
        for (name, _) in entries {
            // Per entry: a stop ends the walk before the next one is looked at.
            if self.opts.cancelled() {
                out.cancelled = true;
                return;
            }
            let lossy = label(&name);
            let at = rel(&dirs, &[&name]);
            let mut lose = |what: &str, why: &str, size: u64, modified: i128| {
                out.losses.push(self.loss(&lossy, at.clone(), what, why));
                out.stamp_entries.push((at.clone(), size, modified));
            };
            if !is_plain_component(&name) {
                lose("file", "name is not a plain file name, not read", 0, 0);
                continue;
            }
            if !self.opts.include_hidden && name.as_encoded_bytes().first() == Some(&b'.') {
                lose("file", HIDDEN_WHY, 0, 0);
                continue;
            }
            let meta = match folder.meta(&name) {
                Ok(Some(meta)) => meta,
                Ok(None) => {
                    lose("file", "gone while the folder was listed", 0, 0);
                    continue;
                }
                Err(e) => {
                    lose("file", &reason(&e), 0, 0);
                    out.unknown.push(self.address.to_string());
                    continue;
                }
            };
            let (size, modified) = (meta.size, meta.modified_ns);
            if meta.symlink {
                lose("symbolic link", "symbolic link, not followed", 0, 0);
                continue;
            }
            match (store, meta.kind) {
                (_, EntryKind::Other) => lose("special file", "not a regular file", 0, 0),
                (Store::Messages, EntryKind::File)
                    if has_suffix_ci(name.as_encoded_bytes(), EMLX_SUFFIX) =>
                {
                    out.stamp_entries.push((at.clone(), size, modified));
                    found.push(EmlxFile {
                        dirs: dirs.clone(),
                        name,
                        meta,
                        rel: at,
                        parts: None,
                    });
                }
                (Store::Messages, EntryKind::File) => lose("file", WHY_NOT_EMLX, size, modified),
                (Store::Messages, EntryKind::Dir) => {
                    lose("folder", WHY_FOLDER_IN_MESSAGES, 0, 0);
                }
                (Store::Attachments, EntryKind::Dir) => {
                    let mut entries = Vec::new();
                    let mut sub_dirs = dirs.clone();
                    sub_dirs.push(name.clone());
                    if sub_dirs.len() as u64 > u64::from(self.limits.max_walk_depth) {
                        let why =
                            format!("folder deeper than {} levels", self.limits.max_walk_depth);
                        lose("folder", &why, 0, 0);
                        continue;
                    }
                    match folder.sub_os(&name) {
                        Ok(sub) => self.tree(&sub, &sub_dirs, out, &mut entries),
                        Err(e) => {
                            lose("folder", &reason(&e), 0, 0);
                            out.unknown.push(self.address.to_string());
                            continue;
                        }
                    }
                    out.stamp_entries.push((at.clone(), 0, 0));
                    out.stamp_entries.extend(entries.iter().cloned());
                    parts.push(PartsDir {
                        parent: dirs[..dirs.len() - 1].to_vec(),
                        stem: name,
                        rel: at,
                        entries,
                        used: false,
                    });
                }
                (Store::Attachments | Store::Other, EntryKind::File) => {
                    lose("file", WHY_STORAGE_FILE, size, modified);
                }
                (Store::Other, EntryKind::Dir) => {
                    let mut sub_dirs = dirs.clone();
                    sub_dirs.push(name.clone());
                    match folder.sub_os(&name) {
                        Ok(sub) => {
                            out.stamp_entries.push((at, 0, 0));
                            let store = Store::of(&name);
                            self.scan_dir(&sub, sub_dirs, store, out, found, parts);
                        }
                        Err(e) => {
                            lose("folder", &reason(&e), 0, 0);
                            out.unknown.push(self.address.to_string());
                        }
                    }
                }
            }
        }
    }

    /// Every entry below the parts folder `folder` (reached through `dirs`), each with its size
    /// and time, for the stamp of its partial message: a part file that comes, goes or changes
    /// reads the message again. What is not listed is a not-read line, never a silent gap: a
    /// folder deeper than the walk depth (in the stamp by its name, as `scan_dir` does), a
    /// folder that cannot be opened or listed and an entry whose metadata cannot be read (both
    /// leave the mailbox unknown), a link or special file (the read takes only regular files),
    /// and a hidden entry. A stop ends the listing at the next entry.
    fn tree(
        &self,
        folder: &Folder,
        dirs: &[OsString],
        out: &mut Messages,
        entries: &mut Vec<(String, u64, i128)>,
    ) {
        let here = rel(dirs, &[]);
        let mut listed = match folder.entries() {
            Ok(listed) => listed,
            Err(e) => {
                let name = label(dirs.last().map_or(OsStr::new(""), OsString::as_os_str));
                out.losses
                    .push(self.loss(&name, here, "folder", &reason(&e)));
                out.unknown.push(self.address.to_string());
                return;
            }
        };
        self.count(&mut listed, &here, out);
        for (name, _) in listed {
            if self.opts.cancelled() {
                out.cancelled = true;
                return;
            }
            let lossy = label(&name);
            let at = rel(dirs, &[&name]);
            let mut lose = |what: &str, why: &str| {
                out.losses.push(self.loss(&lossy, at.clone(), what, why));
            };
            if !self.opts.include_hidden && name.as_encoded_bytes().first() == Some(&b'.') {
                lose("file", HIDDEN_WHY);
                entries.push((at, 0, 0));
                continue;
            }
            match folder.meta(&name) {
                Ok(Some(meta)) if meta.symlink => {
                    lose("symbolic link", "symbolic link, not followed");
                    entries.push((at, 0, 0));
                }
                Ok(Some(meta)) if meta.kind == EntryKind::Dir => {
                    entries.push((at.clone(), 0, 0));
                    let mut sub_dirs = dirs.to_vec();
                    sub_dirs.push(name.clone());
                    if sub_dirs.len() as u64 > u64::from(self.limits.max_walk_depth) {
                        let why =
                            format!("folder deeper than {} levels", self.limits.max_walk_depth);
                        lose("folder", &why);
                        continue;
                    }
                    match folder.sub_os(&name) {
                        Ok(sub) => self.tree(&sub, &sub_dirs, out, entries),
                        Err(e) => {
                            lose("folder", &reason(&e));
                            out.unknown.push(self.address.to_string());
                        }
                    }
                }
                Ok(Some(meta)) if meta.kind == EntryKind::File => {
                    entries.push((at, meta.size, meta.modified_ns));
                }
                Ok(Some(_)) => {
                    lose("special file", "not a regular file");
                    entries.push((at, 0, 0));
                }
                Ok(None) => lose("file", "gone while the folder was listed"),
                Err(e) => {
                    lose("file", &reason(&e));
                    out.unknown.push(self.address.to_string());
                }
            }
        }
    }

    /// Walks the messages: one unit per mail key, with every copy of it (see [`units_by_key`]).
    /// Carries the mailbox when `check` says it is unchanged.
    pub(super) fn walk_with(&self, check: &mut MailboxCheck<'_>) -> Messages {
        let mut out = Messages::default();
        if self.opts.cancelled() {
            out.cancelled = true;
            return out;
        }
        let (mut found, mut parts) = self.scan(&mut out);
        // A partial message takes the parts folder of its stem next to its `Messages/`.
        for f in &mut found {
            let Some(stem) = partial_stem(&f.name) else {
                continue;
            };
            let parent = &f.dirs[..f.dirs.len() - 1];
            if let Some(p) = parts
                .iter_mut()
                .find(|p| p.parent == parent && p.stem == stem)
            {
                p.used = true;
                let hash = mailbox_stamp(&p.entries);
                f.parts = Some(hash.trim_start_matches("b:").to_string());
            }
        }
        for p in parts.iter().filter(|p| !p.used) {
            let name = label(&p.stem);
            out.losses
                .push(self.loss(&name, p.rel.clone(), "folder", WHY_ORPHAN_PARTS));
        }
        if out.carry(self.address, self.opts, check) {
            return out;
        }
        found.sort_by(|a, b| a.rel.as_bytes().cmp(b.rel.as_bytes()));
        // The `Messages/` folder of the last message: the messages of one folder share it.
        let mut open: Option<(Vec<OsString>, Folder)> = None;
        let mut met: Vec<Met<EmlxFile>> = Vec::new();
        for f in found {
            if out.cancelled || self.opts.cancelled() {
                out.cancelled = true;
                break;
            }
            let lossy = label(&f.name);
            let mut item = match self.read_item(&f, &mut open) {
                Ok(item) => item,
                Err(not_read) => {
                    if not_read.io {
                        out.unknown.push(self.address.to_string());
                    }
                    out.losses
                        .push(self.loss(&lossy, f.rel.clone(), "file", &not_read.why));
                    continue;
                }
            };
            item.place.clone_from(&f.rel);
            met.push(Met { item, data: f });
        }
        // Every `.emlx` item has its hash: its stamp.
        out.units = units_by_key(met, self.address, |item, f| {
            let sha = item.sha256.clone().unwrap_or_default();
            let stamp = match &f.parts {
                Some(parts) => format!("e:{sha}:{parts}"),
                None => format!("e:{sha}"),
            };
            LevelCopy {
                item,
                at: At::MailFile {
                    dirs: f.dirs,
                    name: f.name,
                },
                stamp,
                size: f.meta.size,
                source_rel: f.rel,
            }
        });
        out.settle();
        out
    }

    /// The `Messages/` folder of `f`, opened from the mailbox folder (never through a link) or
    /// taken from `open` when the last message was in the same folder.
    fn messages_folder<'o>(
        &self,
        f: &EmlxFile,
        open: &'o mut Option<(Vec<OsString>, Folder)>,
    ) -> io::Result<&'o Folder> {
        if open.as_ref().is_none_or(|(dirs, _)| *dirs != f.dirs) {
            let mut folder: Option<Folder> = None;
            for d in &f.dirs[self.dirs.len()..] {
                let next = folder.as_ref().unwrap_or(self.folder).sub_os(d)?;
                folder = Some(next);
            }
            let folder = folder.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            *open = Some((f.dirs.clone(), folder));
        }
        Ok(&open.as_ref().expect("opened above").1)
    }

    /// Reads the `.emlx` `f` up to the end of its counted message and makes its mail item: the
    /// key from its header block (or, without a Message-ID, from the whole message) and the
    /// hash of the counted message. The property list after it is never read. The error is the
    /// not-read reason.
    fn read_item(
        &self,
        f: &EmlxFile,
        open: &mut Option<(Vec<OsString>, Folder)>,
    ) -> Result<MailItem, NotRead> {
        let folder = self.messages_folder(f, open).map_err(|e| NotRead::io(&e))?;
        let file = match folder.open_file(&f.name) {
            Ok(Some(file)) => file,
            Ok(None) => return Err(NotRead::fixed("not a regular file, not read".to_string())),
            Err(e) => return Err(NotRead::io(&e)),
        };
        count_header_read();
        let meta = rezzer_pipeline::file_meta(&file).map_err(|e| NotRead::io(&e))?;
        let size = meta.size;
        let now = file_stamp(&meta);
        let mut head = Vec::new();
        (&file)
            .take(EMLX_COUNT_LINE_BYTES)
            .read_to_end(&mut head)
            .map_err(|e| NotRead::io(&e))?;
        let Some((count, start)) = emlx_count_line(&head) else {
            return Err(NotRead::fixed(WHY_NO_COUNT.to_string()));
        };
        let start = start as u64;
        let left = size.saturating_sub(start);
        if count > left {
            return Err(NotRead::fixed(format!(
                "its byte count asks for more bytes than the file holds ({count} counted, \
                 {left} there), not read"
            )));
        }
        let max = self.limits.max_file_bytes;
        if count > max {
            return Err(NotRead::fixed(format!(
                "holds a message of {count} bytes, larger than max_file_bytes ({max} bytes), \
                 not read"
            )));
        }
        let changed = || {
            NotRead::io(&io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the file changed while it was read",
            ))
        };
        (&file)
            .seek(SeekFrom::Start(start))
            .map_err(|e| NotRead::io(&e))?;
        let cap = self.caps.max_header_bytes;
        let block = match read_head(&mut (&file).take(count), cap).map_err(|e| NotRead::io(&e))? {
            Head::Block(block) => block,
            Head::TooLarge => {
                return Err(NotRead::fixed(format!(
                    "its header block is larger than {cap} bytes (max_header_bytes), not read"
                )));
            }
        };
        let message = mimeparts::parse(&block, self.caps)
            .map_err(|_| NotRead::fixed(WHY_NO_HEADER.to_string()))?;
        let env = &message.envelope;
        let (key, sha256) = match env.message_id.as_deref().and_then(normalize_id) {
            // A file at the stamp a line recorded with its hash still holds that message: the
            // hash is taken over (a flag change rewrites only some files of a mailbox).
            Some(id)
                if let Some(sha) = self.opts.seen_files.get(&f.rel).filter(|(s, _)| *s == now) =>
            {
                (id_key(&id).as_str().to_string(), sha.1.clone())
            }
            Some(id) => {
                // The key the read makes from the same Message-ID; the hash streams the
                // counted message, which is never held whole here.
                count_hashed();
                (&file)
                    .seek(SeekFrom::Start(start))
                    .map_err(|e| NotRead::io(&e))?;
                let mut h = Sha256::new();
                let mut buf = vec![0u8; 64 << 10];
                let mut reader = (&file).take(count);
                let mut got: u64 = 0;
                loop {
                    let n = reader.read(&mut buf).map_err(|e| NotRead::io(&e))?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                    got += n as u64;
                }
                if got != count {
                    return Err(changed());
                }
                let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
                (id_key(&id).as_str().to_string(), hex)
            }
            None => {
                // A content key needs the first body part: the count line and the message.
                (&file)
                    .seek(SeekFrom::Start(0))
                    .map_err(|e| NotRead::io(&e))?;
                let end = start + count;
                let mut bytes = Vec::new();
                (&file)
                    .take(end)
                    .read_to_end(&mut bytes)
                    .map_err(|e| NotRead::io(&e))?;
                if bytes.len() as u64 != end {
                    return Err(changed());
                }
                let name = f.name.to_string_lossy();
                let key = rezzer_read_mail::message_key(&bytes, &name, SourceFormat::Emlx)
                    .ok_or_else(|| NotRead::fixed(WHY_NO_HEADER.to_string()))?;
                (key.key, key.sha256)
            }
        };
        let mut item = MailItem::new(
            key,
            self.path.clone(),
            mailbox_role(self.path, true),
            SourceFormat::Emlx,
        );
        item.delivered_utc = env.delivered.as_ref().and_then(|d| d.utc_seconds);
        item.sha256 = Some(sha256);
        item.file = Some(now);
        item.head_from = addresses(&env.from, self.caps.max_list_items);
        item.account = self.account.map(str::to_string);
        Ok(item)
    }
}

/// Whether the header block of `message` holds a field only a mail has: `Message-ID`,
/// `Date`, `From` or `Received`. Header-like text (`Title: x`) has none.
fn has_mail_field(message: &mimeparts::Message) -> bool {
    ["Message-ID", "Date", "From", "Received"]
        .iter()
        .any(|name| message.header(name).is_some_and(|v| !v.trim().is_empty()))
}

/// Whether the files of `cur/` and `new/` of `folder` (whose listing shows the three Maildir
/// folders) support it being a Maildir: most of them have the Maildir name form
/// ([`mailstore::is_maildir_name`]) or a header block with a mail field. Folders, links and
/// special files there count against it; hidden names are left out.
///
/// "Most" is a strict majority: a Maildir writer names every file in the form and every file
/// is a mail, so a real Maildir keeps its majority with a few strays, while a folder whose files
/// are mostly not mail-shaped is read as files. A tie goes to the plain folder: a file read as
/// a mail is a wrong read, a mail read as a file is not. No files: the three folders decide (an
/// empty mailbox). A folder that cannot be listed gives no evidence either way.
///
/// Only the first [`SUPPORT_SAMPLE`] entries count. A cancel ends the check with `false`.
///
/// Work: one listing of `cur/` and `new/`; a header block (counted in
/// [`header_blocks_read`]) only for a sampled file without the name form, and the count stops
/// as soon as the majority is settled.
pub(super) fn supported(folder: &Folder, caps: &Caps, opts: &WalkOptions) -> bool {
    // A stop ends the check before anything is looked at: no evidence, also for a mailbox
    // without files, so the folder is taken as plain.
    if opts.cancelled() {
        return false;
    }
    let mut subs: Vec<(Folder, Vec<(OsString, EntryKind)>)> = Vec::new();
    let mut room = SUPPORT_SAMPLE;
    for dir in MESSAGE_DIRS {
        if room == 0 {
            break;
        }
        let Ok(sub) = folder.sub_os(OsStr::new(dir)) else {
            continue;
        };
        let Ok(entries) = sub.entries() else {
            continue;
        };
        let mut entries: Vec<(OsString, EntryKind)> = entries
            .into_iter()
            .filter(|(n, _)| n.as_encoded_bytes().first() != Some(&b'.'))
            .collect();
        entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        entries.truncate(room);
        room -= entries.len();
        subs.push((sub, entries));
    }
    let total: usize = subs.iter().map(|(_, e)| e.len()).sum();
    if total == 0 {
        return true;
    }
    let need = total / 2 + 1;
    let (mut yes, mut no) = (0, 0);
    for (sub, entries) in &subs {
        for (name, kind) in entries {
            // A stop ends the check: no evidence, the folder is taken as plain.
            if opts.cancelled() {
                return false;
            }
            let mail = *kind == EntryKind::File
                && (mailstore::is_maildir_name(&name.to_string_lossy())
                    || looks_like_mail(sub, name, caps));
            if mail {
                yes += 1;
            } else {
                no += 1;
            }
            if yes >= need {
                return true;
            }
            if no > total - need {
                return false;
            }
        }
    }
    false
}

/// Whether the file `name` in `sub` starts with a header block that holds a mail field.
fn looks_like_mail(sub: &Folder, name: &OsStr, caps: &Caps) -> bool {
    let Ok(Some(mut file)) = sub.open_file(name) else {
        return false;
    };
    count_header_read();
    match read_head(&mut file, caps.max_header_bytes) {
        Ok(Head::Block(block)) => mimeparts::parse(&block, caps).is_ok_and(|m| has_mail_field(&m)),
        _ => false,
    }
}

/// The kind of a folder from its listing (see [`mailstore::classify_dir`]).
pub(super) fn classify(name: &str, entries: &[(OsString, EntryKind)]) -> DirKind {
    let listing: Vec<DirEntry> = entries
        .iter()
        .map(|(n, kind)| DirEntry {
            name: n.to_string_lossy().into_owned(),
            dir: *kind == EntryKind::Dir,
        })
        .collect();
    mailstore::classify_dir(name, &listing)
}

/// Whether the folder `name` in `folder` is a Maildir (opened and listed, never through a
/// symbolic link, and its files [`supported`]); `false` when it cannot be read.
pub(super) fn probe(folder: &Folder, name: &OsStr, caps: &Caps, opts: &WalkOptions) -> bool {
    let Ok(sub) = folder.sub_os(name) else {
        return false;
    };
    let Ok(entries) = sub.entries() else {
        return false;
    };
    is_maildir(classify(&name.to_string_lossy(), &entries)) && supported(&sub, caps, opts)
}

/// Whether a folder of this kind is a Maildir mailbox.
pub(super) fn is_maildir(kind: DirKind) -> bool {
    matches!(kind, DirKind::Maildir | DirKind::MaildirRoot)
}

/// The name a Maildir++ child folder (`.Archive.2019`) is planned under in its level: its
/// folder name without the leading dot (`Archive.2019`), so the output folder is not hidden.
/// It comes from the name on disk, never from the decoded mailbox name: two folders whose
/// mailbox names agree (`.A&-` and `.A&` both read `A&`) keep two names. The caller keeps the
/// dotted name when this one is taken by a sibling.
pub(super) fn maildirpp_leaf(name: &str) -> String {
    name.strip_prefix('.').unwrap_or(name).to_string()
}

/// The title of a level: a mailbox's name, or the folder name with the `.mbox` or `.sbd` of a
/// mail store folder taken off (when a name is left).
pub(super) fn level_title(name: &str, kind: DirKind, mailbox: Option<&MailboxPath>) -> String {
    if let Some(path) = mailbox.filter(|p| !p.0.is_empty()) {
        return path.0.join("/");
    }
    if matches!(
        kind,
        DirKind::AppleStore | DirKind::AppleMailbox | DirKind::ThunderbirdChildren
    ) {
        for suffix in [".mbox", ".sbd"] {
            let n = name.len();
            if n > suffix.len()
                && name.is_char_boundary(n - suffix.len())
                && name[n - suffix.len()..].eq_ignore_ascii_case(suffix)
            {
                return name[..n - suffix.len()].to_string();
            }
        }
    }
    name.to_string()
}

/// A reader of one mailbox folder: a Maildir's or an Apple Mail mailbox's messages under the
/// mailbox's level.
pub struct MailboxReader<'f> {
    folder: &'f Folder,
    dirs: Vec<OsString>,
    path: MailboxPath,
    caps: Caps,
    /// An Apple Mail mailbox (with the account its layout shows), else a Maildir.
    apple: Option<Option<String>>,
}

impl<'f> MailboxReader<'f> {
    /// The Maildir `folder` (reached from the walked root through `dirs`), the mailbox `path`
    /// (empty when not known), with the default caps.
    pub fn maildir(folder: &'f Folder, dirs: Vec<OsString>, path: MailboxPath) -> Self {
        MailboxReader {
            folder,
            dirs,
            path,
            caps: Caps::default(),
            apple: None,
        }
    }

    /// The Apple Mail mailbox `folder` (`<name>.mbox`, reached from the walked root through
    /// `dirs`), the mailbox `path` (empty when not known) and the `account` folder its layout
    /// shows, with the default caps.
    pub fn apple(
        folder: &'f Folder,
        dirs: Vec<OsString>,
        path: MailboxPath,
        account: Option<String>,
    ) -> Self {
        MailboxReader {
            folder,
            dirs,
            path,
            caps: Caps::default(),
            apple: Some(account),
        }
    }

    /// The same reader with `caps`: `max_header_bytes` caps each header block read,
    /// `max_list_items` the From addresses kept.
    #[must_use]
    pub fn with_caps(mut self, caps: Caps) -> Self {
        self.caps = caps;
        self
    }
}

impl ContainerReader for MailboxReader<'_> {
    fn id(&self) -> &'static str {
        if self.apple.is_some() {
            "apple-mailbox"
        } else {
            "maildir"
        }
    }

    /// Lists the mailbox under `address` (its own level): its level and one unit per message
    /// (of `cur/` and `new/` of a Maildir, of the `Messages/` folders of an Apple mailbox). The
    /// other entries of the mailbox folder (its child mailboxes, the mail program's files) are
    /// the folder walk's.
    fn walk(&self, address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked> {
        if opts.cancelled() {
            return Ok(Walked {
                cancelled: true,
                ..Walked::default()
            });
        }
        let room = limits.max_container_entries;
        let (got, kind) = match &self.apple {
            Some(account) => (
                AppleBox {
                    folder: self.folder,
                    address,
                    dirs: &self.dirs,
                    path: &self.path,
                    account: account.as_deref(),
                    caps: &self.caps,
                    limits,
                    opts,
                    room,
                }
                .walk_with(&mut walk_all),
                DirKind::AppleMailbox,
            ),
            None => (
                Maildir {
                    folder: self.folder,
                    address,
                    dirs: &self.dirs,
                    path: &self.path,
                    caps: &self.caps,
                    limits,
                    opts,
                    room,
                }
                .walk(),
                DirKind::Maildir,
            ),
        };
        let name = self
            .folder
            .path()
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let mut walked = Walked {
            units: got.units,
            levels: vec![LevelItem {
                address: address.to_string(),
                parent: String::new(),
                title: level_title(&name, kind, Some(&self.path)),
                source_rel: rel(&self.dirs, &[]),
            }],
            losses: got.losses,
            containers: Vec::new(),
            complete: !got.hit && !got.cancelled,
            cancelled: got.cancelled,
            unknown_levels: got.unknown,
            mailboxes: got
                .stamp
                .map(|stamp| MailboxStamp {
                    address: address.to_string(),
                    stamp,
                    carried: false,
                })
                .into_iter()
                .collect(),
            mbox_places: Vec::new(),
            plain_folders: Vec::new(),
            carried_boxes: Vec::new(),
        };
        walked.unknown_levels.sort();
        walked.unknown_levels.dedup();
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked.losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        Ok(walked)
    }
}

/// The Info note of a body line of an mbox message that starts with `From ` and has no date.
pub(crate) const UNDATED_FROM_NOTE: &str =
    "a body line starting with From has no date and was kept as text";

/// The Info note of a line of an mbox message that may be a separator but was kept as text.
pub(crate) const POSSIBLE_SEPARATOR_NOTE: &str =
    "possible separator kept as text, messages may be merged";

/// The account folder of a Thunderbird profile above an mbox file: the folder right under the
/// profile's `Mail` or `ImapMail` folder (ASCII case ignored), as Thunderbird lays out its
/// local and IMAP accounts, when it is a Thunderbird folder (`ThunderbirdChildren`: it holds
/// `.msf` indexes or `.sbd` folders), is no `.sbd` folder and its name holds no `@`. `root` is
/// the run root (its name and kind), `chain` the folders below it down to the folder that
/// holds the file. The run root itself is never the account (its parent is not seen). `None`
/// in any other layout: a folder of a user's own (a backup named by an address), a plain
/// folder of mbox files, a Takeout folder.
pub(super) fn thunderbird_account(
    root: (&str, DirKind),
    chain: &[(String, DirKind)],
) -> Option<String> {
    let levels: Vec<(&str, DirKind)> = std::iter::once(root)
        .chain(chain.iter().map(|(n, k)| (n.as_str(), *k)))
        .collect();
    levels
        .windows(2)
        .rev()
        .find(|pair| {
            let ((parent, _), (name, kind)) = (pair[0], pair[1]);
            (parent.eq_ignore_ascii_case("Mail") || parent.eq_ignore_ascii_case("ImapMail"))
                && kind == DirKind::ThunderbirdChildren
                && !has_suffix_ci(name.as_bytes(), ".sbd")
                && !name.contains('@')
        })
        .map(|pair| pair[1].0.to_string())
}

/// The mailbox segment of an mbox file named `name`: the name without `.mbox` (ASCII case
/// ignored, a Takeout file), the whole name when no name would be left.
pub(crate) fn mbox_file_segment(name: &str) -> String {
    let stem = if has_suffix_ci(name.as_bytes(), ".mbox") {
        &name[..name.len() - ".mbox".len()]
    } else {
        name
    };
    match stem {
        "" | "." | ".." => name.to_string(),
        stem => stem.to_string(),
    }
}

/// The message of the mbox span `offset`, `len` of `file`, as a reader gets it: without its
/// separator line and unquoted ([`mailstore::unquote`]). Read by position from the open
/// handle; a span the file no longer holds whole is an `UnexpectedEof` error.
pub(crate) fn mbox_message(file: &std::fs::File, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    let want = usize::try_from(len).map_err(|_| io::Error::other("the message is too large"))?;
    let mut raw = vec![0u8; want];
    let mut got = 0;
    while got < want {
        match read_at(file, &mut raw[got..], offset + got as u64) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    raw.truncate(got);
    count_message_bytes(raw.len() as u64);
    if raw.len() as u64 != len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the file changed while it was read",
        ));
    }
    let body = raw
        .iter()
        .position(|b| *b == b'\n')
        .map_or(raw.len(), |i| i + 1);
    Ok(mailstore::unquote(&raw[body..]))
}

/// Reads at `offset` without moving the file's position, so workers share one handle.
#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

/// Reads at `offset`; Windows moves the file's position, which no read here relies on.
#[cfg(windows)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

/// A message of an mbox found by the split, with its notes.
struct MboxFound {
    entry: MboxEntry,
    notes: Vec<String>,
}

/// A reader of one mbox file: its messages as units of the mailbox's level, each named by its
/// mail key, with every copy of it (see [`units_by_key`]).
///
/// The file is split once ([`Splitter`], with `max_message_bytes` the per-unit file limit and
/// `max_head_bytes` the header cap of the MIME reader), streaming: only the header block of the
/// current message is held. A message's unit has the stamp `m:<sha256>` of its unquoted
/// contents and its byte range ([`At::MboxRange`]): a message whose bytes stay keeps its unit
/// when others come or go. Its key comes from its header block; a message without a Message-ID
/// is read whole once more for its content key, within `max_file_bytes`.
///
/// Not read, each a line of the level: a message larger than `max_file_bytes` (its number and
/// size), the bytes before the first separator (one line, which also names the lines there
/// that may start a message), a message whose header block passes the cap or holds no mail
/// header, and the rest of a file
/// that cannot be read (the level is then unknown). A body line that starts with `From ` is an
/// Info note of its message ([`MailItem::notes`]).
///
/// Work: the bytes split ([`mbox_bytes_split`]), one more read of a message without a
/// Message-ID.
pub struct MboxReader<'f> {
    file: &'f std::fs::File,
    rel: String,
    path: MailboxPath,
    account: Option<String>,
    caps: Caps,
    number: usize,
    /// The messages the last walk found, over the file limit or not.
    found: std::cell::Cell<u64>,
    /// The lines before the first separator that start with `From ` but are none, and the
    /// first of them.
    hints: std::cell::Cell<(u64, Option<u64>)>,
}

impl<'f> MboxReader<'f> {
    /// The mbox `file` open for reading, at the source-relative path `rel`, the mailbox `path`
    /// (empty when not known), with the default caps, no account and the number 0.
    pub fn new(file: &'f std::fs::File, rel: impl Into<String>, path: MailboxPath) -> Self {
        MboxReader {
            file,
            rel: rel.into(),
            path,
            account: None,
            caps: Caps::default(),
            number: 0,
            found: std::cell::Cell::new(0),
            hints: std::cell::Cell::new((0, None)),
        }
    }

    /// The messages the last [`ContainerReader::walk`] found, over the file limit or not: 0
    /// when the file holds no separator line, only text.
    pub fn messages_found(&self) -> u64 {
        self.found.get()
    }

    /// The lines before the first separator that the last walk saw start with `From ` but
    /// are no separator (with or without a date), and the first of them (counted from 1).
    pub fn preamble_hints(&self) -> (u64, Option<u64>) {
        self.hints.get()
    }

    fn hint(&self, line: u64) {
        let (n, first) = self.hints.get();
        self.hints.set((n + 1, first.or(Some(line))));
    }

    /// The same reader with the `account` folder the store layout shows.
    #[must_use]
    pub fn with_account(mut self, account: Option<String>) -> Self {
        self.account = account;
        self
    }

    /// The same reader with `caps`: `max_header_bytes` caps each header block kept,
    /// `max_list_items` the From addresses kept.
    #[must_use]
    pub fn with_caps(mut self, caps: Caps) -> Self {
        self.caps = caps;
        self
    }

    /// The same reader giving its units the mbox number `number` ([`At::MboxRange::mbox`]).
    #[must_use]
    pub fn with_number(mut self, number: usize) -> Self {
        self.number = number;
        self
    }

    /// A not-read line of the level at `address` for the entry `name`.
    fn loss(&self, address: &str, name: &str, what: &str, why: String) -> WalkLoss {
        WalkLoss {
            address: if name.is_empty() {
                address.to_string()
            } else {
                format!("{address}/{name}")
            },
            parent: address.to_string(),
            source_rel: self.rel.clone(),
            what: what.to_string(),
            why,
        }
    }

    /// The mail item of the message `found`; the error is the not-read reason.
    fn item(&self, found: &MboxFound) -> Result<MailItem, NotRead> {
        let entry = &found.entry;
        let cap = self.caps.max_header_bytes;
        if entry.head_cut {
            return Err(NotRead::fixed(format!(
                "its header block is larger than {cap} bytes (max_header_bytes), not read"
            )));
        }
        let message = mimeparts::parse(&entry.head, &self.caps)
            .map_err(|_| NotRead::fixed(WHY_NO_HEADER.to_string()))?;
        let env = &message.envelope;
        let key = match env.message_id.as_deref().and_then(normalize_id) {
            // The key the read makes from the same Message-ID.
            Some(id) => id_key(&id).as_str().to_string(),
            None => {
                // A content key needs the first body part: the message is read once more.
                let bytes = mbox_message(self.file, entry.offset, entry.len - entry.tail)
                    .map_err(|e| NotRead::io(&e))?;
                if sha256_hex(&bytes) != entry.sha256 {
                    return Err(NotRead::io(&io::Error::other(
                        "the file changed while it was read",
                    )));
                }
                rezzer_read_mail::message_key(&bytes, MBOX_MESSAGE_NAME, SourceFormat::Mbox)
                    .ok_or_else(|| NotRead::fixed(WHY_NO_HEADER.to_string()))?
                    .key
            }
        };
        let mut item = MailItem::new(
            key,
            self.path.clone(),
            mailbox_role(&self.path, true),
            SourceFormat::Mbox,
        );
        item.delivered_utc = env.delivered.as_ref().and_then(|d| d.utc_seconds);
        item.sha256 = Some(entry.sha256.clone());
        item.head_from = addresses(&env.from, self.caps.max_list_items);
        // Kept or dropped by the file's support once every message is walked
        // ([`MailItem::settle_takeout`]).
        item.labels = env
            .gmail_labels
            .as_deref()
            .map(parse_gmail_labels)
            .unwrap_or_default();
        item.takeout = env.gmail_labels.is_some();
        item.account.clone_from(&self.account);
        item.notes.clone_from(&found.notes);
        Ok(item)
    }
}

/// The one message of the bytes of a mail file that starts with a `From ` line (a loose file of
/// a plain folder whose split gives exactly one message, see `Run::walk_mbox`): its contents
/// without the separator line and the tail, unquoted, as an mbox message is read, and their
/// SHA-256. `None` when the bytes hold no message, more than one, or one past
/// `max_message_bytes`. Counted as split bytes.
pub(crate) fn single_message(bytes: &[u8], limits: &Limits) -> Option<(Vec<u8>, String)> {
    let caps = MboxCaps {
        max_message_bytes: limits.max_file_bytes,
        max_head_bytes: Caps::default().max_header_bytes,
    };
    count_split(bytes.len() as u64);
    let mut one: Option<MboxEntry> = None;
    for event in Splitter::new(io::BufReader::new(bytes), caps) {
        match event.ok()? {
            MboxEvent::Message(entry) if one.is_none() => one = Some(entry),
            MboxEvent::Message(_) | MboxEvent::TooLarge { .. } => return None,
            _ => {}
        }
    }
    let entry = one?;
    let start = usize::try_from(entry.offset).ok()?;
    let end = usize::try_from(entry.offset + entry.len - entry.tail).ok()?;
    let raw = bytes.get(start..end)?;
    let body = raw
        .iter()
        .position(|b| *b == b'\n')
        .map_or(raw.len(), |i| i + 1);
    Some((mailstore::unquote(&raw[body..]), entry.sha256))
}

/// The name a message of an mbox is read under: a plain mail.
pub(crate) const MBOX_MESSAGE_NAME: &str = "message.eml";

impl ContainerReader for MboxReader<'_> {
    fn id(&self) -> &'static str {
        "mbox"
    }

    /// Splits the mbox under `address` (its own level): its level, one unit per mail key and a
    /// line per part that is not read. An I/O error at the start is the error; one later ends
    /// the split with a line, and the level is unknown.
    fn walk(&self, address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked> {
        self.found.set(0);
        self.hints.set((0, None));
        if opts.cancelled() {
            return Ok(Walked {
                cancelled: true,
                ..Walked::default()
            });
        }
        let max = limits.max_file_bytes;
        let caps = MboxCaps {
            max_message_bytes: max,
            max_head_bytes: self.caps.max_header_bytes,
        };
        let mut start = self.file;
        start.seek(SeekFrom::Start(0))?;
        let mut walked = Walked {
            complete: true,
            ..Walked::default()
        };
        let mut losses: Vec<WalkLoss> = Vec::new();
        let mut found: Vec<MboxFound> = Vec::new();
        let mut notes: HashMap<u64, Vec<String>> = HashMap::new();
        // Each note once per message: a message with many such lines gets one of each kind.
        fn note(notes: &mut HashMap<u64, Vec<String>>, index: u64, text: &str) {
            let list = notes.entry(index).or_default();
            if !list.iter().any(|n| n == text) {
                list.push(text.to_string());
            }
        }
        let room = limits.max_container_entries;
        let mut lines: u64 = 0;
        let mut split: u64 = 0;
        // The lines before the first separator that may start a message.
        let mut preamble_separators: Vec<u64> = Vec::new();
        let mut cut = false;
        for event in Splitter::new(io::BufReader::new(self.file), caps) {
            // Per event: a stop ends the split before the next message is looked at.
            if opts.cancelled() {
                walked.cancelled = true;
                break;
            }
            let event = match event {
                Ok(event) => event,
                Err(e) => {
                    losses.push(self.loss(
                        address,
                        "",
                        "entries",
                        format!(
                            "the rest of the file could not be read ({}), not read",
                            reason(&e)
                        ),
                    ));
                    cut = true;
                    break;
                }
            };
            let line = matches!(
                event,
                MboxEvent::Message(_) | MboxEvent::TooLarge { .. } | MboxEvent::Preamble { .. }
            );
            if line && lines >= room {
                losses.push(self.loss(
                    address,
                    "",
                    "entries",
                    format!(
                        "more messages in {} not walked; {}",
                        self.rel,
                        super::folder::limit_hint(room)
                    ),
                ));
                walked.complete = false;
                cut = true;
                break;
            }
            lines += u64::from(line);
            match event {
                MboxEvent::Message(entry) => {
                    self.found.set(self.found.get() + 1);
                    split += entry.len;
                    let notes = notes.remove(&entry.index).unwrap_or_default();
                    found.push(MboxFound { entry, notes });
                }
                MboxEvent::TooLarge { index, len, .. } => {
                    self.found.set(self.found.get() + 1);
                    split += len;
                    notes.remove(&index);
                    let n = index + 1;
                    losses.push(self.loss(
                        address,
                        &format!("message-{n}"),
                        "message",
                        format!(
                            "message {n} has {len} bytes in the file and is larger than \
                             max_file_bytes ({max} bytes), not read"
                        ),
                    ));
                }
                MboxEvent::Preamble { len } => {
                    split += len;
                    let mut why =
                        format!("{len} bytes before the first separator line are no message");
                    // Its possible separators were reported before it: said in its one line.
                    if let Some(first) = preamble_separators.first() {
                        let n = preamble_separators.len();
                        why.push_str(&format!(
                            "; {n} {} in them may start a message (the first is line {first}): \
                             {POSSIBLE_SEPARATOR_NOTE}",
                            if n == 1 { "line" } else { "lines" }
                        ));
                    }
                    why.push_str(", not read");
                    losses.push(self.loss(address, "preamble", "text", why));
                }
                MboxEvent::UndatedFrom {
                    index: Some(index), ..
                } => note(&mut notes, index, UNDATED_FROM_NOTE),
                // In the bytes before the first separator: said with them.
                MboxEvent::UndatedFrom { index: None, line } => self.hint(line),
                MboxEvent::PossibleSeparator {
                    index: Some(index), ..
                } => note(&mut notes, index, POSSIBLE_SEPARATOR_NOTE),
                // In the bytes before the first separator: said with them.
                MboxEvent::PossibleSeparator { index: None, line } => {
                    self.hint(line);
                    preamble_separators.push(line);
                }
            }
        }
        count_split(split);
        let mut met: Vec<Met<MboxEntry>> = Vec::with_capacity(found.len());
        for f in found {
            if walked.cancelled || opts.cancelled() {
                walked.cancelled = true;
                break;
            }
            let n = f.entry.index + 1;
            match self.item(&f) {
                Ok(mut item) => {
                    // Its place in the file, for copies with equal bytes only.
                    item.place = format!("{:020}", f.entry.offset);
                    met.push(Met {
                        item,
                        data: f.entry,
                    });
                }
                Err(not_read) => {
                    cut |= not_read.io;
                    losses.push(self.loss(
                        address,
                        &format!("message-{n}"),
                        "message",
                        format!("message {n}: {}", not_read.why),
                    ));
                }
            }
        }
        // Takeout support (spec line 108): every message of the whole file walked and labelled,
        // outside a Thunderbird profile. `takeout` holds whether this message has the field
        // until here. A cut walk saw only part of the file: no support.
        let labelled = met.iter().filter(|m| m.item.takeout).count() as u64;
        let takeout = self.account.is_none()
            && !cut
            && !walked.cancelled
            && met.len() as u64 == self.found.get()
            && mailstore::is_takeout(self.found.get(), labelled);
        // Every message read and labelled, but not the whole file: the support is not known.
        // Said in each document (no silent gap), and marked in the stamp, so a file whose
        // support becomes known (or plainly absent) reads its messages again.
        let unknown = self.account.is_none()
            && !walked.cancelled
            && !takeout
            && mailstore::labels_unknown(self.found.get(), met.len() as u64, labelled, cut);
        for m in &mut met {
            m.item.settle_takeout(takeout);
            if unknown {
                m.item.notes.push(mailstore::LABELS_UNKNOWN.to_string());
            }
        }
        // Every mbox item has its hash: its stamp; a message of a Takeout export carries the
        // mark too, so a file that gains or loses the support reads its messages again.
        let mark = if takeout {
            TAKEOUT_STAMP
        } else if unknown {
            LABELS_UNKNOWN_STAMP
        } else {
            ""
        };
        let rel = &self.rel;
        let number = self.number;
        walked
            .units
            .extend(units_by_key(met, address, |item, entry| LevelCopy {
                // No byte position: a message keeps its source when others come or go.
                source_rel: format!("{rel}/{}", item.key),
                item,
                // The empty line before the next separator is not the message's.
                size: entry.len - entry.tail,
                stamp: format!("m:{}{mark}", entry.sha256),
                at: At::MboxRange {
                    mbox: number,
                    offset: entry.offset,
                    len: entry.len - entry.tail,
                },
            }));
        if self.path.0.is_empty() {
            losses.push(self.loss(address, "", "folder", WHY_FOLDER_UNKNOWN.to_string()));
        }
        let name = self.rel.rsplit('/').next().unwrap_or_default();
        walked.levels.push(LevelItem {
            address: address.to_string(),
            parent: String::new(),
            title: if self.path.0.is_empty() {
                name.to_string()
            } else {
                self.path.0.join("/")
            },
            source_rel: self.rel.clone(),
        });
        if cut {
            // What was not split is not known: the level's old lines stay.
            walked.unknown_levels.push(address.to_string());
        }
        walked.complete &= !walked.cancelled;
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        walked.losses = losses;
        Ok(walked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The count `stamp_copies` reads back is the one `copies_part` writes, after any base;
    /// a stamp without a copies part holds one copy.
    #[test]
    fn stamp_copies_reads_the_copies_part() {
        for n in [2usize, 3, 12] {
            let stamps: Vec<String> = (0..n).map(|i| format!("m:{i:064x}")).collect();
            let part = copies_part(stamps.iter().map(String::as_str));
            for base in [
                "m:ab",
                "m:ab+takeout",
                "m:ab+labels-unknown",
                "1700000000:12",
            ] {
                let stamp = format!("{base}{part}");
                assert_eq!(crate::walk::stamp_copies(&stamp), n as u64, "{stamp}");
            }
        }
        assert_eq!(copies_part(["m:ab"].into_iter()), "");
        assert_eq!(crate::walk::stamp_copies("m:ab"), 1);
        assert_eq!(crate::walk::stamp_copies("m:ab+takeout"), 1);
    }

    /// The hash of an mbox stamp is the same with either mark and without one, so a message
    /// whose file gains or loses a mark is found by its hash (a journal line written before the
    /// labels mark existed still reads).
    #[test]
    fn mbox_stamp_hash_drops_either_mark() {
        for stamp in ["m:ab", "m:ab+takeout", "m:ab+labels-unknown"] {
            assert_eq!(mbox_stamp_hash(stamp), Some("ab"), "{stamp}");
        }
        assert_eq!(mbox_stamp_hash("1700000000:12"), None);
    }

    #[cfg(unix)]
    #[test]
    fn labels_of_names_that_are_not_utf8_stay_apart() {
        use std::os::unix::ffi::OsStrExt;
        let a = label(OsStr::from_bytes(b"\xff1.host"));
        let b = label(OsStr::from_bytes(b"\xfe1.host"));
        assert_ne!(a, b);
        assert!(a.starts_with("\u{FFFD}1.host"), "{a}");
        assert_eq!(label(OsStr::new("1.host")), "1.host");
    }

    /// A Maildir of `mail` files of the Maildir form and `other` plain files, the plain ones
    /// sorting `before` or after the mail ones.
    fn sampled(mail: usize, other: usize, before: bool) -> bool {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        for i in 0..mail {
            let name = format!("cur/1000000000.{i:04}.host");
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        // `0` sorts before `1`, `z` after it.
        let lead = if before { "0" } else { "z" };
        for i in 0..other {
            let name = format!("cur/{lead}note{i:04}.txt");
            std::fs::write(dir.path().join(name), b"plain\n").unwrap();
        }
        let folder = Folder::open(dir.path()).unwrap().unwrap();
        supported(&folder, &Caps::default(), &WalkOptions::default())
    }

    #[test]
    fn the_support_sample_moves_the_choice_both_ways() {
        let n = SUPPORT_SAMPLE;
        // All files counted, mail is a minority (n of 2n + 1); the sample sees only mail.
        assert!(sampled(n, n + 1, false));
        // All files counted, mail is a majority (n + 1 of 2n + 1); the sample sees none.
        assert!(!sampled(n + 1, n, true));
        // Within the sample the majority decides.
        assert!(sampled(3, 2, true));
        assert!(!sampled(2, 3, false));
    }

    #[test]
    fn a_cancelled_support_check_takes_the_folder_as_plain() {
        let opts = WalkOptions {
            cancel: Some(rezzer_limits::CancelToken::default()),
            ..WalkOptions::default()
        };
        opts.cancel.as_ref().unwrap().cancel();
        let dir = tempfile::tempdir().unwrap();
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        std::fs::write(dir.path().join("cur/1000000000.1.host"), b"x").unwrap();
        let folder = Folder::open(dir.path()).unwrap().unwrap();
        assert!(supported(
            &folder,
            &Caps::default(),
            &WalkOptions::default()
        ));
        assert!(!supported(&folder, &Caps::default(), &opts));
        // An empty Maildir is taken as one, but not when the check was stopped: a stop gives
        // no evidence.
        let empty = tempfile::tempdir().unwrap();
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(empty.path().join(sub)).unwrap();
        }
        let folder = Folder::open(empty.path()).unwrap().unwrap();
        assert!(supported(
            &folder,
            &Caps::default(),
            &WalkOptions::default()
        ));
        assert!(!supported(&folder, &Caps::default(), &opts));
    }

    /// A carried mailbox walked again after all is cut by the entry limit like any walk, and
    /// says so (`hit`), so the run does not take the cut walk as the whole mailbox.
    #[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
    #[test]
    fn a_mailbox_walked_again_says_when_the_entry_limit_cut_it() {
        let dir = tempfile::tempdir().unwrap();
        let mail = dir.path().join("Mail");
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(mail.join(sub)).unwrap();
        }
        for i in 0..3 {
            let name = format!("cur/1000000000.{i}.host:2,S");
            let message = format!("From: a@example.org\nMessage-ID: <{i}@example.org>\n\nx\n");
            std::fs::write(mail.join(name), message).unwrap();
        }
        let folder = Folder::open(&mail).unwrap().unwrap();
        let b = super::super::CarriedBox {
            address: "src/Mail".to_string(),
            dirs: vec![OsString::from("Mail")],
            path: MailboxPath(vec!["Mail".to_string()]),
            apple: false,
            account: None,
        };
        let walk = |max: u64| {
            let limits = Limits {
                max_container_entries: max,
                ..Limits::default()
            };
            walk_box(&folder, &b, &limits, &WalkOptions::default())
        };
        let whole = walk(10);
        assert_eq!(
            (whole.units.len(), whole.hit, whole.cancelled),
            (3, false, false)
        );
        let cut = walk(2);
        assert!(cut.hit, "{} units", cut.units.len());
        assert!(!cut.cancelled);
    }

    #[cfg(unix)]
    #[test]
    fn unique_names_keep_their_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let a = unique_os(OsStr::from_bytes(b"\xff1.host:2,S"));
        let b = unique_os(OsStr::from_bytes(b"\xfe1.host:2,S"));
        assert_ne!(a, b);
        assert_eq!(a.as_bytes(), b"\xff1.host");
        assert_eq!(
            unique_os(OsStr::new("1.host!2,RS")),
            OsString::from("1.host")
        );
        assert_eq!(unique_os(OsStr::new("1.host")), OsString::from("1.host"));
        // As `mailstore::unique_name`: an empty stem keeps the whole name.
        assert_eq!(unique_os(OsStr::new(":2,S")), OsString::from(":2,S"));
        assert_eq!(unique_os(OsStr::new("..:2,S")), OsString::from("..:2,S"));
    }

    #[test]
    fn the_header_block_ends_at_its_empty_line() {
        assert_eq!(header_end(b"A: b\n\nbody"), Some(6));
        assert_eq!(header_end(b"A: b\r\n\r\nbody"), Some(8));
        assert_eq!(header_end(b"A: b\r\n"), None);
        // The first empty line closes the block, whatever the line ends.
        assert_eq!(header_end(b"A: b\n\r\nC: d\n\n"), Some(7));
    }

    #[test]
    fn store_titles_lose_their_suffix_only_when_a_name_is_left() {
        let tb = DirKind::ThunderbirdChildren;
        assert_eq!(level_title("Inbox.sbd", tb, None), "Inbox");
        assert_eq!(level_title(".sbd", tb, None), ".sbd");
        assert_eq!(level_title("Inbox.sbd", DirKind::Plain, None), "Inbox.sbd");
        let p = MailboxPath(vec!["Archive".to_string(), "2019".to_string()]);
        assert_eq!(
            level_title(".Archive.2019", DirKind::Maildir, Some(&p)),
            "Archive/2019"
        );
    }

    #[test]
    fn maildirpp_children_are_planned_without_their_dot() {
        assert_eq!(maildirpp_leaf(".Sent"), "Sent");
        assert_eq!(maildirpp_leaf(".Archive.2019"), "Archive.2019");
        assert_eq!(maildirpp_leaf(".Entw&APw-rfe"), "Entw&APw-rfe");
        assert_eq!(maildirpp_leaf(".A&-"), "A&-");
        assert_eq!(maildirpp_leaf(".A&"), "A&");
        assert_eq!(maildirpp_leaf(".Archive..2019"), "Archive..2019");
    }
}
