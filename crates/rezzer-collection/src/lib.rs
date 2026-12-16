// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Collections of files: the names a folder run gives its units and levels, the run state
//! (run file, lock and journal) in `<run>/.rezzer/`, the walk and the convert engine.
//!
//! Memory: a ZIP archive's members are unpacked one at a time on the calling thread and
//! handed to the workers. A member up to [`rezzer_detect::IN_MEMORY_MAX`] (64 MiB) is held in
//! memory, a larger one goes to a temporary file in `.rezzer/tmp/`. With `workers` workers a
//! run holds at most `2 * workers + 1` members in memory: one per worker, `workers` in the job
//! queue and one the feeder holds while the queue is full. With 16 workers that is about
//! 2.1 GiB at most, before the readers' own memory.
//!
//! The messages of an mbox file (built with the `mail` feature) are read by position on their
//! worker, as a worker opens and reads a plain mail file: the job holds the message's span, not
//! its bytes, so at most `workers` messages of at most `max_file_bytes` are in memory. The walk
//! closes each mbox after its split; the feeder opens it again (checked to be the file the walk
//! split) when it comes to its first message to read and shares the handle with that mbox's
//! jobs, so at most `2 * workers + 2` mbox handles are open, however many mbox files there are.
//! A message is not spilled to a temporary file: the mail reader holds it in memory anyway.
//!
//! Archives inside archives (up to `max_container_depth` archives deep, the outermost
//! counted) are held in memory while they are walked or fed, each at most
//! `max_nested_container_bytes`: the walker holds at most `max_container_depth - 1` of them
//! plus one member it unpacks to tell whether it is an archive, so at most
//! `max_container_depth` times `max_nested_container_bytes` (1.5 GiB at the defaults), on top
//! of the member bound above. The archives nested in one outermost archive share its
//! `max_container_bytes` total and its `max_container_entries`, counted as lines.

#![forbid(unsafe_code)]

mod engine;
mod error;
mod journal;
mod names;
mod nav;
pub mod overview;
mod pool;
mod progress;
mod state;
mod walk;

#[cfg(feature = "mail")]
pub use engine::mail::{derived_reads, mails_read_again};
pub use engine::{
    ConvertOptions, ConvertSource, RunReport, TestHooks, convert, mbox_handles_most, output_looks,
    plan_run, recorded_hashes,
};

pub use error::ConvertError;
pub use journal::{
    BoundedLoad, Entry, JOURNAL_SYNC_EVERY, JOURNAL_SYNC_LINES, Journal, JournalKind,
    LineAttachment, LinePart, Loaded, MailLine, Output, PartRank, SeenFile, compact, load,
    load_bounded, removals, rewrite, unit_outputs,
};
pub use names::{
    NameError, RESERVED_AT_OUTPUT_ROOT, RESERVED_IN_LEVEL, Sibling, SiblingKind, crystalline_slug,
    level_name, plan_names,
};
pub use nav::{
    JOURNAL_CUT_WHY, ListItem, ListPage, Nav, NavError, Paged, Target, journal_cut_note,
};
pub use pool::default_workers;
pub use progress::{
    Progress, ProgressCell, ProgressLine, ProgressUnit, eta, eta_reading, summary_line,
};
pub use state::{
    FINGERPRINT_LIMITS, FINGERPRINT_SKIPPED_LIMITS, RunFile, RunLock, RunStatus, STATE_DIR,
    SourceKind, Summary, settings_fingerprint,
};
pub use walk::MailItem;
pub use walk::{
    At, Classify, ClassifyMember, ContainerReader, LevelItem, MailboxCheck, MailboxStamp,
    ReadMember, TOTAL_WHY, Total, UnitItem, WalkLoss, WalkOptions, Walked, ZipContainer, ZipPlace,
    file_stamp, member_stamp, message_stamp, stamp_now, walk_folder, walk_folder_mail,
    walk_folder_with,
};
#[cfg(feature = "mail")]
pub use walk::{
    CarriedBox, LevelCopy, MailboxReader, MboxPlace, MboxReader, header_blocks_read, mailbox_stamp,
    mbox_bytes_split, mbox_message_bytes_read, members_unpacked, messages_hashed,
};
