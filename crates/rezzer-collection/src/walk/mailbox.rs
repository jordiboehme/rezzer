// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mailbox walks: the messages of a Maildir as units, each named by its mail key.
//!
//! A Maildir message is a file in `cur/` or `new/` (`tmp/` holds mail still being written and
//! is never listed). Its identity is its unique name (the file name before `:2,` or `!2,`), so a
//! flag change or a move from `new/` to `cur/` keeps the unit, its source path and its stamp.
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

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Seek, SeekFrom};

use mailstore::{
    DirEntry, DirKind, MailboxPath, MailboxRole, id_key, mailbox_role, normalize_id,
    parse_gmail_labels,
};
use mimeparts::Caps;
use rezzer_limits::Limits;
use rezzer_pipeline::{EntryKind, Folder, Meta, is_plain_component};
use rezzer_read_mail::SourceFormat;
use sha2::{Digest, Sha256};

use super::{
    At, ContainerReader, HIDDEN_WHY, LevelItem, UnitItem, WalkLoss, WalkOptions, Walked, file_stamp,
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
    /// The SHA-256 of the message bytes, when the walk read them all; `None` when it read the
    /// header block only (a Maildir message with a Message-ID).
    pub sha256: Option<String>,
    /// The From addresses, lowercased, without display names, at most `max_list_items`.
    pub head_from: Vec<String>,
    /// The labels of `X-Gmail-Labels`, as written, in order.
    pub labels: Vec<String>,
}

#[cfg(debug_assertions)]
thread_local! {
    static HEADER_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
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
    let cut = [&b":2,"[..], &b"!2,"[..]]
        .iter()
        .filter_map(|sep| bytes.windows(sep.len()).position(|w| w == *sep))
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
fn read_head(file: &mut std::fs::File, cap: usize) -> io::Result<Head> {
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
                if let Some(f) = self.entry(&sub, dir, name, out) {
                    found.push(f);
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

    /// Walks the messages: one unit per mail key, the first by unique name bytes; every other
    /// copy is a not-read line.
    pub(super) fn walk(&self) -> Messages {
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
                continue;
            }
            let shown = format!("{}/{}", f.dir, f.name.to_string_lossy());
            seen.insert(f.unique_raw.clone(), shown);
            found.push(f);
        }
        found.sort_by(|a, b| {
            a.unique_raw
                .as_encoded_bytes()
                .cmp(b.unique_raw.as_encoded_bytes())
        });
        let mut keys: HashSet<String> = HashSet::new();
        for f in found {
            if out.cancelled || self.opts.cancelled() {
                out.cancelled = true;
                break;
            }
            let at = rel(self.dirs, &[OsStr::new(f.dir), &f.name]);
            let item = match self.read_item(&f) {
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
            if !keys.insert(item.key.clone()) {
                let why = format!(
                    "another copy of the mail {} in this mailbox, read once",
                    item.key
                );
                out.losses.push(self.loss(&f.unique, at, "file", why));
                continue;
            }
            let mut dirs = self.dirs.to_vec();
            dirs.push(OsString::from(f.dir));
            out.units.push(UnitItem {
                address: format!("{}/{}", self.address, item.key),
                parent: self.address.to_string(),
                leaf: item.key.clone(),
                source_rel: rel(self.dirs, &[OsStr::new(&f.unique)]),
                size: f.meta.size,
                stamp: file_stamp(&f.meta),
                at: At::MailFile { dirs, name: f.name },
                mail: Some(Box::new(item)),
            });
        }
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
        Ok(MailItem {
            key,
            folder: self.path.clone(),
            role: mailbox_role(self.path, true),
            source_format: SourceFormat::Maildir,
            delivered_utc: env.delivered.as_ref().and_then(|d| d.utc_seconds),
            sha256,
            head_from: addresses(&env.from, self.caps.max_list_items),
            labels: env
                .gmail_labels
                .as_deref()
                .map(parse_gmail_labels)
                .unwrap_or_default(),
        })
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
    if matches!(kind, DirKind::AppleStore | DirKind::ThunderbirdChildren) {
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

/// A reader of one mailbox folder: a Maildir's messages under the mailbox's level.
pub struct MailboxReader<'f> {
    folder: &'f Folder,
    dirs: Vec<OsString>,
    path: MailboxPath,
    caps: Caps,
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
        "maildir"
    }

    /// Lists the mailbox under `address` (its own level): its level and one unit per message
    /// of `cur/` and `new/`. The other entries of the Maildir folder (its child mailboxes, the
    /// mail program's files) are the folder walk's.
    fn walk(&self, address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked> {
        if opts.cancelled() {
            return Ok(Walked {
                cancelled: true,
                ..Walked::default()
            });
        }
        let got = Maildir {
            folder: self.folder,
            address,
            dirs: &self.dirs,
            path: &self.path,
            caps: &self.caps,
            limits,
            opts,
            room: limits.max_container_entries,
        }
        .walk();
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
                title: level_title(&name, DirKind::Maildir, Some(&self.path)),
                source_rel: rel(&self.dirs, &[]),
            }],
            losses: got.losses,
            containers: Vec::new(),
            complete: !got.hit && !got.cancelled,
            cancelled: got.cancelled,
            unknown_levels: got.unknown,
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

#[cfg(test)]
mod tests {
    use super::*;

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
