// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mail units: a mail file read into the mail layout under the output root, with every file its
//! read makes journalled as an output of its own line (spec S3).
//!
//! A unit is a mail unit when its bytes are detected as an `.eml` and the registry reads that
//! format (a build without the mail reader reads no mail). The mail goes to `mail/<key>.md`,
//! its attachments, forwards and the files inside those to `mail/` and `attachment/`, each a
//! document of its own; none of them gets a journal line of its own. The line keeps the mail's
//! own facts in a [`MailLine`].
//!
//! A read that is not journalled (cut, held, a write error, a panic, a failed append) removes
//! only the mail's own new files, and only those no line names (the calling thread knows the
//! lines): an attachment or forward, or the mail's own document as a forward, may already be
//! named by the line of another mail read at the same time. The folders `mail/` and
//! `attachment/` themselves always stay.
//!
//! A mail line never sets `Entry::encrypted`: an S/MIME or PGP body is never opened with a
//! password, so a run with `--password` has no reason to read the mail again.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};

use rezzer_mail::{
    AttachmentFiles, Derived, DerivedBytes, EMLX_TAIL_NOTE, ForwardFiles, MailDone, MailOut,
    forward_prefix, read_derived_in, read_mail, reads_for,
};
use rezzer_model::{
    Completeness, FormatId, Loss, LossReason, MailAddress, MailCopies, MailFacts, Registry,
    Severity,
};
use rezzer_pipeline::{
    ATTACHMENT_DIR, EntryKind, Folder, MAIL_DIR, Opened, Written, WrittenFile, folder_stem,
    parts_folder,
};
use rezzer_read_mail::{DerivedKind, MessageContext, PartialFiles, SourceFormat, message_key};
use sha2::{Digest, Sha256};

use super::{
    Carried, CopyPlan, Ctx, Done, ReadUnit, Run, changed, completeness_name, failed, folders_of,
    reader_of,
};
use crate::journal::{
    Entry, JournalKind, LineAttachment, LinePart, MailLine, Output, PartRank, unit_outputs,
};
use crate::walk::{At, LevelCopy, MailItem, UnitItem, Walked, stamp_base};
use mailstore::{MailboxPath, MailboxRole};

/// The copy order (spec: one Message-ID with different contents is one document): which of
/// two copies of one mail is the primary, the same in every walk order. `Less` puts `a` first.
/// Step by step: a copy outside a Sent mailbox first; then the earliest delivery
/// (`delivered_utc`, an instant, so the clock and its zone never decide alone; a copy without
/// one after those with one); then the smallest content hash (a copy whose hash is not known
/// after those with one); then the address bytes, which decide only between copies whose
/// bytes are equal (any of them gives the same document).
pub(crate) fn primary_order(
    a: &MailItem,
    b: &MailItem,
    a_address: &str,
    b_address: &str,
) -> Ordering {
    let sent = |m: &MailItem| m.role == MailboxRole::Sent;
    let delivered = |m: &MailItem| (m.delivered_utc.is_none(), m.delivered_utc);
    let hash = |m: &MailItem| (m.sha256.is_none(), m.sha256.clone());
    sent(a)
        .cmp(&sent(b))
        .then_with(|| delivered(a).cmp(&delivered(b)))
        .then_with(|| hash(a).cmp(&hash(b)))
        .then_with(|| a_address.as_bytes().cmp(b_address.as_bytes()))
}

thread_local! {
    static MAILS_READ_AGAIN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one carried mail read again for its parts (a donor or a forwarder).
#[allow(dead_code)]
pub(super) fn count_mail_read_again() {
    #[cfg(debug_assertions)]
    MAILS_READ_AGAIN.with(|c| c.set(c.get().saturating_add(1)));
}

/// How many carried mails this thread's runs read again for their parts: a donor whose part's
/// names or best holder changed, or a forwarder whose forwarded unit came or went. Counted in
/// debug builds only; `None` in release builds.
pub fn mails_read_again() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(MAILS_READ_AGAIN.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

thread_local! {
    static DERIVED_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one derived part read by the derived phase of a run on this thread (the calling
/// thread, which takes every result of the pool).
pub(super) fn count_derived_read() {
    #[cfg(debug_assertions)]
    DERIVED_READS.with(|c| c.set(c.get().saturating_add(1)));
}

/// The derived parts (attachments, forwards and the files inside those) the derived phases of
/// the runs on this thread read so far; `None` in a release build. A test reads it on the
/// calling thread before and after a run.
pub fn derived_reads() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(DERIVED_READS.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The copy choice of a run (`plan_mail`): for each mail key, the copy that is read and what its
/// read is told about the others.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct MailPlan {
    /// The address of the unit whose copy is read, by mail key.
    pub primaries: BTreeMap<String /* key */, String /* address */>,
    /// Every key's copies.
    pub copies: BTreeMap<String, CopyGroup>,
    /// The account's addresses: the setting and every From address of the mails in Sent
    /// mailboxes, lowercased, sorted, each once.
    pub account_addresses: Vec<String>,
    /// Which copy of the primary's unit is read, by mail key: 0 the unit's own, `n` its
    /// `others[n - 1]` (copies in one mailbox share one unit).
    pub members: BTreeMap<String, usize>,
}

/// The copies of one mail key (see [`MailPlan`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CopyGroup {
    /// The addresses of the other units with a copy, sorted: each gets a copy line.
    pub addresses: Vec<String>,
    /// The folders of every copy, sorted, each once.
    pub folders: Vec<MailboxPath>,
    /// The labels of every copy, as written, sorted, each once.
    pub labels: Vec<String>,
    /// The bytes of the copies are not all equal (only copies with a known hash compare).
    pub differ: bool,
    /// The SHA-256 of the sorted copy addresses and the primary's address
    /// (`MailLine::group`).
    pub signature: String,
    /// How many copies there are, those in the primary's own mailbox included.
    pub count: u32,
}

/// The signature of a group (see [`CopyGroup::signature`]): `copies` sorted.
pub(crate) fn group_signature(copies: &[String], primary: &str) -> String {
    let mut text = String::new();
    for c in copies {
        text.push_str(c);
        text.push('\n');
    }
    text.push('=');
    text.push_str(primary);
    sha256_hex(text.as_bytes())
}

/// The rank of a source format between copies with equal bytes: `.eml` before Maildir, mbox and
/// `.emlx`, so names never pick the format the document names.
fn format_rank(f: SourceFormat) -> u8 {
    match f {
        SourceFormat::Emlx => 3,
        SourceFormat::Mbox => 2,
        SourceFormat::Maildir => 1,
        SourceFormat::Eml => 0,
    }
}

/// The copy choice over the mail units of a walk (Review Focus: one document per mail, the same
/// in every walk order): the units grouped by key, each unit with the copies of its mailbox
/// ([`MailItem::others`]); the primary is the first copy by [`primary_order`], its last step
/// (between copies with equal bytes) by format rank, unit address and place. `differ` when the
/// known hashes are not all equal. `setting` holds the account's addresses known without the
/// units (the setting, and the From addresses of Sent copies whose lines are carried); with
/// `learn` (no account addresses given by the user) the From addresses of every copy in a Sent
/// mailbox join them. Pure: the order of `units` changes
/// nothing.
pub(crate) fn plan_mail(units: &[UnitItem], setting: &[String], learn: bool) -> MailPlan {
    struct Member<'u> {
        address: &'u str,
        n: usize,
        item: &'u MailItem,
        tie: String,
    }
    let mut groups: BTreeMap<&str, Vec<Member<'_>>> = BTreeMap::new();
    let mut accounts: Vec<String> = setting.iter().map(|a| a.to_lowercase()).collect();
    for u in units {
        let Some(own) = u.mail.as_deref() else {
            continue;
        };
        let items = std::iter::once(own).chain(own.others.iter().map(|c| &c.item));
        for (n, item) in items.enumerate() {
            if learn && item.role == MailboxRole::Sent {
                accounts.extend(item.head_from.iter().map(|a| a.to_lowercase()));
            }
            let tie = format!(
                "{}{}\0{}",
                format_rank(item.source_format),
                u.address,
                item.place
            );
            groups.entry(own.key.as_str()).or_default().push(Member {
                address: &u.address,
                n,
                item,
                tie,
            });
        }
    }
    accounts.sort_unstable();
    accounts.dedup();
    let mut plan = MailPlan {
        account_addresses: accounts,
        ..MailPlan::default()
    };
    for (key, mut members) in groups {
        members.sort_by(|a, b| primary_order(a.item, b.item, &a.tie, &b.tie));
        let primary = &members[0];
        let mut hashes: Vec<&str> = members
            .iter()
            .filter_map(|m| m.item.sha256.as_deref())
            .collect();
        hashes.sort_unstable();
        let mut addresses: Vec<String> = members
            .iter()
            .filter(|m| m.address != primary.address)
            .map(|m| m.address.to_string())
            .collect();
        addresses.sort_unstable();
        addresses.dedup();
        let mut folders: Vec<MailboxPath> = members
            .iter()
            .map(|m| m.item.folder.clone())
            .filter(|f| !f.0.is_empty())
            .collect();
        folders.sort();
        folders.dedup();
        let mut labels: Vec<String> = members
            .iter()
            .flat_map(|m| m.item.labels.iter().cloned())
            .collect();
        labels.sort();
        labels.dedup();
        let signature = group_signature(&addresses, primary.address);
        plan.primaries
            .insert(key.to_string(), primary.address.to_string());
        plan.members.insert(key.to_string(), primary.n);
        plan.copies.insert(
            key.to_string(),
            CopyGroup {
                addresses,
                folders,
                labels,
                differ: hashes.windows(2).any(|w| w[0] != w[1]),
                signature,
                count: u32::try_from(members.len()).unwrap_or(u32::MAX),
            },
        );
    }
    plan
}

/// Makes copy `n` of the unit `u` (0 its own, `n` its `others[n - 1]`, see
/// [`MailItem::others`]) the one the unit reads: where it is, its stamp (with the unit's copies
/// part), size and source; the unit's own copy joins the others.
pub(crate) fn choose_member(u: &mut UnitItem, n: usize) {
    if n == 0 {
        return;
    }
    let Some(mail) = u.mail.as_deref_mut() else {
        return;
    };
    if n > mail.others.len() {
        return;
    }
    let part = u.stamp[stamp_base(&u.stamp).len()..].to_string();
    let chosen = mail.others.remove(n - 1);
    let mut others = std::mem::take(&mut mail.others);
    let mut own = std::mem::replace(mail, chosen.item);
    own.others = Vec::new();
    others.push(LevelCopy {
        item: own,
        at: std::mem::replace(&mut u.at, chosen.at),
        stamp: stamp_base(&u.stamp).to_string(),
        size: u.size,
        source_rel: std::mem::replace(&mut u.source_rel, chosen.source_rel),
    });
    others.sort_by(|a, b| a.item.place.as_bytes().cmp(b.item.place.as_bytes()));
    mail.others = others;
    u.size = chosen.size;
    u.stamp = format!("{}{part}", chosen.stamp);
}

/// The suffix of an Apple Mail message whose large parts are kept outside it.
const PARTIAL_SUFFIX: &str = ".partial.emlx";

/// The bytes after an `.emlx` message the frame check looks at, as `rezzer-mail` does.
const EMLX_TAIL_SNIFF_BYTES: usize = 4096;

/// The SHA-256 of `bytes`, lowercase hex.
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// An `.emlx` of a mailbox's walk, framed for its read: the count line and the counted message
/// (the property list after it never reaches the read, so a flag change cannot change the
/// document), the hash of the counted message, and a note when the bytes after it are no
/// property list. `None` when the bytes are no `.emlx` frame (the walk checked them; the file
/// changed since): the read then gets them whole and names what it finds.
fn frame_emlx(bytes: &[u8], name: &str) -> Option<(Vec<u8>, String, Option<Loss>)> {
    let frame = mailstore::parse_emlx(bytes, name).ok()?;
    let end = frame.message.end;
    let sha = sha256_hex(&bytes[frame.message.clone()]);
    let tail = &bytes[end..bytes.len().min(end.saturating_add(EMLX_TAIL_SNIFF_BYTES))];
    let note = (!mailstore::plist_follows(tail)).then(|| Loss {
        location: "document".to_string(),
        what: EMLX_TAIL_NOTE.to_string(),
        why: LossReason::Damaged,
        severity: Severity::Warning,
    });
    Some((bytes[..end].to_vec(), sha, note))
}

/// The stem of a partial message's file name (`4711` of `4711.partial.emlx`, ASCII case
/// ignored), the name of its folder in `Attachments/`.
fn partial_stem(name: &str) -> Option<&str> {
    let cut = name.len().checked_sub(PARTIAL_SUFFIX.len())?;
    let (stem, suffix) = (name.get(..cut)?, name.get(cut..)?);
    (suffix.eq_ignore_ascii_case(PARTIAL_SUFFIX) && !stem.is_empty()).then_some(stem)
}

/// What the walk saw of the message file of `mail` when it hashed it (see [`Entry::seen`]):
/// only for an item whose walk read the file at a known file stamp (an Apple Mail `.emlx`).
pub(super) fn seen_of(mail: &MailItem) -> Option<crate::journal::SeenFile> {
    Some(crate::journal::SeenFile {
        source: mail.place.clone(),
        stamp: mail.file.clone()?,
        sha256: mail.sha256.clone()?,
    })
}

/// The mail line `e` of `item` with the file stamp the walk saw now (see [`Entry::seen`]),
/// when the line holds at the item's stamp and recorded another file stamp: a standing line
/// is not journalled again otherwise, and the next walk would hash the file again.
pub(super) fn seen_again(e: Option<&Entry>, item: &UnitItem) -> Option<Entry> {
    let e = e?;
    let seen = item.mail.as_deref().and_then(seen_of)?;
    if e.kind != JournalKind::Unit
        || e.mail.is_none()
        || e.stamp != item.stamp
        || e.seen.as_ref() == Some(&seen)
    {
        return None;
    }
    let mut line = e.clone();
    line.seen = Some(seen);
    Some(line)
}

/// The mail item a standing line `m` (read as `f`) gives a loose file or archive member at
/// `place` in the folder `path`: its key and From addresses, nothing read (`from_line`).
fn line_item(m: &MailLine, f: FormatId, path: &MailboxPath, place: &str) -> MailItem {
    let format = if f == FormatId::Emlx {
        SourceFormat::Emlx
    } else {
        SourceFormat::Eml
    };
    let mut item = MailItem::new(m.key.clone(), path.clone(), MailboxRole::Unknown, format);
    item.head_from.clone_from(&m.from);
    item.place = place.to_string();
    item.from_line = true;
    item
}

/// Takes the first `room` bytes of a member and then refuses more, so only its start is
/// unpacked.
struct Prefix {
    buf: Vec<u8>,
    room: usize,
}

impl std::io::Write for Prefix {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let left = self.room - self.buf.len();
        if left == 0 {
            return Err(std::io::Error::other("enough"));
        }
        let take = left.min(data.len());
        self.buf.extend_from_slice(&data[..take]);
        Ok(take)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether a unit of `format` is read as a mail unit: an `.eml` or an `.emlx` the registry
/// has a reader for.
pub(super) fn is_mail_unit(registry: &Registry, format: FormatId) -> bool {
    matches!(format, FormatId::Eml | FormatId::Emlx) && registry.for_format(format).is_some()
}

/// Whether the unit line `e` is of a mail that was read into its level folder (by a Rezzer
/// without mail units): it is read again, so the mail moves to `mail/` and the old file is
/// removed. A failed mail unit without a mail line wrote nothing in the level folder, so it is
/// not read again for this.
pub(super) fn old_layout(e: &Entry, registry: &Registry) -> bool {
    let level = format!("{}/", e.parent);
    e.mail.is_none()
        && e.format.is_some_and(|f| is_mail_unit(registry, f))
        && e.outputs.iter().any(|o| o.path.starts_with(&level))
}

/// The mail line of the mail `f`: its own header facts, never the account's addresses.
pub(super) fn mail_line(f: &MailFacts) -> MailLine {
    let max = mimeparts::Caps::default().max_list_items;
    let mut to: Vec<String> = Vec::new();
    for address in addresses(f.to.iter().chain(&f.cc)) {
        if to.len() >= max {
            break;
        }
        if !to.contains(&address) {
            to.push(address);
        }
    }
    let mut attachments: Vec<LineAttachment> = Vec::new();
    for a in f.attachments.iter().filter(|a| !a.key.is_empty()) {
        match attachments.iter_mut().find(|l| l.key == a.key) {
            // The same bytes again: the first name in mail order names them.
            Some(line) => {
                if line.name.is_none() {
                    line.name.clone_from(&a.name);
                }
            }
            None => attachments.push(LineAttachment {
                key: a.key.clone(),
                name: a.name.clone(),
                mime: a.mime.clone(),
            }),
        }
    }
    let keys = |refs: &[rezzer_model::MailRef]| -> Vec<String> {
        refs.iter()
            .filter(|r| !r.key.is_empty())
            .map(|r| r.key.clone())
            .collect()
    };
    MailLine {
        key: f.key.clone(),
        same_as: None,
        group: None,
        thread: Some(f.thread.clone()).filter(|t| !t.is_empty()),
        from: addresses(f.from.iter()).take(max).collect(),
        to,
        date: f.date.clone(),
        utc_seconds: f.date.as_deref().and_then(mimeparts::rfc3339_utc_seconds),
        in_sent: false,
        account: f.account.clone(),
        direction: f.direction.clone(),
        replies_to: keys(&f.in_reply_to).into_iter().next(),
        attachments,
        forwards: keys(&f.forwards),
        parts: Vec::new(),
        forward_keys: Vec::new(),
    }
}

/// The addresses of `list`, lowercased, without display names; items that hold no address
/// are left out.
fn addresses<'a>(list: impl Iterator<Item = &'a MailAddress>) -> impl Iterator<Item = String> {
    list.filter_map(|a| a.address.as_ref())
        .map(|a| a.to_lowercase())
}

/// The files of `written` that this mail's read made new and that are its own: the mail's
/// document `mail/<key>.md`, its JSON and the files of its bundle (`<stem>.parts/`,
/// `<stem>.assets/`). Only these can be removed again when the read is not journalled, and
/// only when no line names them (the calling thread checks, see `Done::Unclaimed`): an
/// attachment or a forward is shared, and even the mail's own document may be a forward
/// another mail's line names. The others are left and recorded (see [`left_created`]).
fn own_created(key: Option<&str>, written: &[WrittenFile]) -> Vec<WrittenFile> {
    let Some(key) = key else {
        return Vec::new();
    };
    written
        .iter()
        .filter(|w| w.written == Written::Created && is_own(key, &w.path))
        .cloned()
        .collect()
}

/// The files of `written` that this mail's read made new and that are not its own (see
/// [`own_created`]): attachments and forwards, which may be shared. When the read is not
/// journalled they stay, and the run records them for the removal step.
fn left_created(key: Option<&str>, written: &[WrittenFile]) -> Vec<WrittenFile> {
    written
        .iter()
        .filter(|w| w.written == Written::Created && !key.is_some_and(|k| is_own(k, &w.path)))
        .cloned()
        .collect()
}

/// Whether the root-relative `path` is the document of the mail `key` or a file of its bundle.
fn is_own(key: &str, path: &str) -> bool {
    let stem = folder_stem(key);
    let bundles = [parts_folder(&stem), format!("{stem}.assets")];
    match path.split('/').collect::<Vec<_>>().as_slice() {
        [dir, name] => {
            *dir == MAIL_DIR && (*name == format!("{key}.md") || *name == format!("{key}.json"))
        }
        [dir, bundle, _] => *dir == MAIL_DIR && bundles.iter().any(|b| b == bundle),
        _ => false,
    }
}

/// The mail's own files on disk under `root` (see [`own_created`]), as files made by a read
/// that stopped before it said what it wrote.
fn own_on_disk(root: &Folder, key: &str) -> Vec<WrittenFile> {
    let Ok(mail) = root.sub(MAIL_DIR, false) else {
        return Vec::new();
    };
    let made = |path: String| WrittenFile {
        path,
        sha256: String::new(),
        size: 0,
        written: Written::Created,
    };
    let mut found = Vec::new();
    for name in [format!("{key}.md"), format!("{key}.json")] {
        if let Ok(Some(EntryKind::File)) = mail.kind(OsStr::new(&name)) {
            found.push(made(format!("{MAIL_DIR}/{name}")));
        }
    }
    let stem = folder_stem(key);
    for bundle in [parts_folder(&stem), format!("{stem}.assets")] {
        let Ok(folder) = mail.sub(&bundle, false) else {
            continue;
        };
        for (name, kind) in folder.entries().unwrap_or_default() {
            if let (EntryKind::File, Some(name)) = (kind, name.to_str()) {
                found.push(made(format!("{MAIL_DIR}/{bundle}/{name}")));
            }
        }
    }
    found
}

impl Ctx<'_> {
    /// Reads the mail unit `item` (opened as `opened`, its line begun in `e`) into the mail
    /// layout under the output root and makes its files durable; the calling thread journals
    /// it. As for any unit: a write error stops the run, a held path is a not-read line, a cut
    /// read is read again on resume, a panic gives a failed line. Each of these removes only the
    /// mail's own new files ([`own_created`]).
    ///
    /// A mail file in a plain folder (`folder`, its mailbox path) reads with that folder and
    /// role `Unknown` (a plain folder's name is no layout); an `.emlx` there is framed by its
    /// count line as a mailbox's is, and one whose count line asks for more than the file holds
    /// is read from the bytes after it with a Damaged loss.
    pub(super) fn mail_unit<'w>(
        &self,
        item: &'w UnitItem,
        mut e: Entry,
        opened: &Opened,
        folder: Option<&MailboxPath>,
        parts_only: bool,
    ) -> Done<'w> {
        let source = opened.source();
        let p = self.pipeline;
        e.sha256 = Some(source.sha256.clone());
        // A mailbox's message reads with its mailbox: its format, name and role.
        let mailbox = item.mail.as_deref();
        let mut format = match mailbox {
            Some(m) => m.source_format,
            None if source.format == FormatId::Emlx => SourceFormat::Emlx,
            None => SourceFormat::Eml,
        };
        // A mailbox's message is one message by its place, whatever its bytes detect as (one
        // that starts with a `From ` line detects as an mbox): its line says what reads it.
        let detected = match (mailbox, format) {
            (Some(_), SourceFormat::Emlx) => FormatId::Emlx,
            (Some(_), _) => FormatId::Eml,
            (None, _) => source.format,
        };
        e.format = Some(detected);
        e.reader = reader_of(p.registry(), detected);
        let mut notes: Vec<Loss> = Vec::new();
        let mut bytes = source.bytes();
        let framed;
        let single;
        // A loose file that starts with a `From ` line and holds one message: the message as
        // its split gives it (see `single_message`), as when the walk split it.
        if mailbox.is_some()
            && source.format == FormatId::Mbox
            && matches!(item.at, At::File { .. })
        {
            let limits = &p.config().limits;
            match crate::walk::single_message(bytes, limits) {
                Some((message, sha)) => {
                    e.sha256 = Some(sha);
                    single = message;
                    bytes = &single;
                }
                None => return Done::NotRead(item, changed("it no longer holds one message")),
            }
        }
        // A count line of 0, or one that asks for more than the file holds, frames nothing:
        // the message is read from the bytes after it (below). Looked at for an `.emlx` only.
        let count_fits = format == SourceFormat::Emlx
            && mailstore::emlx_count_line(bytes)
                .is_none_or(|(count, start)| count != 0 && count <= (bytes.len() - start) as u64);
        if count_fits && let Some((frame, sha, note)) = frame_emlx(bytes, &source.name) {
            // The walk's stamp is the hash of the message it saw: another message now is a file
            // that changed while Rezzer was reading.
            let walked = stamp_base(&item.stamp)
                .strip_prefix("e:")
                .and_then(|s| s.split(':').next());
            if walked.is_some_and(|w| w != sha) {
                return Done::NotRead(item, changed("the message changed"));
            }
            e.sha256 = Some(sha);
            notes.extend(note);
            framed = frame;
            bytes = &framed;
        } else if format == SourceFormat::Emlx
            && !count_fits
            && let Some((count, start)) = mailstore::emlx_count_line(bytes)
        {
            // A count line of 0 or one that asks for more than the file holds: the message is
            // read from what is there, as a plain message, and the document says why.
            notes.push(Loss {
                location: "document".to_string(),
                what: format!(
                    "count line says {count} bytes, the file has {}; the message is read from \
                     the bytes that are there",
                    bytes.len() - start
                ),
                why: LossReason::Damaged,
                severity: Severity::Warning,
            });
            bytes = &bytes[start..];
            format = SourceFormat::Eml;
        }
        // What the walk found about the message (an mbox line), for its document.
        for note in mailbox.map_or(&[][..], |m| m.notes.as_slice()) {
            notes.push(Loss {
                location: "document".to_string(),
                what: note.clone(),
                why: LossReason::Uncertain,
                severity: Severity::Info,
            });
        }
        let key = message_key(bytes, &source.name, format).map(|k| k.key);
        let main_existed = key.as_ref().is_some_and(|k| {
            self.out_root
                .sub(MAIL_DIR, false)
                .ok()
                .and_then(|f| f.kind(OsStr::new(&format!("{k}.md"))).ok().flatten())
                .is_some()
        });
        let reads = reads_for(p);
        // The account's addresses of the copy choice (the setting and the Sent mailboxes).
        let addresses = self
            .mail_accounts
            .get()
            .cloned()
            .unwrap_or_else(|| p.account_addresses(&self.request));
        // The user's own list (flag, config): with it nothing is learned from Sent mailboxes.
        let given = !p.account_addresses(&self.request).is_empty();
        let mut ctx = MessageContext::alone(format);
        if let Some(m) = mailbox {
            // The folders of every copy (the copy choice), else this copy's own.
            if !m.folders.is_empty() {
                ctx.folders.clone_from(&m.folders);
            } else if !m.folder.0.is_empty() {
                ctx.folders = vec![m.folder.clone()];
            }
            if !m.folder.0.is_empty() {
                ctx.mailbox = Some(m.folder.clone());
            }
            ctx.role = m.role;
            // The labels of every copy (the copy choice), else this copy's own; the read adds
            // the labels of the bytes it reads.
            ctx.labels = if m.copy_labels.is_empty() {
                m.labels.clone()
            } else {
                m.copy_labels.clone()
            };
            ctx.takeout = m.takeout;
            ctx.account.clone_from(&m.account);
            ctx.copies.clone_from(&m.copies);
            ctx.known_direction.clone_from(&m.known_direction);
            ctx.sent_copy = m.sent_copy;
            ctx.accounts_given = given;
        } else if let Some(path) = folder {
            // A plain folder is no known layout: its name gives the folder, never a direction.
            if !path.0.is_empty() {
                ctx.folders = vec![path.clone()];
            }
            ctx.role = MailboxRole::Unknown;
        }
        let parts = self.partial_files(item, &source.name);
        ctx.partial = parts.as_ref().map(|f| f as &(dyn PartialFiles + Sync));
        ctx.notes = notes;
        ctx.reads = &reads;
        ctx.account_addresses = &addresses;
        let out = MailOut {
            root: &self.out_root,
            tmp: Some(&self.tmp),
            include_hidden: self.opts.include_hidden,
        };
        let after = self.opts.hooks.after_run_into.clone();
        let mut slot: Option<MailDone> = None;
        // The mail alone: its derived parts are spilled and read once by the run's derived
        // phase, after every mail of the run.
        // A read for the parts alone (a donor, see `Run::donors`) writes nothing.
        let guarded = catch_unwind(AssertUnwindSafe(|| {
            slot = Some(read_mail(
                p,
                &source.name,
                bytes.to_vec(),
                &ctx,
                &self.request,
                (!parts_only).then_some(&out),
            ));
            if let (Some(hook), false) = (&after, parts_only) {
                hook(&item.address);
            }
        }));
        let key = key.as_deref();
        if parts_only {
            let Ok(()) = guarded else {
                return Done::Parts(Vec::new());
            };
            let Some(done) = slot else {
                return Done::Parts(Vec::new());
            };
            let holder = parts.as_ref().map(|_| String::new());
            let mut claims = Vec::new();
            for d in done.derived {
                if d.kind == DerivedKind::Forward && self.is_mail_key(&d.key) {
                    continue;
                }
                if let Err(error) = self.spill(&d) {
                    return self.stop(error);
                }
                let partial = forward_prefix(holder.as_deref(), &d)
                    .and_then(|prefix| self.partial_at(item, &source.name, prefix));
                claims.push(Claim::of(d, partial, done.facts.as_ref(), &item.address));
            }
            return Done::Parts(claims);
        }
        let done = match (guarded, slot) {
            (Ok(()), Some(done)) => done,
            (_, slot) => {
                // The read stopped with a panic: its own new files go, the line says why.
                let (made, left) = match &slot {
                    Some(done) => {
                        let written = under(MAIL_DIR, &done.result.written);
                        (own_created(key, &written), left_created(key, &written))
                    }
                    None if !main_existed => (
                        key.map_or_else(Vec::new, |k| own_on_disk(&self.out_root, k)),
                        Vec::new(),
                    ),
                    None => (Vec::new(), Vec::new()),
                };
                let address = item.address.clone();
                let then = failed(e, "the read stopped with an internal error".to_string());
                return unclaimed(address, made, left, then);
            }
        };
        let result = &done.result;
        let mut written = under(MAIL_DIR, &result.written);
        if let Some(hook) = &self.opts.hooks.mail_written {
            hook(&item.address, self.out_root.path(), &mut written);
        }
        // Read right when the read ended: a unit that finished before a cancel is kept.
        let cut = self.request.cancel.is_cancelled();
        let own = own_created(key, &written);
        let left = left_created(key, &written);
        let address = item.address.clone();
        if let Some(error) = &result.write_error {
            return unclaimed(address, own, left, self.stop(error.clone()));
        }
        // As a mail file alone: a document whose path is held writes none of its parts.
        if result.main_file.is_none() && result.held {
            let why = result
                .message
                .clone()
                .unwrap_or_else(|| "a path it writes is held".to_string());
            let why = format!(
                "{MAIL_DIR}/{}.md is not written: {why}; none of its parts are written",
                key.unwrap_or_default()
            );
            return unclaimed(address, own, left, Done::NotRead(item, why));
        }
        if cut {
            return unclaimed(address, own, left, Done::Cut);
        }
        let pairs: Vec<(String, String, Option<u64>)> = written
            .iter()
            .map(|w| (w.path.clone(), w.sha256.clone(), super::known_size(w)))
            .collect();
        let (mut outputs, refused) = unit_outputs(&item.parent, true, &pairs);
        // What the mail's own document adds to its line; the derived parts add theirs when the
        // derived phase read them (see [`finish_line`]).
        let own_doc = OwnDoc {
            losses: result
                .document
                .as_ref()
                .map_or(0, |d| d.losses.len() as u64),
            completeness: result.completeness,
            messages: result.message.iter().cloned().collect(),
            refused: !refused.is_empty(),
        };
        let (losses, mut completeness, message) = own_doc.finish(&[], &[]);
        if !refused.is_empty() {
            completeness = Completeness::Failed;
            e.why = Some(format!(
                "an output path of the mail {} is not inside {MAIL_DIR}/ or {ATTACHMENT_DIR}/",
                item.address
            ));
        }
        // A refused file is in no line: it goes again (never a path outside the root).
        let refused_files: Vec<WrittenFile> = written
            .iter()
            .filter(|w| w.written == Written::Created && refused.contains(&w.path))
            .cloned()
            .collect();
        let facts = done.facts.as_ref();
        // The mail's own document first, so it is the line's main output.
        if let Some(f) = facts {
            let main = format!("{MAIL_DIR}/{}.md", f.key);
            if let Some(at) = outputs.iter().position(|o| o.path == main) {
                let main = outputs.remove(at);
                outputs.insert(0, main);
            }
        }
        let folders = folders_of(outputs.iter().map(|o| o.path.as_str()));
        if let Err(error) = self.sync_unit(&self.out_root, &folders) {
            let mut made = own;
            made.extend(refused_files);
            return unclaimed(address, made, left, self.stop(error));
        }
        self.event(|| format!("synced {}", item.address));
        if let Some(document) = &result.document {
            e.title = document.properties.title.clone();
            e.date = rezzer_render::source_date(document).map(|(d, _)| d.to_string());
        }
        e.mail = facts.map(mail_line);
        if let (Some(line), Some(m)) = (e.mail.as_mut(), mailbox) {
            line.group.clone_from(&m.group);
            line.in_sent = m.role == MailboxRole::Sent;
        }
        e.losses = losses;
        if completeness == Completeness::Failed && e.why.is_none() {
            e.why = message;
        }
        e.time_cut = result.time_cut;
        e.outputs = outputs;
        e.completeness = Some(completeness_name(completeness).to_string());
        // The derived parts: spilled once each, claimed when the calling thread takes this
        // read (a forward whose mail is a unit of this run is that unit's).
        let holder = parts.as_ref().map(|_| String::new());
        let mut claims = Vec::new();
        let mut skipped = BTreeSet::new();
        for d in done.derived {
            if d.kind == DerivedKind::Forward && self.is_mail_key(&d.key) {
                skipped.insert(d.key);
                continue;
            }
            if let Err(error) = self.spill(&d) {
                return unclaimed(address, own, left, self.stop(error));
            }
            let partial = forward_prefix(holder.as_deref(), &d)
                .and_then(|prefix| self.partial_at(item, &source.name, prefix));
            claims.push(Claim::of(d, partial, facts, &item.address));
        }
        // The forwards that are units of the run, for a later run that sees such a unit go.
        if let Some(line) = e.mail.as_mut() {
            line.forward_keys = skipped.iter().cloned().collect();
        }
        let read = Done::Read(Box::new(ReadUnit {
            entry: e,
            completeness,
            out: None,
            at_root: true,
            created: own,
            mail: Some(Box::new(MailRead {
                keys: claims.iter().map(Claim::id).collect(),
                claims,
                skipped: skipped.into_iter().collect(),
                own: own_doc,
            })),
        }));
        // The line names every other file the read made: nothing is left.
        if refused_files.is_empty() {
            read
        } else {
            unclaimed(address, refused_files, Vec::new(), read)
        }
    }
}

impl Ctx<'_> {
    /// The files of the partial `.emlx` `item` of an Apple mailbox (named `name`): the
    /// `Attachments/<stem>/` folder next to its `Messages/`, opened through the source folder
    /// handles, never through a link. `None` for any other unit, and when the folder that
    /// holds `Messages/` cannot be opened (the read then names each part it lacks).
    fn partial_files(&self, item: &UnitItem, name: &str) -> Option<AttachmentFiles> {
        let mail = item.mail.as_deref()?;
        if mail.source_format != SourceFormat::Emlx {
            return None;
        }
        let stem = partial_stem(name)?;
        let At::MailFile { dirs, .. } = &item.at else {
            return None;
        };
        let parent = &dirs[..dirs.len().checked_sub(1)?];
        let base = match self.source_dir(parent).ok()? {
            Some(folder) => folder,
            None => Folder::open(self.src_root.as_ref()?.path()).ok()??,
        };
        Some(AttachmentFiles::new(base, stem))
    }
}

/// The members of one mail key in a run: walked units (their indexes) and the lines of
/// carried mailboxes (their addresses).
#[derive(Default)]
struct Members {
    walked: Vec<usize>,
    carried: Vec<String>,
    /// Unit lines kept under a level the run could not list (a damaged archive, an unreadable
    /// folder): members that cannot be read in this run.
    kept: Vec<String>,
}

/// A kept member's part of a group signature: marked, so the signature changes when its level
/// can be listed again and the member is walked.
fn kept_part(address: &str) -> String {
    format!("?{address}")
}

/// The signature of a group read from `primary` whose other members are `copies` (`kept`
/// among them marked, see [`kept_part`]); `None` for a mail with no copy elsewhere.
fn signature_of(copies: &[&str], kept: &[String], primary: &str) -> Option<String> {
    let mut parts: Vec<String> = copies
        .iter()
        .map(|a| {
            if kept.iter().any(|k| k == a) {
                kept_part(a)
            } else {
                (*a).to_string()
            }
        })
        .collect();
    parts.sort_unstable();
    parts.dedup();
    (!parts.is_empty()).then(|| group_signature(&parts, primary))
}

impl Run<'_> {
    /// Gives the loose mail files of the plain folders (`.eml`, `.emlx` and a one-message file
    /// with a `From ` line, by content) their mail items, so the copy choice groups them with
    /// every other copy of their mail. A file whose line stands with its stamp takes its key and
    /// From addresses from the line ([`MailItem::from_line`]): no header block is read; a new
    /// or changed file is detected and its header block read (counted, bounded).
    pub(super) fn key_loose(&mut self, walked: &mut Walked) {
        if self.plain_folders.is_empty() {
            return;
        }
        let registry = self.ctx.pipeline.registry();
        for i in 0..walked.units.len() {
            let u = &walked.units[i];
            let Some(path) = self.plain_folders.get(&u.parent) else {
                continue;
            };
            if !matches!(u.at, At::File { .. }) {
                continue;
            }
            if u.mail.is_some() {
                continue;
            }
            if let Some(e) = self.entries.get(&u.address)
                && e.kind == JournalKind::Unit
                && e.stamp == u.stamp
            {
                if let (Some(m), Some(f)) = (&e.mail, e.format)
                    && is_mail_unit(registry, f)
                {
                    let item = line_item(m, f, path, &u.source_rel);
                    walked.units[i].mail = Some(Box::new(item));
                }
                continue;
            }
            let path = path.clone();
            if let Some(item) = self.loose_item_of(&walked.units[i], &path) {
                walked.units[i].mail = Some(Box::new(item));
            }
        }
    }

    /// Gives the mail members (`.eml`, `.emlx`) of the archive just listed (`open`) their mail
    /// item, so they join the copy choice as loose files do: a member whose line stands takes
    /// its key from the line (nothing is unpacked); any other is detected from its first bytes
    /// and, when it is a mail, unpacked (bounded as its read is) for its header (counted). A
    /// member has no mailbox: its folder is empty, so a member alone reads as it did before.
    pub(super) fn key_members(
        &self,
        units: &mut [UnitItem],
        open: &mut super::archive::Open,
        archive: &super::archive::Archive,
        walk_opts: &crate::walk::WalkOptions,
    ) {
        if walk_opts.mail_as_files {
            return;
        }
        let registry = self.ctx.pipeline.registry();
        let none = MailboxPath(Vec::new());
        for u in units.iter_mut() {
            let At::Member { index, .. } = u.at else {
                continue;
            };
            if let Some(e) = self.entries.get(&u.address)
                && e.kind == JournalKind::Unit
                && e.stamp == u.stamp
            {
                if let (Some(m), Some(f)) = (&e.mail, e.format)
                    && is_mail_unit(registry, f)
                {
                    u.mail = Some(Box::new(line_item(m, f, &none, &u.source_rel)));
                }
                continue;
            }
            // A member whose read was settled as not read (a limit, a damaged member) stays so
            // while it and the settings do not change: no mail of the copy choice.
            if let Some(e) = self.entries.get(&u.address)
                && e.kind == JournalKind::NotRead
                && e.settled
                && e.stamp == u.stamp
                && e.settings == self.ctx.settings
            {
                continue;
            }
            if !self.member_head_is_mail(open, index, &u.leaf) {
                continue;
            }
            if let Some(item) = self.member_item(open, archive, u) {
                u.mail = Some(Box::new(item));
            }
        }
    }

    /// Whether the member `index` (named `name`) detects as a mail from its first bytes: a
    /// small head first, where a magic number says what a binary format is; a text format is
    /// told from the detector's whole text window ([`rezzer_detect::SNIFF_BYTES`]), so the
    /// head gives the detection the whole member gives. The small head's size only moves cost,
    /// never the result: a `Certain` detection comes from a magic number at the start.
    fn member_head_is_mail(
        &self,
        open: &mut super::archive::Open,
        index: usize,
        name: &str,
    ) -> bool {
        /// Bytes of the small head: every magic number the detector checks lies in them.
        const SMALL_HEAD: usize = 4096;
        let ctx = self.ctx;
        let registry = ctx.pipeline.registry();
        let Some(size) = open.entries().get(index).map(|e| e.size) else {
            return false;
        };
        let caps = zipguard::Caps {
            max_entry_bytes: size,
            max_ratio: u64::from(ctx.pipeline.config().limits.max_ratio),
            remaining_total: u64::MAX,
        };
        for room in [SMALL_HEAD, rezzer_detect::SNIFF_BYTES + 1] {
            let mut head = Prefix {
                buf: Vec::new(),
                room,
            };
            crate::walk::count_member_unpack();
            let _ = open.copy_to(index, &mut head, caps);
            let (format, detection) = ctx.pipeline.detect_bytes(name, &head.buf);
            if is_mail_unit(registry, format) {
                return true;
            }
            let whole = (head.buf.len() as u64) >= size;
            if whole || detection.confidence == rezzer_model::Confidence::Certain {
                return false;
            }
        }
        false
    }

    /// The mail item of the member `u` of `archive` (open as `open`), from its unpacked bytes
    /// as its read detects them. `None` when it is no mail or cannot be unpacked.
    fn member_item(
        &self,
        open: &mut super::archive::Open,
        archive: &super::archive::Archive,
        u: &UnitItem,
    ) -> Option<MailItem> {
        let limits = &self.ctx.pipeline.config().limits;
        let mut item = self.with_member(open, archive, u, |bytes, name, format| {
            crate::walk::loose_item_bytes(bytes, name, format, &MailboxPath(Vec::new()), limits)
                .ok()
        })?;
        item.place.clone_from(&u.source_rel);
        Some(item)
    }

    /// [`Run::member_item`] after the walk, its archives opened again.
    fn member_item_again(&self, u: &UnitItem) -> Option<MailItem> {
        let limits = &self.ctx.pipeline.config().limits;
        let mut item = self.with_member_again(u, |bytes, name, format| {
            crate::walk::loose_item_bytes(bytes, name, format, &MailboxPath(Vec::new()), limits)
                .ok()
        })?;
        item.place.clone_from(&u.source_rel);
        Some(item)
    }

    /// The SHA-256 of the message of the member `u`, as its read's line has it (counted).
    fn hash_member(&self, u: &UnitItem) -> Option<String> {
        self.with_member_again(u, |bytes, _, format| {
            crate::walk::count_hashed();
            crate::walk::loose_hash_bytes(bytes, format).ok()
        })
    }

    /// Unpacks the member `u` of `archive` as its read does (the same limits, the same stamp
    /// check) and gives `f` its bytes, name and mail format; `None` when it is no mail.
    fn with_member<T>(
        &self,
        open: &mut super::archive::Open,
        archive: &super::archive::Archive,
        u: &UnitItem,
        f: impl FnOnce(&[u8], &str, SourceFormat) -> Option<T>,
    ) -> Option<T> {
        let At::Member { index, .. } = u.at else {
            return None;
        };
        let ctx = self.ctx;
        let limits = &ctx.pipeline.config().limits;
        crate::walk::count_member_unpack();
        let (mut member, _) = super::archive::unpack(
            open,
            index,
            &u.stamp,
            &u.leaf,
            archive,
            (limits.max_file_bytes, u64::from(limits.max_ratio)),
            ctx.cut,
            &ctx.tmp,
            None,
            ctx.request.password.is_some(),
        )
        .ok()?;
        let name = member.name.clone();
        let opened = ctx.open_member(&mut member).ok()?;
        let source = opened.source();
        if !is_mail_unit(ctx.pipeline.registry(), source.format) {
            return None;
        }
        let format = if source.format == FormatId::Emlx {
            SourceFormat::Emlx
        } else {
            SourceFormat::Eml
        };
        f(source.bytes(), &name, format)
    }

    /// [`Run::with_member`] after the walk: the archives from the outermost one down to the
    /// member's are opened again, as a worker opens them.
    fn with_member_again<T>(
        &self,
        u: &UnitItem,
        f: impl FnOnce(&[u8], &str, SourceFormat) -> Option<T>,
    ) -> Option<T> {
        use super::archive::{Archive, Origin};
        let ctx = self.ctx;
        let At::Member {
            archive: number, ..
        } = u.at
        else {
            return None;
        };
        let mut chain = vec![number];
        while let Some(Archive {
            from: Origin::Nested { parent, .. },
            ..
        }) = self.archives.get(*chain.last()?)
        {
            chain.push(*parent);
        }
        chain.reverse();
        let mut opens: Vec<super::archive::Open> = Vec::new();
        for n in chain {
            let archive = self.archives.get(n)?;
            let opened = match opens.last_mut() {
                None => ctx.open_archive(archive),
                Some(parent) => ctx.open_nested(parent, archive, None),
            };
            opens.push(opened.ok()?);
        }
        let archive = self.archives.get(number)?;
        self.with_member(opens.last_mut()?, archive, u, f)
    }

    /// The mail item of the loose mail file `u` of a plain folder with the mailbox path `path`,
    /// read from the file: its header block (counted), or for a file that starts with a `From `
    /// line and holds one message, the split of it. `None` when it is no mail.
    fn loose_item_of(&self, u: &UnitItem, path: &MailboxPath) -> Option<MailItem> {
        let ctx = self.ctx;
        let file = self.open_loose(u)?;
        let name = match &u.at {
            At::File { name, .. } => name.to_string_lossy().into_owned(),
            _ => u.leaf.clone(),
        };
        let (format, _) = ctx.pipeline.detect_file(&file, &name).ok()?;
        let limits = &ctx.pipeline.config().limits;
        let mut item = if format == FormatId::Mbox {
            use crate::walk::ContainerReader;
            let mut w = crate::walk::MboxReader::new(&file, u.source_rel.clone(), path.clone())
                .walk(&u.address, limits, &crate::walk::WalkOptions::default())
                .ok()?;
            if w.units.len() != 1 {
                return None;
            }
            let mut item = *w.units.remove(0).mail?;
            // A plain folder is no layout, and a loose file no Takeout mbox: no labels.
            item.role = MailboxRole::Unknown;
            item.labels.clear();
            item.takeout = false;
            item.source_format = SourceFormat::Eml;
            item.account = None;
            item
        } else {
            if !is_mail_unit(ctx.pipeline.registry(), format) {
                return None;
            }
            let sf = if format == FormatId::Emlx {
                SourceFormat::Emlx
            } else {
                SourceFormat::Eml
            };
            crate::walk::loose_item(&file, &name, sf, path, limits).ok()?
        };
        item.place.clone_from(&u.source_rel);
        Some(item)
    }

    /// The file of the loose unit `u`, opened from the source folder handles.
    fn open_loose(&self, u: &UnitItem) -> Option<std::fs::File> {
        let ctx = self.ctx;
        let At::File { dirs, name } = &u.at else {
            return None;
        };
        let dir = ctx.source_dir(dirs).ok()?;
        let folder = dir.as_ref().or(ctx.src_root.as_ref())?;
        folder.open_file(name).ok().flatten()
    }

    /// The SHA-256 of the message of the copy at `at` (`format` its source format), as its
    /// read's line has it: a Maildir file whole, a loose file's message (an `.emlx`'s counted
    /// message, a one-message file with a `From ` line as its split gives it).
    fn hash_copy(&self, at: &At, format: SourceFormat) -> Option<String> {
        let ctx = self.ctx;
        let (At::File { dirs, name } | At::MailFile { dirs, name }) = at else {
            return None;
        };
        let dir = ctx.source_dir(dirs).ok()?;
        let folder = dir.as_ref().or(ctx.src_root.as_ref())?;
        let file = folder.open_file(name).ok().flatten()?;
        crate::walk::count_hashed();
        if matches!(at, At::MailFile { .. }) {
            return crate::walk::hash_file(&file).ok();
        }
        if format != SourceFormat::Emlx && super::starts_like_mbox(&file).unwrap_or(false) {
            let max = ctx.pipeline.config().limits.max_file_bytes;
            let mut bytes = Vec::new();
            use std::io::{Read, Seek, SeekFrom};
            let mut reader = &file;
            reader.seek(SeekFrom::Start(0)).ok()?;
            reader
                .take(max.saturating_add(1))
                .read_to_end(&mut bytes)
                .ok()?;
            return crate::walk::single_message(&bytes, &ctx.pipeline.config().limits)
                .map(|(_, sha)| sha);
        }
        crate::walk::loose_hash(&file, format).ok()
    }

    /// The copy choice of the run, after the walk and before anything is journalled
    /// (`plan_mail`): groups every mail unit by key with the lines of carried mailboxes. A
    /// group whose lines all stand as they are (the same copies, stamps and signature) is left
    /// as it is: nothing is read, hashed or journalled for it. Any other group is chosen again:
    /// a carried mailbox with a copy in it is walked after all, loose copies known from their
    /// lines get their header blocks read, the copies without a hash are hashed (counted, only
    /// groups of two or more); its primary is read (with every folder of the group, the count
    /// of copies and the direction its old line fixed while the settings stay), every other
    /// copy gets a line that names it (`same_as`). The old read copy becomes a copy line only
    /// when the new read wrote the document ([`Run::demote`]).
    pub(super) fn plan_copies(
        &mut self,
        walked: &mut Walked,
        carried: &mut Carried,
        walk_opts: &crate::walk::WalkOptions,
    ) -> CopyPlan {
        let ctx = self.ctx;
        let mut plan = CopyPlan::default();
        let boxes: BTreeMap<String, crate::walk::CarriedBox> =
            std::mem::take(&mut walked.carried_boxes)
                .into_iter()
                .map(|b| (b.address.clone(), b))
                .collect();
        self.carried_boxes.clone_from(&boxes);
        self.align(walked);
        // At most twice: a carried mailbox walked after all gives lines that stand, so the
        // second pass finds nothing more to walk.
        for _ in 0..2 {
            let groups = self.mail_groups(walked, carried, &boxes);
            let mut walk: BTreeSet<String> = BTreeSet::new();
            for (key, m) in &groups {
                if !m.carried.is_empty() && !self.group_stands(key, m, walked) {
                    for address in &m.carried {
                        if let Some(e) = self.entries.get(address) {
                            walk.insert(e.parent.clone());
                        }
                    }
                }
            }
            if walk.is_empty() {
                break;
            }
            for level in walk {
                self.walk_again(&level, &boxes, walked, carried, walk_opts);
                if walked.cancelled {
                    return plan;
                }
            }
            self.align(walked);
        }
        let groups = self.mail_groups(walked, carried, &boxes);
        // The addresses of the Sent copies the old lines name, by key.
        let mut old_sent: HashMap<&str, BTreeSet<String>> = HashMap::new();
        for e in self.entries.values() {
            if let Some(l) = e.mail.as_ref()
                && e.kind == JournalKind::Unit
                && l.in_sent
            {
                old_sent
                    .entry(l.key.as_str())
                    .or_default()
                    .insert(e.address.clone());
            }
        }
        let standing: HashSet<String> = groups
            .iter()
            .filter(|(key, m)| self.group_stands(key, m, walked))
            .map(|(key, _)| key.clone())
            .collect();
        // The copies whose bytes could not be read to hash them, by key: the read copy's
        // document names them, so `mail_copies_differ` has no silent gap.
        let mut unhashed: HashMap<String, Vec<String>> = HashMap::new();
        // Complete and hash the copies of the groups chosen again.
        for (key, m) in &groups {
            if standing.contains(key) {
                continue;
            }
            let count: usize = m
                .walked
                .iter()
                .map(|i| 1 + walked.units[*i].mail.as_ref().map_or(0, |x| x.others.len()))
                .sum();
            if count < 2 {
                continue;
            }
            for i in &m.walked {
                let u = &walked.units[*i];
                if u.mail.as_ref().is_some_and(|x| x.from_line) {
                    let item = if matches!(u.at, At::Member { .. }) {
                        self.member_item_again(u)
                    } else {
                        self.plain_folders
                            .get(&u.parent)
                            .and_then(|path| self.loose_item_of(u, path))
                    };
                    if let Some(item) = item
                        && item.key == *key
                    {
                        walked.units[*i].mail = Some(Box::new(item));
                    }
                }
                let u = &walked.units[*i];
                let Some(mail) = u.mail.as_deref() else {
                    continue;
                };
                let own = mail
                    .sha256
                    .is_none()
                    .then(|| {
                        if matches!(u.at, At::Member { .. }) {
                            self.hash_member(u)
                        } else {
                            self.hash_copy(&u.at, mail.source_format)
                        }
                    })
                    .flatten();
                let others: Vec<Option<String>> = mail
                    .others
                    .iter()
                    .map(|c| {
                        if c.item.sha256.is_none() {
                            self.hash_copy(&c.at, c.item.source_format)
                        } else {
                            None
                        }
                    })
                    .collect();
                let source = walked.units[*i].source_rel.clone();
                let mail = walked.units[*i].mail.as_deref_mut().expect("a mail unit");
                if own.is_some() {
                    mail.sha256 = own;
                } else if mail.sha256.is_none() {
                    unhashed.entry(key.clone()).or_default().push(source);
                }
                for (c, sha) in mail.others.iter_mut().zip(others) {
                    if sha.is_some() {
                        c.item.sha256 = sha;
                    } else if c.item.sha256.is_none() {
                        unhashed
                            .entry(key.clone())
                            .or_default()
                            .push(c.source_rel.clone());
                    }
                }
            }
        }
        // The account's addresses: the setting, the Sent copies of carried lines, and (in
        // `plan_mail`) every Sent copy of the walk.
        let mut setting = ctx.pipeline.account_addresses(&ctx.request);
        // The addresses the user gave (`--account-address`, the config), lowercased: with
        // them, only a Sent copy from one of them makes its mail sent (re-review ruling N-1).
        let given = setting.clone();
        // With the user's own addresses nothing is learned from Sent mailboxes: a Sent copy
        // from another address is then a mail of someone else, not the account's.
        let learn = given.is_empty();
        for k in &carried.keys {
            if let Some(m) = self.entries.get(k).and_then(|e| e.mail.as_ref())
                && m.in_sent
                && learn
            {
                setting.extend(m.from.iter().cloned());
            }
        }
        let chosen = plan_mail(&walked.units, &setting, learn);
        let _ = ctx.mail_accounts.set(chosen.account_addresses.clone());
        let at: HashMap<String, usize> = walked
            .units
            .iter()
            .enumerate()
            .map(|(i, u)| (u.address.clone(), i))
            .collect();
        let mut carried_set: Option<HashSet<String>> = None;
        for (key, m) in &groups {
            if standing.contains(key) {
                // Nothing changes: the copies stay copies, the read copy stays unchanged.
                if let Some(primary) = self.standing_primary(key, m, walked) {
                    for i in &m.walked {
                        if walked.units[*i].address != primary {
                            plan.skip.insert(walked.units[*i].address.clone());
                        }
                    }
                }
                continue;
            }
            let (Some(primary), Some(group)) = (chosen.primaries.get(key), chosen.copies.get(key))
            else {
                continue;
            };
            let Some(&pi) = at.get(primary) else {
                continue;
            };
            choose_member(
                &mut walked.units[pi],
                chosen.members.get(key).copied().unwrap_or(0),
            );
            // The direction an earlier read of this mail fixed, while the settings stay.
            let old = std::iter::once(primary)
                .chain(group.addresses.iter())
                .filter_map(|a| self.entries.get(a))
                .find(|e| {
                    e.kind == JournalKind::Unit
                        && e.mail
                            .as_ref()
                            .is_some_and(|l| l.key == *key && l.same_as.is_none())
                });
            // A Sent copy is evidence about this very mail: when the group's Sent copies are
            // not the ones the old lines name, the direction is computed again from the group
            // (the read a fresh run gives).
            let sent_now: BTreeSet<&str> = m
                .walked
                .iter()
                .map(|i| &walked.units[*i])
                .filter(|u| {
                    u.mail.as_deref().is_some_and(|x| {
                        x.role == MailboxRole::Sent
                            || x.others.iter().any(|c| c.item.role == MailboxRole::Sent)
                    })
                })
                .map(|u| u.address.as_str())
                .chain(
                    m.carried
                        .iter()
                        .filter(|a| {
                            self.entries
                                .get(*a)
                                .and_then(|e| e.mail.as_ref())
                                .is_some_and(|l| l.in_sent)
                        })
                        .map(String::as_str),
                )
                .collect();
            let sent_before = old_sent.get(key.as_str());
            let same_sent = sent_before.map_or(sent_now.is_empty(), |b| {
                b.iter().map(String::as_str).eq(sent_now.iter().copied())
            });
            // Whole-branch ruling I-1: a copy in Sent, walked or carried, makes the mail sent,
            // whichever copy is read. Ruling N-1: when the account's addresses are given, only
            // a Sent copy whose From is one of them does (a mail of someone else filed into
            // Sent stays as it is); without them any Sent copy does (Gmail's All Mail layout).
            let sent_copy = !sent_now.is_empty()
                && (given.is_empty() || {
                    let walked_froms = m
                        .walked
                        .iter()
                        .filter_map(|i| walked.units[*i].mail.as_deref())
                        .flat_map(|x| {
                            std::iter::once(x)
                                .chain(x.others.iter().map(|c| &c.item))
                                .filter(|c| c.role == MailboxRole::Sent)
                                .flat_map(|c| c.head_from.iter())
                        });
                    let carried_froms = m
                        .carried
                        .iter()
                        .filter_map(|a| self.entries.get(a).and_then(|e| e.mail.as_ref()))
                        .filter(|l| l.in_sent)
                        .flat_map(|l| l.from.iter());
                    walked_froms
                        .chain(carried_froms)
                        .any(|f| given.binary_search(&f.to_lowercase()).is_ok())
                });
            let known = old
                .filter(|e| e.settings == ctx.settings && same_sent)
                .and_then(|e| e.mail.as_ref())
                .map(|l| l.direction.clone());
            let mail = walked.units[pi].mail.as_deref_mut().expect("a mail unit");
            mail.copies = (group.count >= 2).then_some(MailCopies {
                count: group.count,
                differ: group.differ,
            });
            mail.folders.clone_from(&group.folders);
            mail.copy_labels.clone_from(&group.labels);
            let copy_addresses: Vec<&str> = group
                .addresses
                .iter()
                .map(String::as_str)
                .chain(m.kept.iter().map(String::as_str))
                .collect();
            mail.group = signature_of(&copy_addresses, &m.kept, primary);
            mail.known_direction = known;
            mail.sent_copy = sent_copy;
            for source in unhashed.get(key).into_iter().flatten() {
                mail.notes.push(format!(
                    "the copy {source} could not be read to compare its bytes: it counts as a \
                     copy, and whether the copies differ is judged by the others"
                ));
            }
            plan.reread.insert(primary.clone());
            // The read copy before is gone from the source (not walked, not carried): should
            // this read fail, the mail's document waits for it, named by its not-read line.
            if let Some(gone) = self
                .entries
                .get(primary)
                .and_then(|e| e.mail.as_ref())
                .and_then(|l| l.same_as.clone())
                .filter(|old| !at.contains_key(old.as_str()) && !m.kept.contains(old))
                .filter(|old| self.entries.get(old).is_some_and(|e| !e.outputs.is_empty()))
            {
                let carried_keys = carried_set
                    .get_or_insert_with(|| carried.keys.iter().cloned().collect::<HashSet<_>>());
                if !carried_keys.contains(&gone) {
                    self.inherit.insert(primary.clone(), gone);
                }
            }
            // A kept line names the copy read now: one that owns outputs hands them over when
            // that read writes the mail's document (as a copy line of the walk does); its level's
            // not-read line stays.
            for address in &m.kept {
                let Some(e) = self.entries.get(address) else {
                    continue;
                };
                let Some(line) = e.mail.as_ref() else {
                    continue;
                };
                if line.same_as.as_deref() == Some(primary.as_str()) && e.outputs.is_empty() {
                    continue;
                }
                let mut copy = e.clone();
                copy.outputs.clear();
                copy.pending.clear();
                copy.settings.clone_from(&ctx.settings);
                if let Some(l) = copy.mail.as_mut() {
                    l.same_as = Some(primary.clone());
                    l.group = None;
                }
                if e.outputs.is_empty() {
                    plan.now.push(copy);
                } else {
                    self.demote.entry(primary.clone()).or_default().push(copy);
                }
            }
            for address in &group.addresses {
                let Some(&ci) = at.get(address) else {
                    continue;
                };
                plan.skip.insert(address.clone());
                let line = self.copy_line(&walked.units[ci], primary);
                match self.entries.get(address) {
                    Some(e) if e == &line => {}
                    // A line that owns outputs: it becomes a copy line right before the line
                    // of the copy read in its place.
                    Some(e) if !e.outputs.is_empty() => {
                        self.demote.entry(primary.clone()).or_default().push(line);
                    }
                    _ => plan.now.push(line),
                }
            }
        }
        // A copy line of a carried mailbox counts nowhere, as a walked one.
        let copies = carried
            .keys
            .iter()
            .filter(|k| {
                self.entries.get(*k).is_some_and(|e| {
                    e.kind == JournalKind::Unit
                        && e.mail.as_ref().is_some_and(|m| m.same_as.is_some())
                })
            })
            .count() as u64;
        carried.units = carried.units.saturating_sub(copies);
        plan
    }

    /// Turns each unit that holds copies of its mailbox to the copy its line read (the line's
    /// stamp names it, with the same copies part), so a unit whose copies did not change keeps
    /// its stamp whichever copy the walk met first.
    fn align(&self, walked: &mut Walked) {
        for u in &mut walked.units {
            let Some(e) = self.entries.get(&u.address) else {
                continue;
            };
            let Some(mail) = u.mail.as_deref() else {
                continue;
            };
            if mail.others.is_empty() || stamp_base(&e.stamp) == stamp_base(&u.stamp) {
                continue;
            }
            let part = &u.stamp[stamp_base(&u.stamp).len()..];
            if !e.stamp.ends_with(part) {
                continue;
            }
            let base = stamp_base(&e.stamp);
            if let Some(n) = mail.others.iter().position(|c| c.stamp == base) {
                choose_member(u, n + 1);
            }
        }
    }

    /// The mail units of the walk and the mail lines of carried mailboxes and mbox files, by
    /// key.
    fn mail_groups(
        &self,
        walked: &Walked,
        carried: &Carried,
        boxes: &BTreeMap<String, crate::walk::CarriedBox>,
    ) -> BTreeMap<String, Members> {
        let mut groups: BTreeMap<String, Members> = BTreeMap::new();
        for (i, u) in walked.units.iter().enumerate() {
            if let Some(m) = &u.mail {
                groups.entry(m.key.clone()).or_default().walked.push(i);
            }
        }
        for k in &carried.keys {
            let Some(e) = self.entries.get(k) else {
                continue;
            };
            let Some(m) = &e.mail else {
                continue;
            };
            if e.kind != JournalKind::Unit
                || !(boxes.contains_key(&e.parent)
                    || self.carried_mboxes.contains_key(&e.parent)
                    || self.carried_archive_of(k).is_some())
            {
                continue;
            }
            groups
                .entry(m.key.clone())
                .or_default()
                .carried
                .push(k.clone());
        }
        // The mail lines kept under levels the run could not list.
        let walked_at: HashSet<&str> = walked.units.iter().map(|u| u.address.as_str()).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for level in &walked.unknown_levels {
            for (k, e) in self
                .entries
                .range::<str, _>((
                    std::ops::Bound::Included(level.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .take_while(|(k, _)| k.starts_with(level.as_str()))
                .filter(|(k, _)| super::at_or_under(k, level))
            {
                let Some(m) = &e.mail else {
                    continue;
                };
                if e.kind != JournalKind::Unit
                    || walked_at.contains(k.as_str())
                    || !seen.insert(k.as_str())
                {
                    continue;
                }
                let g = groups.entry(m.key.clone()).or_default();
                if !g.carried.contains(k) {
                    g.kept.push(k.clone());
                }
            }
        }
        groups
    }

    /// The address of the read copy of the group `m` of `key` when every line of it stands:
    /// one line of the key without `same_as`, every other naming it, its signature over the
    /// members, and each walked member unchanged at its line.
    fn standing_primary(&self, key: &str, m: &Members, walked: &Walked) -> Option<String> {
        let ctx = self.ctx;
        let registry = ctx.pipeline.registry();
        let password = ctx.request.password.is_some();
        let addresses: Vec<&str> = m
            .walked
            .iter()
            .map(|i| walked.units[*i].address.as_str())
            .chain(m.carried.iter().map(String::as_str))
            .chain(m.kept.iter().map(String::as_str))
            .collect();
        let mut primary: Option<&str> = None;
        for a in &addresses {
            let e = self.entries.get(*a)?;
            let line = e.mail.as_ref()?;
            // A kept copy line (it names the read copy) owns no output and cannot be read in
            // this run: the settings of the run that wrote it change no value of the mail's
            // document, which the read copy's line holds. Its facts are the header facts of its
            // copy. So it stands with other settings too; else the readable copy would be read
            // again on every run while its level stays unreadable.
            let kept_copy = line.same_as.is_some() && m.kept.iter().any(|k| k == a);
            if e.kind != JournalKind::Unit
                || line.key != key
                || (e.settings != ctx.settings && !kept_copy)
            {
                return None;
            }
            if line.same_as.is_none() {
                if primary.is_some() {
                    return None;
                }
                primary = Some(a);
            }
        }
        let primary = primary?;
        // A kept line cannot be read in this run: it stands as the read copy only when no
        // other copy can be read.
        if m.kept.iter().any(|k| k == primary) {
            return None;
        }
        let copies: Vec<&str> = addresses
            .iter()
            .copied()
            .filter(|a| *a != primary)
            .collect();
        let expected = signature_of(&copies, &m.kept, primary);
        let line = self.entries.get(primary)?.mail.as_ref()?;
        if line.group != expected {
            return None;
        }
        for a in &copies {
            let l = self.entries.get(*a)?.mail.as_ref()?;
            if l.same_as.as_deref() != Some(primary) {
                return None;
            }
        }
        for i in &m.walked {
            let u = &walked.units[*i];
            let e = self.entries.get(&u.address);
            if !super::unchanged(e, u, &ctx.settings, registry, password, &ctx.out_root) {
                return None;
            }
        }
        Some(primary.to_string())
    }

    fn group_stands(&self, key: &str, m: &Members, walked: &Walked) -> bool {
        // A forwarder whose forward changed hands is read again (see `plan_forwarders`).
        !self.forced_keys.contains(key) && self.standing_primary(key, m, walked).is_some()
    }

    /// The line of the copy `u` of a mail whose read copy is `primary`: no outputs, the mail's
    /// key, `same_as`, and the copy's own From addresses and Sent role (the account's addresses
    /// of a carried mailbox come from such lines).
    fn copy_line(&self, u: &UnitItem, primary: &str) -> Entry {
        let ctx = self.ctx;
        let mail = u.mail.as_deref().expect("a mail unit");
        let mut e = ctx.entry(
            JournalKind::Unit,
            u.address.clone(),
            u.parent.clone(),
            u.source_rel.clone(),
        );
        e.size = u.size;
        e.stamp.clone_from(&u.stamp);
        e.seen = seen_of(mail);
        let format = if mail.source_format == SourceFormat::Emlx {
            FormatId::Emlx
        } else {
            FormatId::Eml
        };
        e.format = Some(format);
        e.reader = reader_of(ctx.pipeline.registry(), format);
        e.sha256.clone_from(&mail.sha256);
        e.mail = Some(MailLine {
            key: mail.key.clone(),
            same_as: Some(primary.to_string()),
            from: mail.head_from.clone(),
            in_sent: mail.role == MailboxRole::Sent,
            account: mail.account.clone(),
            ..MailLine::default()
        });
        e
    }

    /// Walks the carried mailbox or mbox file at `level` after all: its message lines are no
    /// longer carried, its messages are units of the walk.
    fn walk_again(
        &mut self,
        level: &str,
        boxes: &BTreeMap<String, crate::walk::CarriedBox>,
        walked: &mut Walked,
        carried: &mut Carried,
        walk_opts: &crate::walk::WalkOptions,
    ) {
        let ctx = self.ctx;
        self.ctx.event(|| format!("walk again {level}"));
        let mut gone: Vec<String> = Vec::new();
        if let Some(b) = boxes.get(level) {
            let Ok(dir) = ctx.source_dir(&b.dirs) else {
                return;
            };
            let Some(folder) = dir.as_ref().or(ctx.src_root.as_ref()) else {
                return;
            };
            let limits = &ctx.pipeline.config().limits;
            let crate::walk::BoxWalk {
                units,
                losses,
                unknown,
                hit,
                cancelled,
            } = crate::walk::walk_box(folder, b, limits, walk_opts);
            // A cut walk is no whole mailbox: the lines it did not reach must not be dropped.
            if hit {
                walked.complete = false;
            }
            if cancelled {
                walked.cancelled = true;
            }
            // Its message lines are this walk's now; its child levels and plain files are not
            // carried anyway.
            for k in &carried.keys {
                if self
                    .entries
                    .get(k)
                    .is_some_and(|e| e.parent == level && e.kind != JournalKind::Level)
                {
                    gone.push(k.clone());
                }
            }
            walked.units.extend(units);
            for loss in losses {
                let named = walked.losses.iter().any(|l| {
                    l.address == loss.address
                        && l.source_rel == loss.source_rel
                        && l.why == loss.why
                });
                if !named {
                    walked.losses.push(loss);
                }
            }
            walked.unknown_levels.extend(unknown);
        } else if let Some(top) = self.carried_archive_of(level).map(str::to_string) {
            // An archive carried whole: it is walked from its own file, as the walk would
            // have walked it, archives nested in it included.
            let archive = self
                .carried_archives
                .remove(&top)
                .expect("a carried archive");
            for k in &carried.keys {
                if super::at_or_under(k, &top) {
                    gone.push(k.clone());
                }
            }
            self.force_walk.insert(top);
            let known = self.known_members();
            let mut ignored = Carried::default();
            // The walk of an archive gives no error of its own.
            let _ = self.walk_outermost(archive, &known, walk_opts, walked, &mut ignored);
        } else if let Some((item, place, suffix)) = self.carried_mboxes.remove(level) {
            for k in &carried.keys {
                if super::at_or_under(k, level) {
                    gone.push(k.clone());
                }
            }
            self.force_walk.insert(level.to_string());
            let mut ignored = Carried::default();
            let top = item.parent.is_empty();
            self.walk_mbox(item, place, &suffix, walk_opts, walked, &mut ignored);
            if top {
                for loss in &mut walked.losses {
                    if loss.address == level && loss.parent.is_empty() {
                        loss.parent = level.to_string();
                    }
                }
            }
        } else {
            return;
        }
        let gone: HashSet<String> = gone.into_iter().collect();
        for k in &gone {
            match self.entries.get(k).map(|e| e.kind) {
                Some(JournalKind::Unit) => carried.units = carried.units.saturating_sub(1),
                Some(JournalKind::NotRead) => carried.not_read = carried.not_read.saturating_sub(1),
                _ => {}
            }
        }
        carried.keys.retain(|k| !gone.contains(k));
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked.losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        walked.unknown_levels.sort();
        walked.unknown_levels.dedup();
    }
}

/// The folder in `.rezzer/tmp/` the derived parts of a run are spilled to, each once, named by
/// the SHA-256 of its bytes. It is removed when the run ends (and emptied with the rest of
/// `tmp/` when the next run starts, after a crash).
pub(super) const DERIVED_DIR: &str = "derived";

/// `written` (relative to the folder `dir` of the output root) relative to the output root.
fn under(dir: &str, written: &[WrittenFile]) -> Vec<WrittenFile> {
    written
        .iter()
        .map(|w| WrittenFile {
            path: format!("{dir}/{}", w.path),
            ..w.clone()
        })
        .collect()
}

/// What a mail's own document adds to its line, kept until its derived parts are read.
#[derive(Debug, Clone)]
pub(super) struct OwnDoc {
    losses: u64,
    completeness: Completeness,
    messages: Vec<String>,
    /// An output path of the read was refused: the line is failed whatever its parts give.
    refused: bool,
}

impl OwnDoc {
    /// The line's losses, completeness and first reason over the mail's own document and the
    /// documents `parts` (losses and completeness) of its derived parts with their reasons
    /// `messages`, as a mail file alone counts them: failed when the mail's own read failed,
    /// complete when every document is and no reason is given, else partial.
    fn finish(
        &self,
        parts: &[(u64, Completeness)],
        messages: &[String],
    ) -> (u64, Completeness, Option<String>) {
        let losses = self.losses + parts.iter().map(|(n, _)| n).sum::<u64>();
        let all: Vec<&String> = self.messages.iter().chain(messages).collect();
        let completeness = if self.completeness == Completeness::Failed {
            Completeness::Failed
        } else if self.completeness == Completeness::Complete
            && parts.iter().all(|(_, c)| *c == Completeness::Complete)
            && all.is_empty()
        {
            Completeness::Complete
        } else {
            Completeness::Partial
        };
        let message = all.first().map(|m| match all.len() - 1 {
            0 => (*m).clone(),
            1 => format!("{m} (and 1 more)"),
            n => format!("{m} (and {n} more)"),
        });
        (losses, completeness, message)
    }
}

/// What a mail unit's read gives besides its line: the derived parts it found, for the derived
/// phase, and what its own document adds to the line.
#[derive(Debug)]
pub(super) struct MailRead {
    /// The ids of its derived parts (see [`Claim::id`]).
    pub keys: Vec<String>,
    /// Its derived parts, claimed when the calling thread takes the read.
    pub claims: Vec<Claim>,
    /// The keys of the forwards it holds that are units of the run (not read from it).
    skipped: Vec<String>,
    own: OwnDoc,
}

/// Where the parts a partial `.emlx` keeps outside the file are, for a forward in it: the
/// source folders down to the one that holds `Messages/`, the message's stem, and the prefix of
/// the forward's part ids (see [`ForwardFiles`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PartialAt {
    dirs: Vec<std::ffi::OsString>,
    stem: String,
    prefix: String,
}

impl PartialAt {
    /// Its place as text, for a holder's rank: the folders, the stem and the prefix.
    fn rank_key(&self) -> Vec<String> {
        self.dirs
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .chain([self.stem.clone(), self.prefix.clone()])
            .collect()
    }
}

/// What one holder of a derived part gives it: the names, and its rank.
#[derive(Debug, Clone)]
pub(super) struct Holder {
    names: BTreeSet<String>,
    rank: PartRank,
}

/// A derived part of the run, as the derived phase reads it: its bytes are spilled under
/// [`DERIVED_DIR`] by their hash. One part met in several mails (or under several holders) is
/// one claim: what each holder (a mail by its address, a part by its id) gives it is kept by
/// holder, so each mail's line records only what its own parts give; the facts it is read with
/// are those of the holder with the smallest rank ([`Claim::rank`]), so they never depend on the
/// worker order.
#[derive(Debug, Clone)]
pub(super) struct Claim {
    kind: DerivedKind,
    key: String,
    mime: String,
    mail_format: Option<SourceFormat>,
    sha256: String,
    size: u64,
    depth: u32,
    part: Option<String>,
    chain: Vec<String>,
    partial: Option<PartialAt>,
    holders: BTreeMap<String, Holder>,
    /// The names the run's other mail lines give it (their records): it is read with them.
    more: BTreeSet<String>,
}

impl Claim {
    /// The claim of the part `d` held by `holder`, with the names its holder's facts `facts`
    /// give its key (a second name for the same bytes in one mail is only there).
    fn of(
        d: Derived,
        partial: Option<PartialAt>,
        facts: Option<&MailFacts>,
        holder: &str,
    ) -> Claim {
        let mut names: BTreeSet<String> = d.name.into_iter().chain(d.more_names).collect();
        if d.kind == DerivedKind::Attachment {
            for a in facts.into_iter().flat_map(|f| f.attachments.iter()) {
                if let (true, Some(name)) = (a.key == d.key, &a.name) {
                    names.insert(name.clone());
                }
            }
        }
        let mut c = Claim {
            kind: d.kind,
            key: d.key,
            mime: d.mime,
            mail_format: d.mail_format,
            sha256: d.sha256,
            size: d.size,
            depth: d.depth,
            part: d.part,
            chain: d.chain,
            partial,
            holders: BTreeMap::new(),
            more: BTreeSet::new(),
        };
        let rank = c.rank();
        c.holders.insert(holder.to_string(), Holder { names, rank });
        c
    }

    /// The folder of its document under the output root.
    fn dir(&self) -> &'static str {
        match self.kind {
            DerivedKind::Forward => MAIL_DIR,
            DerivedKind::Attachment => ATTACHMENT_DIR,
        }
    }

    /// Its document without `.md`: `attachment/<key>` or `mail/<key>`.
    pub(super) fn id(&self) -> String {
        format!("{}/{}", self.dir(), self.key)
    }

    /// The rank of the facts it is read with (see [`PartRank`]).
    fn rank(&self) -> PartRank {
        PartRank {
            depth: self.depth,
            sha256: self.sha256.clone(),
            mime: self.mime.clone(),
            chain: self.chain.clone(),
            part: self.part.clone(),
            partial: self.partial.as_ref().map(PartialAt::rank_key),
            format: self.mail_format.map(format_rank),
        }
    }

    /// Every name it is read with: its holders' and the other lines'.
    fn names(&self) -> BTreeSet<String> {
        self.holders
            .values()
            .flat_map(|h| h.names.iter().cloned())
            .chain(self.more.iter().cloned())
            .collect()
    }

    /// Takes the facts of the rank `r` of a holder this run does not read (a carried line's
    /// record): an attachment's bytes are those of its key, so only the facts of the holder
    /// change. Nothing for a forward or a holder with partial files (their bytes may differ).
    fn take_rank(&mut self, r: &PartRank) {
        if self.kind != DerivedKind::Attachment || r.partial.is_some() || r.sha256 != self.sha256 {
            return;
        }
        self.depth = r.depth;
        self.mime.clone_from(&r.mime);
        self.chain.clone_from(&r.chain);
        self.part.clone_from(&r.part);
    }
}

/// Adds the claim `c` to `claims`, by its id: the holders join, the facts of the first by
/// [`Claim::rank`] stay.
pub(super) fn merge_claim(claims: &mut BTreeMap<String, Claim>, c: Claim) {
    match claims.entry(c.id()) {
        std::collections::btree_map::Entry::Vacant(v) => {
            v.insert(c);
        }
        std::collections::btree_map::Entry::Occupied(mut o) => {
            let old = o.get_mut();
            let mut holders = std::mem::take(&mut old.holders);
            for (h, x) in &c.holders {
                match holders.get_mut(h) {
                    Some(y) => {
                        y.names.extend(x.names.iter().cloned());
                        if x.rank < y.rank {
                            y.rank = x.rank.clone();
                        }
                    }
                    None => {
                        holders.insert(h.clone(), x.clone());
                    }
                }
            }
            let mut more = std::mem::take(&mut old.more);
            more.extend(c.more.iter().cloned());
            if c.rank() < old.rank() {
                *old = c;
            }
            old.holders = holders;
            old.more = more;
        }
    }
}

/// What the derived phase gives for one part.
#[derive(Debug)]
pub(super) struct Part {
    /// The names it was read with.
    names: BTreeSet<String>,
    /// The rank of the facts it was read with.
    rank: PartRank,
    /// The files its read wrote or kept, relative to the output root.
    written: Vec<WrittenFile>,
    losses: u64,
    completeness: Completeness,
    message: Option<String>,
    time_cut: bool,
    /// The ids of the parts found in it.
    children: Vec<String>,
    /// The keys of the forwards found in it that are units of the run (not read from it).
    skipped: Vec<String>,
}

/// What a worker of the derived phase gives back.
pub(super) enum DerivedOut {
    /// The part with this id was read (or its failed document written), with the parts found
    /// in it.
    Done(String, Box<Part>, Vec<Claim>),
    /// A write failed: the run stops.
    Stop(String),
    /// Not started, because the run stops.
    Skipped,
}

/// The calling thread's side of one round of the derived phase: gives the parts in id order
/// and keeps what the workers give back.
struct DerivedFeed<'c, 'a> {
    ctx: &'c Ctx<'a>,
    todo: std::vec::IntoIter<Claim>,
    results: Vec<(String, Box<Part>, Vec<Claim>)>,
    error: Option<String>,
    stopped: bool,
}

impl super::pool::Feed for DerivedFeed<'_, '_> {
    type Job = Claim;
    type Done = DerivedOut;

    fn next(&mut self) -> Option<Claim> {
        if self.error.is_some() {
            return None;
        }
        if self.ctx.request.cancel.is_cancelled() {
            if self.todo.len() > 0 {
                self.stopped = true;
            }
            return None;
        }
        let c = self.todo.next()?;
        self.ctx.event(|| format!("derived {}", c.id()));
        Some(c)
    }

    fn take(&mut self, done: DerivedOut) {
        match done {
            DerivedOut::Done(id, part, claims) => {
                count_derived_read();
                self.results.push((id, part, claims));
            }
            DerivedOut::Stop(error) => {
                self.ctx
                    .halt
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                self.error.get_or_insert(error);
            }
            DerivedOut::Skipped => self.stopped = true,
        }
    }
}

/// Removes the spill folder of the run in `tmp` ([`DERIVED_DIR`]), and the files in it. What
/// cannot be removed is emptied with the rest of `tmp/` when the next run starts.
pub(super) fn remove_spills(tmp: &Folder) {
    let Ok(folder) = tmp.sub(DERIVED_DIR, false) else {
        return;
    };
    for (name, kind) in folder.entries().unwrap_or_default() {
        if kind == EntryKind::File {
            let _ = folder.remove_file(&name);
        }
    }
    drop(folder);
    let _ = tmp.remove_dir(DERIVED_DIR);
}

impl Ctx<'_> {
    /// Whether `key` is the key of a mail unit of this run (walked, carried or kept): a forward
    /// with this key is that unit's mail, never read from the forward.
    fn is_mail_key(&self, key: &str) -> bool {
        self.mail_keys.get().is_some_and(|keys| keys.contains(key))
    }

    /// Writes the bytes of `d` to the spill folder under their hash, unless a read of this run
    /// spilled them already (the first claim writes).
    fn spill(&self, d: &Derived) -> Result<(), String> {
        use std::io::Write as _;
        let DerivedBytes::Memory(bytes) = &d.bytes else {
            return Ok(());
        };
        let first = self
            .spilled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(d.sha256.clone());
        if !first {
            return Ok(());
        }
        let shown = || self.tmp.path().join(DERIVED_DIR).display().to_string();
        let folder = self
            .tmp
            .sub(DERIVED_DIR, true)
            .map_err(|e| format!("cannot write {}: {e}", shown()))?;
        let mut file = folder
            .create_file(&d.sha256)
            .map_err(|e| format!("cannot write {}/{}: {e}", shown(), d.sha256))?;
        file.write_all(bytes)
            .map_err(|e| format!("cannot write {}/{}: {e}", shown(), d.sha256))
    }

    /// Where the partial files of the mail unit `item` (named `name`) are, for its forward
    /// with the part id prefix `prefix`; `None` for any other unit.
    fn partial_at(&self, item: &UnitItem, name: &str, prefix: String) -> Option<PartialAt> {
        let mail = item.mail.as_deref()?;
        if mail.source_format != SourceFormat::Emlx {
            return None;
        }
        let stem = partial_stem(name)?;
        let At::MailFile { dirs, .. } = &item.at else {
            return None;
        };
        let parent = &dirs[..dirs.len().checked_sub(1)?];
        Some(PartialAt {
            dirs: parent.to_vec(),
            stem: stem.to_string(),
            prefix,
        })
    }

    /// Reads the derived part `c` from its spill with every name of the run into the mail
    /// layout and makes its files durable (a worker of the derived phase). The parts found in
    /// it are spilled and come back as claims for the next round, held by `c`.
    pub(super) fn derive(&self, c: Claim) -> DerivedOut {
        if self.halt.load(std::sync::atomic::Ordering::SeqCst) || self.request.cancel.is_cancelled()
        {
            return DerivedOut::Skipped;
        }
        let p = self.pipeline;
        let id = c.id();
        let spills = match self.tmp.sub(DERIVED_DIR, false) {
            Ok(folder) => folder,
            Err(e) => {
                return self.stop_derived(format!(
                    "cannot open {}: {e}",
                    self.tmp.path().join(DERIVED_DIR).display()
                ));
            }
        };
        let files = c.partial.as_ref().and_then(|at| {
            let base = match self.source_dir(&at.dirs).ok()? {
                Some(folder) => folder,
                None => Folder::open(self.src_root.as_ref()?.path()).ok()??,
            };
            Some(AttachmentFiles::new(base, &at.stem))
        });
        let forward = match (&files, &c.partial) {
            (Some(files), Some(at)) => Some(ForwardFiles::new(files, at.prefix.clone())),
            _ => None,
        };
        let all = c.names();
        let names: Vec<String> = all.iter().cloned().collect();
        let rank = c.rank();
        let d = Derived {
            kind: c.kind,
            key: c.key.clone(),
            name: None,
            more_names: Vec::new(),
            mime: c.mime.clone(),
            mail_format: c.mail_format,
            sha256: c.sha256.clone(),
            size: c.size,
            bytes: DerivedBytes::Spilled {
                folder: spills,
                name: c.sha256.clone(),
            },
            depth: c.depth,
            part: c.part.clone(),
            chain: c.chain.clone(),
        };
        let out = MailOut {
            root: &self.out_root,
            tmp: Some(&self.tmp),
            include_hidden: self.opts.include_hidden,
        };
        let mut slot = None;
        let guarded = catch_unwind(AssertUnwindSafe(|| {
            slot = Some(read_derived_in(
                p,
                d,
                &names,
                &self.request,
                &out,
                forward.as_ref().map(|f| f as &(dyn PartialFiles + Sync)),
            ));
        }));
        let done = match (guarded, slot) {
            (Ok(()), Some(done)) => done,
            _ => {
                let part = Part {
                    names: all,
                    rank,
                    written: Vec::new(),
                    losses: 0,
                    completeness: Completeness::Failed,
                    message: Some(format!(
                        "the read of {id}.md stopped with an internal error"
                    )),
                    time_cut: false,
                    children: Vec::new(),
                    skipped: Vec::new(),
                };
                return DerivedOut::Done(id, Box::new(part), Vec::new());
            }
        };
        let r = &done.result;
        if let Some(error) = &r.write_error {
            return self.stop_derived(error.clone());
        }
        let written = under(c.dir(), &r.written);
        let folders = folders_of(written.iter().map(|w| w.path.as_str()));
        if let Err(error) = self.sync_unit(&self.out_root, &folders) {
            return self.stop_derived(error);
        }
        let message = match &r.message {
            Some(m) => Some(m.clone()),
            None if r.held => Some(format!("{id}.md is not written: a path it writes is held")),
            None => None,
        };
        let facts = r.document.as_ref().and_then(|d| d.facets.mail.as_ref());
        let mut children = Vec::new();
        let mut claims = Vec::new();
        let mut skipped = Vec::new();
        for d in done.derived {
            if d.kind == DerivedKind::Forward && self.is_mail_key(&d.key) {
                skipped.push(d.key);
                continue;
            }
            if let Err(error) = self.spill(&d) {
                return self.stop_derived(error);
            }
            let partial = c.partial.as_ref().and_then(|at| {
                forward_prefix(Some(&at.prefix), &d).map(|prefix| PartialAt {
                    dirs: at.dirs.clone(),
                    stem: at.stem.clone(),
                    prefix,
                })
            });
            let claim = Claim::of(d, partial, facts, &id);
            children.push(claim.id());
            claims.push(claim);
        }
        let part = Part {
            names: all,
            rank,
            written,
            losses: r.document.as_ref().map_or(0, |d| d.losses.len() as u64),
            completeness: r.completeness,
            message,
            time_cut: r.time_cut,
            children,
            skipped,
        };
        DerivedOut::Done(id, Box::new(part), claims)
    }

    fn stop_derived(&self, message: String) -> DerivedOut {
        self.halt.store(true, std::sync::atomic::Ordering::SeqCst);
        DerivedOut::Stop(message)
    }
}

/// The line of the held mail `read`, finished with the parts the derived phase read (`done`, by
/// id) and their claims (`claims`, by id): every file of its parts at any depth is an output,
/// its counts are over every document, as a mail file alone gives them, and its record names
/// each part with the names and the best rank its own parts give it, and every forward key it
/// met.
fn finish_line(
    mut read: ReadUnit,
    done: &BTreeMap<String, Part>,
    claims: &BTreeMap<String, Claim>,
) -> ReadUnit {
    let Some(m) = read.mail.take() else {
        return read;
    };
    let mut closure: BTreeSet<String> = BTreeSet::new();
    let mut stack = m.keys.clone();
    while let Some(id) = stack.pop() {
        if closure.insert(id.clone())
            && let Some(p) = done.get(&id)
        {
            stack.extend(p.children.iter().cloned());
        }
    }
    let address = read.entry.address.clone();
    let mut docs = Vec::new();
    let mut messages = Vec::new();
    let mut written: Vec<(String, String, Option<u64>)> = Vec::new();
    let mut time_cut = false;
    let mut parts = Vec::new();
    let mut forward_keys: BTreeSet<String> = m.skipped.iter().cloned().collect();
    for id in &closure {
        if let Some(key) = id.strip_prefix(&format!("{MAIL_DIR}/")) {
            forward_keys.insert(key.to_string());
        }
        let Some(p) = done.get(id) else {
            continue;
        };
        docs.push((p.losses, p.completeness));
        messages.extend(p.message.iter().cloned());
        time_cut |= p.time_cut;
        written.extend(
            p.written
                .iter()
                .map(|w| (w.path.clone(), w.sha256.clone(), super::known_size(w))),
        );
        forward_keys.extend(p.skipped.iter().cloned());
        // What the mail's own holders (itself and its parts) give the part.
        let Some(c) = claims.get(id) else {
            continue;
        };
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut rank: Option<&PartRank> = None;
        for (h, x) in &c.holders {
            if *h == address || closure.contains(h) {
                names.extend(x.names.iter().cloned());
                if rank.is_none_or(|r| x.rank < *r) {
                    rank = Some(&x.rank);
                }
            }
        }
        if let Some(rank) = rank {
            parts.push(LinePart {
                id: id.clone(),
                names: names.into_iter().collect(),
                rank: rank.clone(),
            });
        }
    }
    let e = &mut read.entry;
    if let Some(line) = e.mail.as_mut() {
        line.parts = parts;
        line.forward_keys = forward_keys.into_iter().collect();
    }
    let (outputs, _) = unit_outputs(&e.parent, true, &written);
    let mut more: BTreeMap<String, crate::journal::Output> = BTreeMap::new();
    for o in outputs {
        if !e.outputs.iter().any(|x| x.path == o.path) {
            more.entry(o.path.clone()).or_insert(o);
        }
    }
    e.outputs.extend(more.into_values());
    let (losses, completeness, message) = m.own.finish(&docs, &messages);
    let completeness = if m.own.refused {
        Completeness::Failed
    } else {
        completeness
    };
    e.losses = losses;
    if completeness == Completeness::Failed && e.why.is_none() {
        e.why = message;
    }
    e.time_cut |= time_cut;
    e.completeness = Some(completeness_name(completeness).to_string());
    read.completeness = completeness;
    read
}

/// What the present mail lines this run does not read again record about one derived part:
/// the names they give it, and each line with its rank, best first.
#[derive(Debug, Default)]
struct CarriedPart {
    names: BTreeSet<String>,
    lines: Vec<(PartRank, String)>,
}

impl CarriedPart {
    fn best(&self) -> Option<&PartRank> {
        self.lines.first().map(|(r, _)| r)
    }
}

/// Whether the line `e` names derived parts as a holder: a mail unit line, or the not-read
/// line of a holder, which keeps the parts of the unit's last line (G1): the unit was not read,
/// so what it last gave is still the best knowledge of what it holds.
fn names_parts(e: &Entry) -> bool {
    matches!(e.kind, JournalKind::Unit | JournalKind::NotRead) && e.mail.is_some()
}

/// The names and the best rank the lines of the journal give each derived part (see
/// [`MailLine::parts`]), over the lines `lines`.
fn part_sets<'e>(
    lines: impl Iterator<Item = &'e Entry>,
) -> HashMap<String, (BTreeSet<String>, PartRank)> {
    let mut sets: HashMap<String, (BTreeSet<String>, PartRank)> = HashMap::new();
    for e in lines {
        let Some(m) = e.mail.as_ref().filter(|_| names_parts(e)) else {
            continue;
        };
        for p in &m.parts {
            match sets.get_mut(&p.id) {
                Some((names, rank)) => {
                    names.extend(p.names.iter().cloned());
                    if p.rank < *rank {
                        rank.clone_from(&p.rank);
                    }
                }
                None => {
                    let names = p.names.iter().cloned().collect();
                    sets.insert(p.id.clone(), (names, p.rank.clone()));
                }
            }
        }
    }
    sets
}

impl Run<'_> {
    /// Leaves out of the not-read line `e` of `item` the files of every mail document whose key
    /// is the key of a mail unit of this run other than the line's own (H2): a forward this
    /// unit made before belongs to that unit now (the unit wins, as for a forwarder that is
    /// read, see `plan_forwarders`), so the line must not name it as a second owner. The
    /// line's own keys are its last line's key and the key the walk gave, so a copy or a
    /// unit whose key moved keeps its own document. Without either key nothing is left out.
    pub(super) fn leave_unit_documents(&self, item: &UnitItem, e: &mut Entry) {
        let own: Vec<&str> = self
            .entries
            .get(&item.address)
            .and_then(|p| p.mail.as_ref())
            .map(|m| m.key.as_str())
            .into_iter()
            .chain(item.mail.as_ref().map(|m| m.key.as_str()))
            .collect();
        if own.is_empty() {
            return;
        }
        let gone: Vec<String> = e
            .outputs
            .iter()
            .chain(&e.pending)
            .filter_map(|o| {
                let name = o.path.strip_prefix(MAIL_DIR)?.strip_prefix('/')?;
                let key = name.strip_suffix(".md")?;
                (!key.contains('/') && !own.contains(&key) && self.ctx.is_mail_key(key))
                    .then(|| key.to_string())
            })
            .collect();
        if gone.is_empty() {
            return;
        }
        // The files leave `outputs` but go to `pending`, not away (J1): the removal step moves
        // a pending file only when no line that stays names it. When the unit is read this run
        // its line names the file and nothing moves; when the unit is not read either, the file
        // would otherwise stay on disk with no line naming it, for good once its sources go.
        let theirs = |path: &str| gone.iter().any(|k| is_own(k, path));
        let (left, kept): (Vec<Output>, Vec<Output>) =
            e.outputs.drain(..).partition(|o| theirs(&o.path));
        e.outputs = kept;
        for o in left {
            if !e.pending.iter().any(|p| p.path == o.path) {
                e.pending.push(o);
            }
        }
        e.pending.sort_by(|a, b| a.path.cmp(&b.path));
    }

    /// The keys of the mail units of this run: walked, carried, and kept under levels the run
    /// could not list. A forward with one of them is not read (the unit wins). A walk that is
    /// made again (a carried mailbox, see `walk_again`) moves lines, never keys.
    pub(super) fn set_mail_keys(&self, walked: &Walked, carried: &Carried) {
        let mut keys: HashSet<String> = walked
            .units
            .iter()
            .filter_map(|u| u.mail.as_ref().map(|m| m.key.clone()))
            .collect();
        for k in &carried.keys {
            if let Some(m) = self.entries.get(k).and_then(|e| e.mail.as_ref()) {
                keys.insert(m.key.clone());
            }
        }
        for (k, e) in &self.entries {
            if e.kind == JournalKind::Unit
                && let Some(m) = &e.mail
                && walked
                    .unknown_levels
                    .iter()
                    .any(|level| super::at_or_under(k, level))
            {
                keys.insert(m.key.clone());
            }
        }
        let _ = self.ctx.mail_keys.set(keys);
    }

    /// The mails read again because a forward they hold changed hands (ruled concern 3): a
    /// forward whose unit is gone (no unit of the run has its key, and no present line names its
    /// document) is read from its forwarders again; a forward whose document a forwarder names
    /// while a unit of the run has its key now goes to the unit, and the forwarder is read again
    /// without it. Their keys go into the copy choice as not standing (see `plan_copies`), so
    /// their primaries are read with every fact of their group. Also keeps the names and best
    /// ranks of every derived part as the journal has them before the run (see
    /// [`Run::donors`]).
    pub(super) fn plan_forwarders(&mut self, walked: &Walked, carried: &Carried) {
        let present: HashSet<&str> = walked
            .units
            .iter()
            .map(|u| u.address.as_str())
            .chain(carried.keys.iter().map(String::as_str))
            .collect();
        let lines = || {
            self.entries.iter().filter(|(a, e)| {
                e.kind == JournalKind::Unit
                    && e.mail.as_ref().is_some_and(|m| m.same_as.is_none())
                    && present.contains(a.as_str())
            })
        };
        // Only lines that stand name a document here (N2): a carried line, or the line of a
        // walked unit that is unchanged. A unit read again (a forwarded mail that is text now,
        // or another mail) may not name it any more.
        let ctx = self.ctx;
        let registry = ctx.pipeline.registry();
        let password = ctx.request.password.is_some();
        let mut standing: HashSet<&str> = carried.keys.iter().map(String::as_str).collect();
        // Only a mail line can name a document: a unit without one is not looked at here.
        for u in &walked.units {
            let e = self.entries.get(&u.address).filter(|e| e.mail.is_some());
            if e.is_some()
                && super::unchanged(e, u, &ctx.settings, registry, password, &ctx.out_root)
            {
                standing.insert(u.address.as_str());
            }
        }
        let named: HashSet<&str> = lines()
            .filter(|(a, _)| standing.contains(a.as_str()))
            .flat_map(|(_, e)| e.outputs.iter().map(|o| o.path.as_str()))
            .filter(|p| p.starts_with(MAIL_DIR))
            .collect();
        let mut forced: HashSet<String> = HashSet::new();
        let mut addresses: HashSet<String> = HashSet::new();
        for (a, e) in lines() {
            let Some(m) = &e.mail else {
                continue;
            };
            let again = m.forward_keys.iter().any(|k| {
                if *k == m.key {
                    return false;
                }
                let doc = format!("{MAIL_DIR}/{k}.md");
                let names = e.outputs.iter().any(|o| o.path == doc);
                if self.ctx.is_mail_key(k) {
                    names
                } else {
                    !names && !named.contains(doc.as_str())
                }
            });
            if again {
                forced.insert(m.key.clone());
                addresses.insert(a.clone());
            }
        }
        self.forced_keys = forced;
        self.forced_addresses = addresses;
        self.old_parts = part_sets(self.entries.values());
    }

    /// Whether the read of the unit at `address` waits for the derived phase whatever it gives
    /// (N1): its last line named derived parts or forwards, so its new line (one with fewer
    /// of them, or none) is appended only after the derived phase, its donors and the restamp;
    /// a stop before then leaves the old line, and the next run sees the change again.
    pub(super) fn holds(&self, address: &str) -> bool {
        self.entries.get(address).is_some_and(|e| {
            names_parts(e)
                && e.mail
                    .as_ref()
                    .is_some_and(|m| !m.parts.is_empty() || !m.forward_keys.is_empty())
        })
    }

    /// Keeps the read mail `read` until its derived parts are read (spec S3: its line is
    /// appended only after every file it derived is written); its parts join the run's claims.
    pub(super) fn hold(&mut self, mut read: ReadUnit) {
        if let Some(m) = read.mail.as_mut() {
            for c in m.claims.drain(..) {
                merge_claim(&mut self.claims, c);
            }
        }
        self.held.push(read);
    }

    /// The end of the mail phase: with no error and no stop the derived phase reads the parts
    /// and the held mails are journalled; else the held mails get no line (they are read again
    /// on resume) and the files they made are recorded for the removal step.
    pub(super) fn after_mails(
        &mut self,
        error: Option<String>,
        stopped: bool,
        walked: &Walked,
        walk_opts: &crate::walk::WalkOptions,
    ) -> (Option<String>, bool) {
        if error.is_none() && !stopped && !self.ctx.request.cancel.is_cancelled() {
            return match self.derived_phase(walked, walk_opts) {
                Ok(stopped) => (None, stopped),
                Err(error) => (Some(error), false),
            };
        }
        if self.held.is_empty() && self.held_lines.is_empty() {
            return (error, stopped);
        }
        let released = self.release_held(Vec::new());
        (error.or(released.err()), stopped)
    }

    /// What the present mail lines this run does not read again (`reads` are read) record about
    /// each derived part (see [`CarriedPart`]). A holder that is not read in this run counts with
    /// the parts of its last line (G1): it may still hold them, and a fresh run would name them.
    fn carried_parts(&self, reads: &HashSet<String>) -> HashMap<String, CarriedPart> {
        let mut parts: HashMap<String, CarriedPart> = HashMap::new();
        let Some(seen) = &self.seen else {
            return parts;
        };
        for (a, e) in &self.entries {
            // A line the run keeps (present, under a level it could not list, or after a cut
            // walk, which drops nothing: N3) stands.
            let stands = seen.keeps(a);
            if reads.contains(a) || !stands || !names_parts(e) {
                continue;
            }
            for p in e.mail.iter().flat_map(|m| m.parts.iter()) {
                let c = parts.entry(p.id.clone()).or_default();
                c.names.extend(p.names.iter().cloned());
                c.lines.push((p.rank.clone(), a.clone()));
            }
        }
        for c in parts.values_mut() {
            c.lines.sort();
        }
        parts
    }

    /// The carried mails to read for their parts alone (ruled concern 2), each once a run: for
    /// each derived part that no mail of the run read and whose names or best rank changed
    /// against the journal before the run (a mail that named it is gone or no longer has it),
    /// and for each part read with facts of a holder that ranks below a carried line's (a
    /// forward whose best holder is not read), the best-ranked line that names it and whose
    /// unit the walk gave. A part that no line names any more is left to the removal step.
    fn donors(
        &self,
        carried: &HashMap<String, CarriedPart>,
        done: &BTreeMap<String, Part>,
        tried: &HashSet<String>,
        walked: &HashSet<&str>,
    ) -> BTreeSet<String> {
        let mut want: Vec<&String> = Vec::new();
        for (id, (names, rank)) in &self.old_parts {
            if done.contains_key(id) {
                continue;
            }
            if let Some(key) = id.strip_prefix(&format!("{MAIL_DIR}/"))
                && self.ctx.is_mail_key(key)
            {
                continue;
            }
            let Some(c) = carried.get(id) else {
                continue;
            };
            if c.names != *names || c.best() != Some(rank) {
                want.push(id);
            }
        }
        for (id, p) in done {
            if let Some(best) = carried.get(id).and_then(CarriedPart::best)
                && *best < p.rank
            {
                want.push(id);
            }
        }
        let mut donors = BTreeSet::new();
        for id in want {
            let Some(c) = carried.get(id) else {
                continue;
            };
            if let Some((_, a)) = c.lines.iter().find(|(_, a)| {
                !tried.contains(a) && (walked.contains(a.as_str()) || self.side_level(a).is_some())
            }) {
                donors.insert(a.clone());
            }
        }
        donors
    }

    /// The derived phase: every part the held mails claimed, read once each in id order on the
    /// worker pool, with every name of the run (the claims' and those the run's other mail lines
    /// record); the parts found in them in the next round, until none is left (the depth limit
    /// ends the nesting). A part whose naming lines changed while no mail of the run holds it
    /// is read again through a donor (see [`Run::donors`]). Then each held mail's line is
    /// finished and journalled, in address order. Gives whether the run stopped.
    fn derived_phase(
        &mut self,
        walked: &Walked,
        walk_opts: &crate::walk::WalkOptions,
    ) -> Result<bool, String> {
        let ctx = self.ctx;
        // The held reads do not stand: their units are not what their old lines say. A held
        // not-read line (N1) keeps the parts of its unit's last line, so its names stay (G1);
        // its unit is never a donor (it was just found not readable), and its line is not
        // restamped as a unit line: its own line is recorded after the restamp.
        let reads: HashSet<String> = self.held.iter().map(|r| r.entry.address.clone()).collect();
        let not_read: HashSet<String> = self.held_lines.iter().map(|e| e.address.clone()).collect();
        let held: HashSet<String> = reads.union(&not_read).cloned().collect();
        let carried = self.carried_parts(&reads);
        let units: HashSet<&str> = walked.units.iter().map(|u| u.address.as_str()).collect();
        let mut done: BTreeMap<String, Part> = BTreeMap::new();
        let mut read_claims: BTreeMap<String, Claim> = BTreeMap::new();
        let mut tried: HashSet<String> = not_read;
        // The units of the carried mailboxes walked aside for a donor, by level.
        let mut side: BTreeMap<String, Vec<UnitItem>> = BTreeMap::new();
        let mut made: Vec<WrittenFile> = Vec::new();
        let mut announced = false;
        let ended: Result<bool, String> = loop {
            if ctx.request.cancel.is_cancelled() {
                break Ok(true);
            }
            let mut round: Vec<Claim> = Vec::new();
            for (id, c) in std::mem::take(&mut self.claims) {
                if c.kind == DerivedKind::Forward
                    && (ctx.is_mail_key(&c.key) || self.read_keys.contains(&c.key))
                {
                    continue;
                }
                // Every holder met so far (finding 6: the best-ranked facts stay).
                merge_claim(&mut read_claims, c);
                let mut c = read_claims[&id].clone();
                if let Some(cp) = carried.get(&id) {
                    c.more.extend(cp.names.iter().cloned());
                    if let Some(best) = cp.best().filter(|best| **best < c.rank()) {
                        c.take_rank(best);
                    }
                }
                if let Some(p) = done.get(&id)
                    && c.names().is_subset(&p.names)
                    && c.rank() == p.rank
                {
                    continue;
                }
                round.push(c);
            }
            if round.is_empty() {
                let donors = self.donors(&carried, &done, &tried, &units);
                if donors.is_empty() {
                    break Ok(false);
                }
                if !announced {
                    ctx.event(|| "derived phase".to_string());
                    announced = true;
                }
                tried.extend(donors.iter().cloned());
                for a in &donors {
                    if let Some(level) = self.side_level(a).filter(|_| !units.contains(a.as_str()))
                        && !side.contains_key(&level)
                    {
                        let found = self.side_walk(&level, walk_opts);
                        side.insert(level, found);
                    }
                }
                if ctx.request.cancel.is_cancelled() {
                    break Ok(true);
                }
                let mut once: HashSet<&str> = HashSet::new();
                let items: Vec<&UnitItem> = walked
                    .units
                    .iter()
                    .chain(side.values().flatten())
                    .filter(|u| donors.contains(&u.address) && once.insert(u.address.as_str()))
                    .collect();
                match self.read_units(items, true) {
                    (Some(error), _) => break Err(error),
                    (None, true) => break Ok(true),
                    (None, false) => continue,
                }
            }
            if !announced {
                ctx.event(|| "derived phase".to_string());
                announced = true;
            }
            let workers = ctx.opts.workers.clamp(1, round.len());
            let mut feed = DerivedFeed {
                ctx,
                todo: round.into_iter(),
                results: Vec::new(),
                error: None,
                stopped: false,
            };
            super::pool::run(workers, &mut feed, &|c| ctx.derive(c));
            let DerivedFeed {
                results,
                error,
                stopped,
                ..
            } = feed;
            for (id, part, claims) in results {
                made.extend(
                    part.written
                        .iter()
                        .filter(|w| w.written == Written::Created)
                        .cloned(),
                );
                done.insert(id, *part);
                for c in claims {
                    merge_claim(&mut self.claims, c);
                }
            }
            if let Some(error) = error {
                break Err(error);
            }
            if stopped {
                break Ok(true);
            }
        };
        match ended {
            Ok(false) => {}
            Ok(true) => {
                self.release_held(made)?;
                return Ok(true);
            }
            Err(error) => {
                let _ = self.release_held(made);
                return Err(error);
            }
        }
        // The restamp lines come first and the held not-read lines after them: a donor found
        // not readable in this phase may get a restamp line for its old unit line too (`held`
        // was built before the donors ran), and its not-read line must be its last line.
        self.restamp_carried(&held, &done)?;
        for e in std::mem::take(&mut self.held_lines) {
            if let Err(error) = self.record(e) {
                let _ = self.release_held(made);
                return Err(error);
            }
        }
        let mut held = std::mem::take(&mut self.held);
        held.sort_by(|a, b| a.entry.address.cmp(&b.entry.address));
        let mut held = held.into_iter();
        while let Some(read) = held.next() {
            if let Err(error) = self.journal_read(finish_line(read, &done, &read_claims)) {
                // The journal is broken: nothing more is recorded, so every file no line names
                // goes (Minor 9), the derived phase's as the held mails' own.
                for rest in held {
                    self.remove_unclaimed(&rest.entry.address, &rest.created);
                }
                self.remove_unclaimed("", &made);
                return Err(error);
            }
        }
        Ok(false)
    }

    /// The lines this run does not read again that name a file the derived phase wrote anew
    /// (a shared attachment read with other names) get its new hash: a line says what its
    /// files hold, and the removal step moves a shared file only while it has the hash its
    /// record gives. A line changes only when such a file changed.
    fn restamp_carried(
        &mut self,
        held: &HashSet<String>,
        done: &BTreeMap<String, Part>,
    ) -> Result<(), String> {
        // The hash and the size of each file written anew: a record names both, as the file
        // holds them now.
        let fresh: HashMap<&str, (&str, Option<u64>)> = done
            .values()
            .flat_map(|p| p.written.iter())
            .map(|w| (w.path.as_str(), (w.sha256.as_str(), super::known_size(w))))
            .collect();
        let restamp = |o: &mut crate::journal::Output| {
            if let Some((sha, size)) = fresh.get(o.path.as_str()).filter(|(s, _)| !s.is_empty()) {
                o.sha256 = (*sha).to_string();
                o.size = *size;
            }
        };
        // A held not-read line keeps the outputs of the unit's last line: it names the files
        // as they are now.
        for e in &mut self.held_lines {
            e.outputs.iter_mut().for_each(restamp);
        }
        let Some(seen) = &self.seen else {
            return Ok(());
        };
        let mut lines = Vec::new();
        for (a, e) in &self.entries {
            let stands = seen.keeps(a);
            if held.contains(a) || !stands || e.kind != JournalKind::Unit || e.mail.is_none() {
                continue;
            }
            let stale = |o: &crate::journal::Output| {
                // The same hash is the same bytes, so the same size: no line changes for it.
                fresh
                    .get(o.path.as_str())
                    .is_some_and(|(sha, _)| !sha.is_empty() && o.sha256 != *sha)
            };
            if !e.outputs.iter().any(stale) {
                continue;
            }
            let mut line = e.clone();
            line.outputs.iter_mut().for_each(restamp);
            lines.push(line);
        }
        for line in lines {
            self.record(line)?;
        }
        Ok(())
    }

    /// The mailbox carried whole (a Maildir or Apple Mail mailbox, or an mbox file) the line
    /// `address` sits in: a donor there is read from a side walk of it.
    fn side_level(&self, address: &str) -> Option<String> {
        if let Some(top) = self.carried_archive_of(address) {
            return Some(top.to_string());
        }
        let e = self.entries.get(address)?;
        (self.carried_boxes.contains_key(&e.parent) || self.carried_mboxes.contains_key(&e.parent))
            .then(|| e.parent.clone())
    }

    /// The outermost archive carried whole (see `Run::carried_archives`) that `address` is at
    /// or under.
    pub(super) fn carried_archive_of(&self, address: &str) -> Option<&str> {
        // Outermost archives do not nest, so at most one holds `address`.
        self.carried_archives
            .keys()
            .find(|top| super::at_or_under(address, top))
            .map(String::as_str)
    }

    /// The units of the mailbox `level` carried whole, from a walk of that one level for a
    /// donor (concerns 2 and 4): a part's best holder or a line that names it sits in it.
    /// The walk changes nothing the run keeps: the walk, the carried lines, the container
    /// stamps and the counts stay as they are; only its mbox file joins the run's list, so
    /// its messages can be read. An unchanged store has no donor and never walks aside.
    fn side_walk(&mut self, level: &str, walk_opts: &crate::walk::WalkOptions) -> Vec<UnitItem> {
        let ctx = self.ctx;
        ctx.event(|| format!("walk aside {level}"));
        if let Some(b) = self.carried_boxes.get(level) {
            let Ok(dir) = ctx.source_dir(&b.dirs) else {
                return Vec::new();
            };
            let Some(folder) = dir.as_ref().or(ctx.src_root.as_ref()) else {
                return Vec::new();
            };
            let limits = &ctx.pipeline.config().limits;
            return crate::walk::walk_box(folder, b, limits, walk_opts).units;
        }
        if let Some(archive) = self.carried_archives.get(level).cloned() {
            // Its archives join the run's list (the donor's member is read through them); the
            // container stamps and the counts stay as they are.
            let forced = self.force_walk.insert(level.to_string());
            let containers = self.containers.len();
            let known = self.known_members();
            let mut aside = Walked::default();
            let mut ignored = Carried::default();
            // The walk of an archive gives no error of its own.
            let _ = self.walk_outermost(archive, &known, walk_opts, &mut aside, &mut ignored);
            if forced {
                self.force_walk.remove(level);
            }
            self.containers.truncate(containers);
            return aside.units;
        }
        let Some((item, place, suffix)) = self.carried_mboxes.get(level).cloned() else {
            return Vec::new();
        };
        let forced = self.force_walk.insert(level.to_string());
        let containers = self.containers.len();
        let levels = self.mbox_levels.clone();
        let mut aside = Walked::default();
        let mut ignored = Carried::default();
        self.walk_mbox(item, place, &suffix, walk_opts, &mut aside, &mut ignored);
        if forced {
            self.force_walk.remove(level);
        }
        self.containers.truncate(containers);
        self.mbox_levels = levels;
        aside.units
    }

    /// The held mails get no line (the run stops before their parts are read): the files they
    /// and the derived phase made new (`made`) are recorded for the removal step, which moves
    /// each one that no line names by then (a resumed run reads the mails again and names
    /// them).
    fn release_held(&mut self, mut made: Vec<WrittenFile>) -> Result<(), String> {
        for read in std::mem::take(&mut self.held) {
            made.extend(read.created);
        }
        self.held_lines.clear();
        self.claims.clear();
        if made.is_empty() {
            return Ok(());
        }
        self.record_left(&made)
    }
}

/// `then`, with the files `created` the calling thread removes unless a line names them, and
/// the files `left` it records for the removal step (see `Done::Unclaimed`).
fn unclaimed<'w>(
    address: String,
    created: Vec<WrittenFile>,
    left: Vec<WrittenFile>,
    then: Done<'w>,
) -> Done<'w> {
    if created.is_empty() && left.is_empty() {
        return then;
    }
    Done::Unclaimed {
        address,
        created,
        left,
        then: Box::new(then),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailstore::MailboxPath;
    use rezzer_model::{MailAttachment, MailRef};

    /// A copy in a mailbox of `role`, delivered at `delivered`, with the hash `sha`.
    fn copy(role: MailboxRole, delivered: Option<i64>, sha: Option<&str>) -> MailItem {
        let mut item = MailItem::new(
            "k".to_string(),
            MailboxPath(vec!["Inbox".to_string()]),
            role,
            SourceFormat::Mbox,
        );
        item.delivered_utc = delivered;
        item.sha256 = sha.map(str::to_string);
        item
    }

    /// A unit at `address` holding the copies `items` (the first its own).
    fn unit_of(address: &str, items: Vec<MailItem>) -> UnitItem {
        let mut items = items.into_iter();
        let mut own = items.next().unwrap();
        own.others = items
            .enumerate()
            .map(|(n, item)| LevelCopy {
                item,
                at: At::File {
                    dirs: Vec::new(),
                    name: format!("{n}").into(),
                },
                stamp: format!("m:{n}"),
                size: 1,
                source_rel: format!("{address}/{n}"),
            })
            .collect();
        UnitItem {
            address: address.to_string(),
            parent: address.rsplit_once('/').map_or("", |(p, _)| p).to_string(),
            leaf: own.key.clone(),
            source_rel: address.to_string(),
            size: 1,
            stamp: "m:own".to_string(),
            at: At::File {
                dirs: Vec::new(),
                name: "own".into(),
            },
            mail: Some(Box::new(own)),
        }
    }

    /// Review Focus: the received copy, the sent copy with Bcc and the list copy with a footer
    /// (plus a second copy of the list mail in its own mailbox) give one plan in every order of
    /// the units: the received copy is read, three units, four copies, the bytes differ. The
    /// Sent copy's From is the account's.
    #[test]
    fn copies_give_one_document_whatever_the_order() {
        use MailboxRole::{Other, Sent};
        let with = |mut item: MailItem, folder: &str, from: &str, place: &str| {
            item.folder = MailboxPath(vec![folder.to_string()]);
            item.head_from = vec![from.to_string()];
            item.place = place.to_string();
            item
        };
        let inbox = with(copy(Other, Some(100), Some("bb")), "INBOX", "anne@x", "1");
        let sent = with(copy(Sent, None, Some("aa")), "Sent", "Me@X", "2");
        let list = with(copy(Other, Some(200), Some("cc")), "Lists", "anne@x", "3");
        let list_twice = with(copy(Other, Some(300), Some("cc")), "Lists", "anne@x", "4");
        let units = vec![
            unit_of("src/Mail/k", vec![inbox]),
            unit_of("src/Mail/Sent/k", vec![sent]),
            unit_of("src/Mail/Lists/k", vec![list_twice, list]),
        ];
        let setting = vec!["Set@X".to_string()];
        let first = plan_mail(&units, &setting, true);
        assert_eq!(first.primaries["k"], "src/Mail/k");
        assert_eq!(first.members["k"], 0);
        let group = &first.copies["k"];
        assert_eq!((group.count, group.differ), (4, true));
        assert_eq!(group.addresses, ["src/Mail/Lists/k", "src/Mail/Sent/k"]);
        assert_eq!(
            group.signature,
            group_signature(&group.addresses, "src/Mail/k")
        );
        assert_eq!(
            group.folders,
            [
                MailboxPath(vec!["INBOX".to_string()]),
                MailboxPath(vec!["Lists".to_string()]),
                MailboxPath(vec!["Sent".to_string()]),
            ]
        );
        assert_eq!(first.account_addresses, ["me@x", "set@x"]);
        // Every order of the units gives the same plan.
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for order in orders {
            let shuffled: Vec<UnitItem> = order.iter().map(|i| units[*i].clone()).collect();
            assert_eq!(plan_mail(&shuffled, &setting, true), first, "{order:?}");
        }
        // The earlier list copy in its mailbox is chosen there when the INBOX copy goes.
        let plan = plan_mail(&units[1..], &setting, true);
        assert_eq!(plan.primaries["k"], "src/Mail/Lists/k");
        assert_eq!(plan.members["k"], 1);
        let mut u = units[2].clone();
        choose_member(&mut u, 1);
        assert_eq!(u.mail.as_ref().unwrap().delivered_utc, Some(200));
        assert_eq!(u.mail.as_ref().unwrap().others.len(), 1);
        assert_eq!(u.stamp, "m:0");
    }

    /// Copies with equal bytes: the format rank decides before the address, so an `.eml` is
    /// read before an `.emlx` whatever their names.
    #[test]
    fn equal_bytes_take_the_eml_whatever_the_names() {
        let item = |format: SourceFormat| {
            let mut i = copy(MailboxRole::Unknown, Some(1), Some("aa"));
            i.source_format = format;
            i
        };
        for (eml, emlx) in [
            ("src/Box/a.eml", "src/Box/z.emlx"),
            ("src/Box/z.eml", "src/Box/a.emlx"),
        ] {
            let units = vec![
                unit_of(eml, vec![item(SourceFormat::Eml)]),
                unit_of(emlx, vec![item(SourceFormat::Emlx)]),
            ];
            let plan = plan_mail(&units, &[], true);
            assert_eq!(plan.primaries["k"], eml);
            assert!(!plan.copies["k"].differ);
        }
    }

    /// Each step decides alone: the expected primary `a` loses every later step and comes
    /// later by address, so neither a later step nor the walk order can make it first.
    #[test]
    fn primary_order_rule() {
        use MailboxRole::{Other, Sent};
        let first = |a: &MailItem, b: &MailItem| {
            assert_eq!(primary_order(a, b, "z", "a"), Ordering::Less);
            assert_eq!(primary_order(b, a, "a", "z"), Ordering::Greater);
        };
        // 1. Outside a Sent mailbox, although delivered later and with a larger hash.
        first(
            &copy(Other, Some(200), Some("ff")),
            &copy(Sent, Some(100), Some("00")),
        );
        // 2. The earliest delivery, although its hash is larger.
        first(
            &copy(Other, Some(100), Some("ff")),
            &copy(Other, Some(200), Some("00")),
        );
        // A copy without a delivery date comes after one with it.
        first(
            &copy(Other, Some(200), Some("ff")),
            &copy(Other, None, Some("00")),
        );
        // 3. The smallest content hash; a copy without one after those with one.
        first(
            &copy(Other, Some(100), Some("00")),
            &copy(Other, Some(100), Some("ff")),
        );
        first(
            &copy(Other, Some(100), Some("ff")),
            &copy(Other, Some(100), None),
        );
        // 4. The address bytes, only between copies with equal bytes.
        let same = copy(Other, Some(100), Some("aa"));
        assert_eq!(primary_order(&same, &same, "a", "z"), Ordering::Less);
        assert_eq!(primary_order(&same, &same, "z", "a"), Ordering::Greater);
        assert_eq!(primary_order(&same, &same, "a", "a"), Ordering::Equal);
    }

    fn address(n: usize) -> MailAddress {
        MailAddress {
            name: None,
            address: Some(format!("Person{n}@Example.org")),
            group: None,
        }
    }

    #[test]
    fn address_lists_are_capped_and_lowercased() {
        let max = mimeparts::Caps::default().max_list_items;
        let facts = MailFacts {
            key: "k".to_string(),
            from: (0..max + 1).map(address).collect(),
            to: (0..max).map(address).collect(),
            cc: vec![address(max), address(0)],
            in_reply_to: vec![
                MailRef {
                    id: "a@x".to_string(),
                    key: "ka".to_string(),
                },
                MailRef {
                    id: "b@x".to_string(),
                    key: "kb".to_string(),
                },
            ],
            attachments: vec![
                MailAttachment {
                    key: "a1".to_string(),
                    mime: "text/plain".to_string(),
                    ..MailAttachment::default()
                },
                MailAttachment {
                    key: "a1".to_string(),
                    name: Some("later.txt".to_string()),
                    mime: "text/plain".to_string(),
                    ..MailAttachment::default()
                },
                MailAttachment {
                    key: String::new(),
                    name: Some("unread.bin".to_string()),
                    ..MailAttachment::default()
                },
            ],
            ..MailFacts::default()
        };
        let line = mail_line(&facts);
        assert_eq!(line.from.len(), max);
        assert_eq!(line.to.len(), max);
        assert_eq!(line.to[0], "person0@example.org");
        assert!(!line.to.contains(&format!("person{max}@example.org")));
        assert_eq!(line.from[max - 1], format!("person{}@example.org", max - 1));
        assert_eq!(line.replies_to.as_deref(), Some("ka"));
        assert_eq!(
            line.attachments,
            [LineAttachment {
                key: "a1".to_string(),
                name: Some("later.txt".to_string()),
                mime: "text/plain".to_string(),
            }]
        );
        assert_eq!((line.thread, line.utc_seconds), (None, None));
    }

    #[test]
    fn only_a_mail_line_in_its_level_folder_is_an_old_layout() {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_mail::MailReader));
        let line = |outputs: &[&str]| Entry {
            v: Entry::VERSION,
            kind: crate::journal::JournalKind::Unit,
            address: "src/a.eml".to_string(),
            parent: "src".to_string(),
            source: "a.eml".to_string(),
            size: 1,
            stamp: "f:1:1".to_string(),
            sha256: None,
            reader: None,
            settings: String::new(),
            format: Some(FormatId::Eml),
            title: None,
            date: None,
            losses: 0,
            completeness: None,
            outputs: outputs
                .iter()
                .map(|p| crate::journal::Output {
                    path: p.to_string(),
                    sha256: String::new(),
                    size: None,
                })
                .collect(),
            what: None,
            why: None,
            time_cut: false,
            encrypted: false,
            settled: false,
            pending: Vec::new(),
            mail: None,
            seen: None,
        };
        assert!(old_layout(&line(&["src/a.eml.md"]), &registry));
        // A failed mail unit without facts: outputs under mail/ only, or none.
        assert!(!old_layout(&line(&["mail/k.md"]), &registry));
        assert!(!old_layout(&line(&[]), &registry));
        // A mail line is never old.
        let mut with_mail = line(&["src/a.eml.md"]);
        with_mail.mail = Some(MailLine::default());
        assert!(!old_layout(&with_mail, &registry));
        // A build without the mail reader keeps the old line.
        assert!(!old_layout(&line(&["src/a.eml.md"]), &Registry::new()));
        // Another format is never a mail.
        let mut text = line(&["src/a.eml.md"]);
        text.format = Some(FormatId::Text);
        assert!(!old_layout(&text, &registry));
    }
}
