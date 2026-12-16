// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The metadata-only walk of a source: what a run will read, before anything is opened for its
//! content.
//!
//! A walk gives a [`Walked`] list: units (files), levels (folders, the run root and later
//! archives) and losses (entries that are not read, with the reason). The engine diffs the list
//! against the journal and then reads the units. A container format (a folder here, a ZIP or a
//! mailbox later) is one [`ContainerReader`].
//!
//! Addresses: the run root's address is the run leaf; the address of a level or unit is its
//! parent's address, a `/` and its output leaf (see [`crate::plan_names`]). A loss that names an
//! entry which has no output name (a symbolic link, a hidden entry) uses the entry's name, read
//! lossily, as its last segment: it is a label, never an output path.
//!
//! Mailboxes (built with the `mail` feature): a Maildir or an Apple Mail mailbox (`<name>.mbox`)
//! in a folder walk is a mailbox level whose units are its messages, each named by its mail key
//! (see [`MailboxReader`]). A mailbox whose message list did not change since the last run is
//! carried: its message lines stay as the journal has them and no header block is read (see
//! [`MailboxCheck`]). An mbox file is a container of the folder walk, like a ZIP archive: the
//! engine splits it with [`MboxReader`] into a mailbox level, and an mbox whose file stamp did
//! not change is carried whole without being split.
//!
//! Copies of one mail in one mailbox share one unit (its address is the mail key): the walk
//! gives the unit with every copy ([`MailItem::others`]) and chooses none; the engine's copy
//! choice picks the copy that is read, across all mailboxes and folders. The unit's stamp then
//! ends in a copies part (`|c<count>:<hash of the copies' stamps>`), so a copy that comes, goes
//! or changes reads the mail again and its document never names a stale count.

mod folder;
#[cfg(feature = "mail")]
mod mailbox;
mod zip;

use std::ffi::OsString;
use std::io;

use rezzer_limits::{CancelToken, Limits};
use rezzer_pipeline::Meta;

pub use folder::{Classify, walk_folder, walk_folder_mail, walk_folder_with};
#[cfg(feature = "mail")]
pub(crate) use mailbox::{
    BoxWalk, MBOX_MESSAGE_NAME, count_hashed, count_member_unpack, hash_file, loose_hash,
    loose_hash_bytes, loose_item, loose_item_bytes, mbox_file_segment, mbox_message,
    mbox_stamp_hash, single_message, walk_box,
};
#[cfg(feature = "mail")]
pub use mailbox::{
    LevelCopy, MailItem, MailboxReader, MboxReader, header_blocks_read, mailbox_stamp,
    mbox_bytes_split, mbox_message_bytes_read, members_unpacked, messages_hashed,
};
pub(crate) use zip::encrypted_why;
pub use zip::{ClassifyMember, ReadMember, TOTAL_WHY, Total, ZipContainer, ZipPlace, member_stamp};

/// How a unit is found again in its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// A file in a folder tree: the folder names from the walked root down, and the file name,
    /// raw as the file system has them.
    File {
        /// The folders from the root, outermost first.
        dirs: Vec<OsString>,
        /// The file name.
        name: OsString,
    },
    /// A member of an archive found in the walk: the archive's number in its walker and the
    /// member's index in its central directory.
    Member {
        /// The archive's number.
        archive: usize,
        /// The member's index.
        index: usize,
    },
    /// A message file of a Maildir: the folder names from the walked root down to its `cur`
    /// or `new` folder, and the file name with its flags, raw as the file system has them. The
    /// unit's identity is the unique name (the file name before the flags), so the source path
    /// of its line leaves `cur` and `new` and the flags out.
    MailFile {
        /// The folders from the root, outermost first, `cur` or `new` last.
        dirs: Vec<OsString>,
        /// The file name.
        name: OsString,
    },
    /// A message of an mbox file found in the walk: the mbox's number in its walker, and the
    /// message's byte range in the file.
    MboxRange {
        /// The mbox file's number.
        mbox: usize,
        /// The offset of the message's first byte.
        offset: u64,
        /// The length of the message in bytes.
        len: u64,
    },
}

/// What a build without the `mail` feature knows of a mail unit: nothing, so
/// [`UnitItem::mail`] is always `None` there.
#[cfg(not(feature = "mail"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailItem {}

/// A file to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitItem {
    /// The output address: the parent's address, `/` and the leaf.
    pub address: String,
    /// The address of the level that holds the unit.
    pub parent: String,
    /// The output leaf (the unit's name in the output folder).
    pub leaf: String,
    /// The source-relative path, `/`-joined and lossy, for messages.
    pub source_rel: String,
    /// The size in bytes when walked.
    pub size: u64,
    /// The stamp of the file when walked, see [`file_stamp`].
    pub stamp: String,
    /// Where the unit is in its source.
    pub at: At,
    /// The mail facts the walk of a mailbox read from the message's header block; `None` for
    /// any other unit (a mail file in a plain folder included: its read finds them).
    pub mail: Option<Box<MailItem>>,
}

/// A folder (or archive) that becomes a level of the output. The run root is one too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelItem {
    /// The output address; for the run root the run leaf.
    pub address: String,
    /// The address of the level above; `""` for the run root.
    pub parent: String,
    /// The folder's name for headings, read lossily.
    pub title: String,
    /// The source-relative path, `/`-joined and lossy; `""` for the run root.
    pub source_rel: String,
}

/// An entry or a part of a level that is not read, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkLoss {
    /// The entry's address (see the module docs); for a loss of a whole level's rest, the
    /// level's address.
    pub address: String,
    /// The address of the level the line belongs to.
    pub parent: String,
    /// The source-relative path, `/`-joined and lossy.
    pub source_rel: String,
    /// What is not read: `file`, `folder`, `symbolic link`, `special file` or `entries`.
    pub what: String,
    /// The reason, as a short plain phrase.
    pub why: String,
}

/// The result of a walk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Walked {
    /// The files to read, sorted by address bytes.
    pub units: Vec<UnitItem>,
    /// The levels, sorted by address bytes.
    pub levels: Vec<LevelItem>,
    /// What is not read, sorted by address bytes and reason.
    pub losses: Vec<WalkLoss>,
    /// Files or members that are containers of their own (a ZIP archive), planned as levels
    /// next to their siblings: the engine walks each with its [`ContainerReader`]. Sorted by
    /// address bytes for a folder walk, in archive order for an archive's walk.
    pub containers: Vec<UnitItem>,
    /// `false` when the entry limit (`max_container_entries`) ended the walk early: it says
    /// whether the walk saw every entry its settings allow. Other losses (a hidden entry, a
    /// folder too deep, an unreadable folder) are listed in `losses` and do not clear it; an
    /// unreadable one is also in `unknown_levels`.
    pub complete: bool,
    /// A cancel ended the walk early (see [`WalkOptions::cancel`]): what it gives is a part of
    /// the source at most, and a run journals none of it.
    pub cancelled: bool,
    /// Addresses of levels whose contents are unknown because a folder could not be opened or
    /// listed, or an entry in it could not be read (then the level's own address is listed). A
    /// re-run keeps old outputs under these addresses instead of treating them as deleted. Sorted.
    pub unknown_levels: Vec<String>,
    /// The mailboxes whose message list the walk saw whole, each with its stamp (see
    /// [`MailboxCheck`]), walked or carried: a run that ends clean stores each stamp in the
    /// mailbox's level line, so the next run can carry the mailbox. A mailbox cut by the entry
    /// limit or a cancel, or with a part that could not be read, has none. Sorted by address.
    pub mailboxes: Vec<MailboxStamp>,
    /// Where each container file of a folder walk stands in a mail store, should it be an mbox
    /// (the walk does not open it to tell): its mailbox name and account. Empty when the walk
    /// takes every folder as plain ([`WalkOptions::mail_as_files`]). Sorted by address.
    #[cfg(feature = "mail")]
    pub mbox_places: Vec<MboxPlace>,
    /// The plain folders of a folder walk (the run root included, when plain), each with its
    /// mailbox path ([`mailstore::mailbox_path`] of the folders down to it; empty for the run
    /// root): a mail file in one is a mail unit of that mailbox. Empty when the walk takes
    /// every folder as plain ([`WalkOptions::mail_as_files`]). In walk order.
    #[cfg(feature = "mail")]
    pub plain_folders: Vec<(String, mailstore::MailboxPath)>,
    /// The mailboxes (Maildir, Apple Mail) the walk carried, each with what it takes to walk
    /// it after all: the run's copy choice walks one whose mail it must read. Sorted by address.
    #[cfg(feature = "mail")]
    pub carried_boxes: Vec<CarriedBox>,
}

/// A mailbox a folder walk carried (see [`Walked::carried_boxes`]).
#[cfg(feature = "mail")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedBox {
    /// The mailbox level's address.
    pub address: String,
    /// The folder names from the walked root to the mailbox, outermost first.
    pub dirs: Vec<OsString>,
    /// The mailbox's name.
    pub path: mailstore::MailboxPath,
    /// An Apple Mail mailbox (else a Maildir).
    pub apple: bool,
    /// The account the layout shows (Apple Mail).
    pub account: Option<String>,
}

/// Where a container file found by a folder walk stands in a mail store, for an mbox file (see
/// [`Walked::mbox_places`]).
#[cfg(feature = "mail")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MboxPlace {
    /// The container's address.
    pub address: String,
    /// The mailbox name of the file: the folders above it as [`mailstore::mailbox_path`] names
    /// them and the file name without `.mbox`; empty when it is not known.
    pub path: mailstore::MailboxPath,
    /// The account folder the store layout shows (Thunderbird's `Mail/<server>/`); `None`
    /// wherever the layout shows none.
    pub account: Option<String>,
}

/// The stamp of a mailbox's message list (see [`Walked::mailboxes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxStamp {
    /// The mailbox level's address.
    pub address: String,
    /// The stamp: `b:` and a hash of every entry the walk listed in the mailbox's message
    /// folders (name, size, modification time), `:h` added when hidden entries were walked.
    pub stamp: String,
    /// The walk carried the mailbox: it read no header block and gave none of its message
    /// lines.
    pub carried: bool,
}

/// Asked once per mailbox whose message list the walk saw whole, with the mailbox level's
/// address and the stamp of that list: `Some(leaves)` when the journal holds the mailbox at this
/// stamp, unchanged (the run takes its message lines over as they are, and `leaves` are the
/// output leaves of its message units, which no other entry of the level may take); `None` to
/// walk the mailbox's messages.
pub type MailboxCheck<'c> = dyn FnMut(&str, &str) -> Option<Vec<String>> + 'c;

/// The reason of a hidden entry's not-read line.
pub(crate) const HIDDEN_WHY: &str = "hidden, not read; use --include-hidden";

/// What a walk may do.
#[derive(Debug, Clone, Default)]
pub struct WalkOptions {
    /// Walk hidden entries (a name that starts with `.`) too.
    pub include_hidden: bool,
    /// Device and inode of the output folder: a folder with this identity is left out with one
    /// not-read line ("the output folder, not read as source"), so a run does not read its own
    /// output. A folder that holds a Rezzer run (`.rezzer/run.json`) is left out the same way.
    pub skip: Option<(u64, u64)>,
    /// The request has a password. ZIP member passwords are not supported, so an encrypted
    /// member's reason then says so instead of "no password given".
    pub password_given: bool,
    /// Looked at per folder and per archive member: once it is set the walk ends at once and
    /// says so in [`Walked::cancelled`], so a stop is obeyed during the walk of a large tree.
    pub cancel: Option<CancelToken>,
    /// Walk a mail folder (a Maildir) as a plain folder of files. A run sets it when its
    /// pipeline has no mail reader, so no message becomes a mail unit nobody can read. Without
    /// the `mail` feature every folder is plain anyway.
    pub mail_as_files: bool,
    /// The Apple Mail message files a journal line recorded with the hash of their message
    /// (`Entry::seen`), by source-relative path: the file stamp and the hash. The walk takes
    /// the hash of a file found at that stamp over instead of hashing it again.
    pub seen_files: std::sync::Arc<std::collections::BTreeMap<String, (String, String)>>,
}

impl WalkOptions {
    /// Whether the walk was told to stop.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
    }
}

/// The stamp of a file at walk time: `f:<size>:<modified_ns>`. A re-run reads a unit again when
/// its stamp changed.
pub fn file_stamp(meta: &Meta) -> String {
    format!("f:{}:{}", meta.size, meta.modified_ns)
}

/// The stamp of a Maildir message at walk time: `m:<size>:<modified_ns>`, as [`file_stamp`]
/// but marked as a message of a mailbox's walk, so the lines a carried mailbox takes over are
/// told apart from the lines of plain files next to its messages.
pub fn message_stamp(meta: &Meta) -> String {
    format!("m:{}:{}", meta.size, meta.modified_ns)
}

/// The mark that starts the copies part of a unit's stamp (see the module docs).
pub(crate) const COPIES_MARK: char = '|';

/// `stamp` without its copies part.
pub(crate) fn stamp_base(stamp: &str) -> &str {
    stamp.split(COPIES_MARK).next().unwrap_or(stamp)
}

/// How many copies of its mail the unit of `stamp` holds in its mailbox: the count of its copies
/// part (`|c<count>:`), else 1.
pub(crate) fn stamp_copies(stamp: &str) -> u64 {
    stamp[stamp_base(stamp).len()..]
        .strip_prefix(COPIES_MARK)
        .and_then(|part| part.strip_prefix('c'))
        .and_then(|part| part.split_once(':'))
        .and_then(|(count, _)| count.parse().ok())
        .unwrap_or(1)
}

/// The stamp `meta` gives a file in the form of `stamp` (a file stamp or a Maildir message
/// stamp, with the copies part `stamp` has), to check that a unit's file is the one the walk
/// saw. `None` for a content stamp (`e:`, an `.emlx` message's hash; `m:` and a hash, an mbox
/// message), which the metadata cannot tell: the read checks it.
pub fn stamp_now(stamp: &str, meta: &Meta) -> Option<String> {
    let base = stamp_base(stamp);
    let copies = &stamp[base.len()..];
    if base.starts_with("e:") {
        None
    } else if let Some(rest) = base.strip_prefix("m:") {
        // A Maildir message stamp is `m:<size>:<time>`, an mbox message's `m:<hash>`.
        rest.contains(':')
            .then(|| format!("{}{copies}", message_stamp(meta)))
    } else {
        Some(format!("{}{copies}", file_stamp(meta)))
    }
}

/// A way to walk one kind of container (a folder, a ZIP, a mailbox).
///
/// The walk lists what a container holds from its own directory, before any member is read.
/// Nothing here assumes that a path is unique inside the container or that members can be
/// read in any order: a reader whose format guarantees either keeps that rule to itself.
pub trait ContainerReader {
    /// A short name of the container kind.
    fn id(&self) -> &'static str;

    /// Lists the container's units, levels and losses under `run_address`, without reading
    /// any content.
    fn walk(&self, run_address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked>;
}
