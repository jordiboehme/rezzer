// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The convert engine: plan the run folder, walk the source, diff the walk against the
//! journal, read what changed and journal every unit, level and not-read entry.
//!
//! A re-run and a resume are the same: a unit whose journal line matches its walk stamp, the
//! settings fingerprint and the current reader is not opened again; every other unit is read.
//!
//! Journal keys: units and levels use their output address. A not-read line of the walk uses
//! `<level address>//<entry name>` (an empty name for a loss of the level's rest), so it never
//! takes the key of a level or unit: an output address has no empty segment. A not-read line
//! of a unit that changed after the walk uses the unit's address, because it replaces what
//! the journal said about that unit.
//!
//! The end of a run, in this order: the journal lines the walk no longer gives are dropped
//! (never one at or under a level whose contents are unknown), the overviews and not-read
//! pages are written (see [`crate::overview`]) and named as outputs of their level lines, the
//! outputs no line names any more are moved into `.rezzer/removed/` (see [`removal`]), and the
//! journal is compacted. The overviews are named before the removal step looks, so it never
//! moves a fresh one. They are written whenever the walk ran, also when the run stopped or the
//! walk was cut: then each one starts with `rezzer_render::LABEL_NOT_FINISHED`. Dropping and removing happen only when the walk
//! saw every entry and the run ended without a stop. A line that stops naming an output names
//! it in its `pending` list instead, so a run that ends early leaves it to the next one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use rezzer_detect::{IN_MEMORY_MAX, OpenError};
use rezzer_limits::Clock;
use rezzer_model::{Completeness, Detection, FormatId, LossReason, Registry};
use rezzer_pipeline::{
    ATTACHMENT_DIR, EntryKind, Folder, MAIL_DIR, Pipeline, REFUSED_OUTPUT_NAMES, Request, Written,
    WrittenFile, file_meta, folder_stem, is_plain_component, parts_folder, refused_output_message,
};
use rezzer_render::{Link, UnitMeta};
use sha2::{Digest, Sha256};

use crate::error::ConvertError;
use crate::journal::{
    Entry, Journal, JournalKind, Output, compact, load_bounded, rewrite, unit_outputs,
};
use crate::names::{
    RESERVED_AT_OUTPUT_ROOT, Sibling, SiblingKind, keys, plan_names, settle_run_leaf,
};
use crate::overview::{self, OVERVIEW_FILE, Pages, is_removed_marker};
use crate::pool::{self, Feed};
use crate::progress::ProgressCell;
use crate::state::{
    RunFile, RunLock, RunStatus, STATE_DIR, SourceKind, Summary, is_run_state, settings_fingerprint,
};
use crate::walk::{
    At, HIDDEN_WHY, LevelItem, ReadMember, TOTAL_WHY, Total, UnitItem, WalkLoss, WalkOptions,
    Walked, ZipPlace, file_stamp, member_stamp, stamp_now, walk_folder_mail,
};

use archive::{Archive, Member, OpenFail, Origin, Payload, Top, Unpacked};

mod archive;
#[cfg(feature = "mail")]
pub(crate) mod mail;
mod removal;

pub use removal::recorded_hashes;

/// The run's message when the walk was cut by the entry limit.
const CUT_WALK_NOTE: &str = "the walk stopped at the entry limit (max_container_entries), so \
                             nothing was removed: a file the walk did not reach may still be there";

/// What a run converts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertSource {
    /// A folder, a ZIP archive or (with the `mail` feature and a mail reader) an mbox mailbox
    /// on disk. Another file gives [`ConvertError::NotAContainer`].
    Path(PathBuf),
    /// A ZIP archive sent inline (Q12), with its name. Bytes that are not a ZIP archive give
    /// [`ConvertError::NotAContainer`].
    Bytes {
        /// The archive's name, as the sender gave it.
        name: String,
        /// The archive's bytes.
        bytes: Vec<u8>,
    },
}

/// A test hook that is given a unit address or an event.
#[doc(hidden)]
pub type Hook = Arc<dyn Fn(&str) + Send + Sync>;

/// A test hook that is given a unit address and may give an error text back.
#[doc(hidden)]
pub type ErrorHook = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Hooks for tests. Not a stable interface.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct TestHooks {
    /// Called with a unit's address right before its file is opened, on the worker that
    /// reads it.
    pub before_read: Option<Hook>,
    /// The largest archive member held in memory; a larger one is unpacked into a temporary
    /// file. `None` is [`rezzer_detect::IN_MEMORY_MAX`].
    pub member_in_memory_max: Option<u64>,
    /// Called with `sync <folder path>` after each folder sync of a unit's outputs,
    /// `synced <address>` once a unit's outputs are all synced (on the worker that read it) and
    /// `append <address>` after each journal line of a unit, `remove <output path>` after each
    /// move into `.rezzer/removed/`, `compact` right before the end's compaction,
    /// `hash <run leaf>` right before a ZIP source is hashed, `classify <path>` when the
    /// walk looks at a file or archive member (its path under the run) and
    /// `journal <run> <lines read>` after the removal step read another run's journal, so a
    /// test sees their order.
    pub events: Option<Hook>,
    /// Called with the planned run leaf after the plan and before the lock, so a test can
    /// change the output in between.
    pub after_plan: Option<Hook>,
    /// Called with the leaf after a moved run folder's lock was released and before the
    /// attempt's empty run folder is removed, so a test can try to take that lock.
    pub after_unlock: Option<Hook>,
    /// Called with a unit's address inside the guarded read, right after `run_into` returned,
    /// so a test can make a read panic after it placed its files.
    pub after_run_into: Option<Hook>,
    /// Called with a unit's address after its file was opened and checked, in place of
    /// reading it: `Some(error)` makes the read of the open file fail with that I/O error
    /// (`OpenError::Io`), as a bad sector or a file that grew while read would. The hook may
    /// change the file first.
    pub open_error: Option<ErrorHook>,
    /// Called with an archive's address when it is opened: `Some(error)` makes every read of
    /// the archive's bytes fail with that I/O error, as a bad sector would.
    pub archive_read_error: Option<ErrorHook>,
    /// Called with a member's unit address right before it is unpacked: `Some(error)` makes
    /// the reads of its archive's bytes fail with that I/O error during that unpack.
    pub member_read_error: Option<ErrorHook>,
    /// Called with a nested archive's address when it is unpacked from its parent:
    /// `Some(error)` makes the reads of the parent's bytes fail with that I/O error during
    /// that unpack.
    pub nested_read_error: Option<ErrorHook>,
    /// Makes the end of a run see a file system that gives no file identity (inode 0), as
    /// some Windows file systems do.
    pub no_file_identity: bool,
    /// Called with the key of each journal line the run is about to append for a unit, level
    /// or walk loss: `Some(error)` makes that append fail with it, as a full disk would.
    pub journal_error: Option<ErrorHook>,
    /// Called with a mail unit's address, the output root and the files its read wrote (paths
    /// relative to the root), right after the read: a test can add a file the read did not
    /// write, as a read that wrote elsewhere would.
    pub mail_written: Option<MailWrittenHook>,
}

/// A test hook that sees, and may change, the files a mail unit's read wrote.
#[doc(hidden)]
pub type MailWrittenHook = Arc<dyn Fn(&str, &Path, &mut Vec<WrittenFile>) + Send + Sync>;

/// The options of one run.
pub struct ConvertOptions {
    /// What to convert.
    pub source: ConvertSource,
    /// The output root; the run folder is made in it.
    pub output: PathBuf,
    /// How to read. `cancel` stops the run; `output_dir` is ignored.
    pub request: Request,
    /// How many units are read at once, each on its own worker thread; 0 counts as 1. See
    /// [`default_workers`](crate::default_workers). The output does not depend on it. A run
    /// holds at most `2 * workers + 1` archive members in memory, each at most
    /// [`rezzer_detect::IN_MEMORY_MAX`] (see the crate docs).
    pub workers: usize,
    /// Walk entries whose name starts with `.` too.
    pub include_hidden: bool,
    /// Where the run reports how far it is.
    pub progress: Arc<ProgressCell>,
    /// Hooks for tests.
    #[doc(hidden)]
    pub hooks: TestHooks,
}

/// What a run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The run folder.
    pub run_dir: PathBuf,
    /// The run's address (the run folder's leaf).
    pub address: String,
    /// The counts of this run.
    pub summary: Summary,
    /// How the run ended.
    pub status: RunStatus,
    /// What the run has to say: why it stopped, or why it removed nothing or not all (also
    /// stored in `run.json`).
    pub message: Option<String>,
    /// Archive members that were unpacked into a temporary file because they are larger than
    /// the in-memory cut.
    pub spills: u64,
}

/// What a run's source is.
enum Form {
    /// A folder.
    Folder,
    /// A ZIP file, open from the plan on.
    ZipFile(std::fs::File),
    /// A ZIP archive sent inline.
    ZipBytes(Arc<[u8]>),
    /// An mbox file (built with the `mail` feature): the run's own mailbox level. The run opens
    /// its folder and reads the file from there, as a folder walk reads an mbox in it.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    Mbox,
}

/// What [`plan`] finds without writing anything.
struct Plan {
    /// The canonical source folder or file; for bytes `data:<name>`.
    source: PathBuf,
    /// The source as `run.json` names it.
    source_text: String,
    form: Form,
    /// The source folder's name.
    name: OsString,
    /// The leaf [`plan_names`] gives, before it is settled next to the output's entries.
    planned: String,
    /// The run folder's leaf, which is the run's address.
    leaf: String,
}

/// Plans a run without writing anything: checks the source and the output folder's own name
/// and plans the run folder's leaf next to the folders already in the output. Returns the run
/// address (the run leaf). [`convert`] makes the same plan; it also refuses an mbox source
/// when its pipeline has no mail reader, which this plan cannot see.
pub fn plan_run(source: &ConvertSource, output: &Path) -> Result<String, ConvertError> {
    Ok(plan(source, output, true)?.leaf)
}

/// The plan of a run. `mail`: an mbox file is a source (the run reads mail); else it is one
/// file, [`ConvertError::NotAContainer`].
fn plan(source: &ConvertSource, output: &Path, mail: bool) -> Result<Plan, ConvertError> {
    let (canonical, form, name, source_text) = match source {
        ConvertSource::Bytes { name, bytes } => {
            // Detected as a file is: an office document or any other file is no collection.
            if rezzer_detect::detect(name, bytes).0 != FormatId::Zip {
                return Err(ConvertError::NotAContainer(PathBuf::from(name)));
            }
            check_output_name(output)?;
            let leaf = name.rsplit(['/', '\\']).next().unwrap_or_default();
            if matches!(leaf, "" | "." | "..") {
                return Err(ConvertError::Source(format!(
                    "the archive name {} gives no name to its run folder",
                    name.escape_debug()
                )));
            }
            let text = format!("data:{name}");
            (
                PathBuf::from(&text),
                Form::ZipBytes(Arc::from(bytes.as_slice())),
                OsString::from(leaf),
                text,
            )
        }
        ConvertSource::Path(given) => {
            let canonical = std::fs::canonicalize(given)
                .map(rezzer_pipeline::strip_verbatim)
                .map_err(|e| {
                    ConvertError::Source(format!("cannot open {}: {e}", given.display()))
                })?;
            let meta = std::fs::metadata(&canonical).map_err(|e| {
                ConvertError::Source(format!("cannot open {}: {e}", given.display()))
            })?;
            let form = if meta.is_file() {
                match open_zip(&canonical) {
                    Ok(Some(file)) => Form::ZipFile(file),
                    Ok(None) if mail && is_mbox_path(&canonical) => Form::Mbox,
                    Ok(None) => return Err(ConvertError::NotAContainer(given.clone())),
                    Err(e) => {
                        return Err(ConvertError::Source(format!(
                            "cannot open {}: {e}",
                            given.display()
                        )));
                    }
                }
            } else if meta.is_dir() {
                Form::Folder
            } else {
                return Err(ConvertError::Source(format!(
                    "{} is not a folder",
                    given.display()
                )));
            };
            check_output_name(output)?;
            let Some(name) = canonical.file_name().map(OsStr::to_os_string) else {
                return Err(ConvertError::Source(format!(
                    "{} has no name to give its run folder; convert a folder inside it",
                    given.display()
                )));
            };
            let text = canonical.to_string_lossy().into_owned();
            (canonical, form, name, text)
        }
    };
    let sibling = Sibling {
        name: name.clone(),
        kind: SiblingKind::Level,
    };
    let planned = plan_names(&[sibling], RESERVED_AT_OUTPUT_ROOT)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?
        .remove(0);
    let existing: Vec<OsString> = match Folder::open(output) {
        Ok(Some(root)) => root
            .entries()
            .map_err(|e| ConvertError::Write(format!("cannot list {}: {e}", output.display())))?
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        Ok(None) => Vec::new(),
        Err(e) => {
            return Err(ConvertError::Write(format!(
                "cannot open {}: {e}",
                output.display()
            )));
        }
    };
    let leaf = settle_run_leaf(planned.clone(), &name, &existing)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?;
    if !matches!(form, Form::ZipBytes(_)) {
        check_run_folder(&canonical, output, &leaf)?;
    }
    Ok(Plan {
        source: canonical,
        source_text,
        form,
        name,
        planned,
        leaf,
    })
}

/// Refuses a run folder that is the source itself (`rezzer convert docs -o .`) or a folder of
/// the source that is not a run folder yet (`rezzer convert . -o .` with a source folder named
/// like the run leaf): Rezzer never writes into its source. A run folder inside the source that
/// Rezzer made (its `.rezzer/` is Rezzer's, see [`is_run_state`]; also a first run that stopped
/// before it stored `run.json`) is fine, the walk skips it. [`convert`] checks the first
/// case again by identity, after the folder is open.
fn check_run_folder(source: &Path, output: &Path, leaf: &str) -> Result<(), ConvertError> {
    let Ok(run) = std::fs::canonicalize(output.join(leaf)).map(rezzer_pipeline::strip_verbatim)
    else {
        return Ok(());
    };
    if run == source {
        return Err(same_as_source(&run));
    }
    let ours = || {
        Folder::open(&run)
            .ok()
            .flatten()
            .and_then(|folder| folder.sub(STATE_DIR, false).ok())
            .is_some_and(|state| is_run_state(&state))
    };
    if run.starts_with(source) && !ours() {
        return Err(ConvertError::OutputName(format!(
            "the run folder {} is a folder of the source {}; Rezzer does not write into its \
             source, give another output folder",
            run.display(),
            source.display()
        )));
    }
    Ok(())
}

fn same_as_source(run: &Path) -> ConvertError {
    ConvertError::OutputName(format!(
        "the run folder {} would be the source folder itself; Rezzer does not write into its \
         source, give an output folder outside it",
        run.display()
    ))
}

/// The stamp a container's level line stores: the file stamp, and `:h` when hidden entries
/// were walked. Whether hidden members are read is no setting of the fingerprint (a folder is
/// walked again on every run anyway), so it is part of what an unchanged container means.
fn container_stamp(file_stamp: &str, include_hidden: bool) -> String {
    if include_hidden {
        format!("{file_stamp}:h")
    } else {
        file_stamp.to_string()
    }
}

/// What the not-read line of an archive that is not read names.
const ARCHIVE_WHAT: &str = "archive";

/// What the archives nested in one outermost archive share: the total, and the lines (units,
/// levels and not-read lines) they may still give, out of `max_container_entries`. Lines are
/// counted, not directory entries, so an archive skipped as unchanged spends what it spent
/// before: its lines.
struct Shared {
    total: Total,
    lines_left: u64,
    /// Nested archives that could not be read in this run (an I/O error, a change while
    /// read): the archives around them keep no stamp, so the next run walks them again.
    unreadable: Vec<String>,
}

/// Makes `archive` one not-read line of its parent level (for the run's own archive, the
/// line of its own level, which it keeps), with its contents unknown: its old member lines
/// and outputs stay, and it is tried again on the next run.
fn lose_archive(archive: &Archive, fail: OpenFail, shared: &mut Shared, walked: &mut Walked) {
    let top = matches!(archive.from, Origin::Top);
    let parent = if top {
        walked.levels.push(LevelItem {
            address: archive.address.clone(),
            parent: String::new(),
            title: archive.place.title.clone(),
            source_rel: String::new(),
        });
        archive.address.clone()
    } else {
        archive.place.parent.clone()
    };
    walked.unknown_levels.push(archive.address.clone());
    walked.losses.push(WalkLoss {
        address: archive.address.clone(),
        parent,
        source_rel: archive.place.source_rel.clone(),
        what: ARCHIVE_WHAT.to_string(),
        why: fail.why(),
    });
    // The line counts as the lines a fresh walk gives, so a carried parent matches it.
    shared.lines_left = shared.lines_left.saturating_sub(1);
}

/// Whether the member `info` (source-relative path `rel`) of an archive is a ZIP archive of its
/// own, to walk as a nested level. The journal answers for a member at the same stamp. Else
/// the member's first bytes must start like a ZIP archive, it must be at most
/// `max_nested_container_bytes` (a larger one is read as a unit, and its read says which limit
/// it passed), and it is unpacked and detected as a plain ZIP archive (an office file inside
/// is one document).
fn is_nested_zip(
    ctx: &Ctx<'_>,
    known: &HashMap<String, (JournalKind, String)>,
    hidden: bool,
    info: &zipguard::EntryInfo,
    rel: &str,
    read: &mut ReadMember<'_>,
) -> (bool, Option<Vec<u8>>) {
    let stamp = member_stamp(info);
    if let Some((kind, was)) = known.get(rel) {
        match kind {
            JournalKind::Level if *was == container_stamp(&stamp, hidden) => return (true, None),
            // A unit, or a member whose read settled it as not read (see `Done::Settled`).
            JournalKind::Unit | JournalKind::NotRead if *was == stamp => return (false, None),
            _ => {}
        }
    }
    let limits = &ctx.pipeline.config().limits;
    // The rule: a member past the nested limit is never unpacked to detect it. If it is an
    // archive, its read says so with the limit, and that line is settled (`Done::Settled`).
    if info.size > limits.max_nested_container_bytes {
        return (false, None);
    }
    let caps = zipguard::Caps {
        max_entry_bytes: info.size,
        max_ratio: u64::from(limits.max_ratio),
        remaining_total: u64::MAX,
    };
    let mut head = Head(Vec::new());
    let _ = read(&mut head, caps);
    if head.0 != *b"PK\x03\x04" && head.0 != *b"PK\x05\x06" {
        return (false, None);
    }
    ctx.event(|| format!("detect {rel}"));
    let mut bytes = Vec::new();
    if read(&mut bytes, caps).is_err() {
        return (false, None);
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if ctx.pipeline.detect_bytes(name, &bytes).0 == FormatId::Zip {
        (true, Some(bytes))
    } else {
        (false, None)
    }
}

/// Takes the first four bytes of a member and then refuses more, so only the start of the
/// member is unpacked.
struct Head(Vec<u8>);

impl std::io::Write for Head {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let room = 4 - self.0.len();
        if room == 0 {
            return Err(io::Error::other("enough"));
        }
        let take = room.min(data.len());
        self.0.extend_from_slice(&data[..take]);
        Ok(take)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How far from its end a file is searched for a ZIP end record when it does not start like a
/// ZIP archive: the record is 22 bytes and its comment at most 65535, so it starts within the
/// last 65557 bytes. A file with bytes in front of an archive (a self-extracting program) is
/// found this way, so it becomes a not-read line that says why, not a failed read.
const END_RECORD_TAIL: u64 = 22 + 65_535;

/// Whether `file` may be a ZIP archive: it starts like one (a local header or an empty
/// archive's end record) or holds a ZIP end record in the last [`END_RECORD_TAIL`] bytes, the
/// window an end record must start in. Only those bytes are read. Detection then decides (see
/// [`is_zip_file`]): an office file, an EPUB, a 3MF and the like are ZIP files too, but one
/// document each. An archive behind other bytes is a container too: [`zipguard::SeekArchive`]
/// then refuses it, and its not-read line says why.
fn may_be_zip(file: &std::fs::File) -> io::Result<bool> {
    use std::io::{Seek, SeekFrom};
    let mut head = [0u8; 4];
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    if reader.read_exact(&mut head).is_err() {
        return Ok(false);
    }
    if head != *b"PK\x03\x04" && head != *b"PK\x05\x06" {
        let len = file.metadata()?.len();
        let start = len.saturating_sub(END_RECORD_TAIL);
        let mut tail = Vec::new();
        reader.seek(SeekFrom::Start(start))?;
        reader.take(END_RECORD_TAIL).read_to_end(&mut tail)?;
        if !tail.windows(4).any(|w| w == b"PK\x05\x06") {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The message of the mbox unit `item` at `span`, read by position, without its separator
/// line and unquoted; it must have the hash of the walk's stamp. The error is the not-read
/// reason.
#[cfg(feature = "mail")]
fn mbox_read(item: &UnitItem, span: &MboxSpan) -> Result<Vec<u8>, String> {
    let bytes = crate::walk::mbox_message(&span.file.file, span.offset, span.len).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            changed("the file is shorter")
        } else {
            format!("could not be read: {}", reason(&e))
        }
    })?;
    let walked = crate::walk::mbox_stamp_hash(crate::walk::stamp_base(&item.stamp));
    if walked != Some(hex(&Sha256::digest(&bytes)).as_str()) {
        return Err(changed("the message changed"));
    }
    Ok(bytes)
}

/// Whether `file` starts like an mbox (with `From `, after a UTF-8 byte order mark if it has
/// one), so only such a file is opened further to tell whether it is one.
fn starts_like_mbox(file: &std::fs::File) -> io::Result<bool> {
    use std::io::{Seek, SeekFrom};
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let mut head = Vec::with_capacity(8);
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    reader.take(8).read_to_end(&mut head)?;
    let head = head.strip_prefix(BOM).unwrap_or(&head);
    Ok(head.starts_with(b"From "))
}

/// The suffix of Thunderbird's index (summary) file next to an mbox: `<mbox>.msf`.
#[cfg(feature = "mail")]
const MSF_SUFFIX: &str = ".msf";

/// What a source mbox's level stamp ends with while its `.msf` index is next to it.
#[cfg(feature = "mail")]
const MSF_STAMP: &str = ":msf";

/// The not-read reason of the Thunderbird index of the mbox named `mailbox` (its file name, no
/// path, so a source mbox's index never names a folder outside the run).
#[cfg(feature = "mail")]
fn msf_why(mailbox: &str) -> String {
    format!("Thunderbird index of mailbox {mailbox}, not read")
}

/// Makes each unit of `walked` that is the index of an mbox level next to it (`<stem>.msf`,
/// the suffix in any case, whose `<stem>` source path is in `mbox_rels`) a not-read line: it
/// holds no mail, only Thunderbird's summary of the mailbox. An index with no mbox level next
/// to it stays a file unit.
#[cfg(feature = "mail")]
fn msf_losses(walked: &mut Walked, mbox_rels: &HashSet<String>) {
    if mbox_rels.is_empty() {
        return;
    }
    let mut lost = Vec::new();
    walked.units.retain(|u| {
        let cut = u.source_rel.len().saturating_sub(MSF_SUFFIX.len());
        let stem = u
            .source_rel
            .get(cut..)
            .filter(|tail| tail.eq_ignore_ascii_case(MSF_SUFFIX))
            .and_then(|_| u.source_rel.get(..cut))
            .filter(|stem| mbox_rels.contains(*stem));
        let Some(stem) = stem else {
            return true;
        };
        let mailbox = stem.rsplit('/').next().unwrap_or(stem);
        lost.push(WalkLoss {
            address: u.address.clone(),
            parent: u.parent.clone(),
            source_rel: u.source_rel.clone(),
            what: "file".to_string(),
            why: msf_why(mailbox),
        });
        false
    });
    walked.losses.extend(lost);
}

/// Whether `file` (named `name`) is an mbox by the run's rule: it starts like one, then
/// `detect` (the pipeline's detection, or the default one where no pipeline is at hand) says
/// so. The source and the folder walk ask the same question, so one file is an mbox in both.
#[cfg(feature = "mail")]
fn is_mbox_file(
    file: &std::fs::File,
    detect: impl FnOnce(&std::fs::File) -> io::Result<FormatId>,
) -> io::Result<bool> {
    Ok(starts_like_mbox(file)? && detect(file)? == FormatId::Mbox)
}

/// Whether the file at `path` is an mbox ([`is_mbox_file`] with the default detection); never
/// without the `mail` feature, where an mbox file stays one file.
#[cfg(feature = "mail")]
fn is_mbox_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::File::open(path).is_ok_and(|file| {
        is_mbox_file(&file, |f| rezzer_detect::detect_file(f, &name).map(|d| d.0)).unwrap_or(false)
    })
}

#[cfg(not(feature = "mail"))]
fn is_mbox_path(_: &Path) -> bool {
    false
}

/// Whether `file` is a plain ZIP archive: [`may_be_zip`], then detected as one.
fn is_zip_file(file: &std::fs::File, name: &str) -> io::Result<bool> {
    Ok(may_be_zip(file)? && rezzer_detect::detect_file(file, name)?.0 == FormatId::Zip)
}

/// Opens the file at `path` read-only and gives it when it is a ZIP archive (see
/// [`is_zip_file`]).
fn open_zip(path: &Path) -> io::Result<Option<std::fs::File>> {
    let file = std::fs::File::open(path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(is_zip_file(&file, &name)?.then_some(file))
}

/// The answer to an append after an append of the same run failed.
const JOURNAL_BROKEN: &str = "cannot write the journal: an earlier write of this run failed";

/// The note of a run whose journal append failed (see [`Run::journal_broken`]).
const JOURNAL_BROKEN_PAGES: &str = "no overview or not-read page was written, as a journal write \
     failed; they stay as the last run left them, and the next run writes them";

/// The SHA-256 (lower case hex) of everything in `file`, read once from its start. `cancel` is
/// looked at before each block: a stop ends the hash with [`io::ErrorKind::Interrupted`].
fn hash_file(file: &std::fs::File, cancel: &rezzer_limits::CancelToken) -> io::Result<String> {
    use std::io::{Seek, SeekFrom};
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Refuses an output folder named `mail` or `attachment` in any case or form (Q14): the import
/// of an output folder strips a leading permalink segment equal to its name, and the mail
/// design keeps these for its own folders ([`REFUSED_OUTPUT_NAMES`]).
fn check_output_name(output: &Path) -> Result<(), ConvertError> {
    let name = std::fs::canonicalize(output)
        .ok()
        .and_then(|c| c.file_name().map(OsStr::to_os_string))
        .or_else(|| {
            std::path::absolute(output)
                .ok()
                .and_then(|a| a.file_name().map(OsStr::to_os_string))
        });
    let Some(name) = name else {
        return Ok(());
    };
    let text = name.to_string_lossy();
    if keys(&text)
        .iter()
        .any(|k| REFUSED_OUTPUT_NAMES.contains(&k.as_str()))
    {
        return Err(ConvertError::OutputName(refused_output_message(
            &output.display().to_string(),
        )));
    }
    Ok(())
}

/// `<id>@<version>` of the reader `registry` has for `format`.
fn reader_of(registry: &Registry, format: FormatId) -> Option<String> {
    registry
        .for_format(format)
        .map(|r| format!("{}@{}", r.id(), r.version()))
}

/// Whether the journal's line for `item` still holds: the same stamp and settings, the same
/// reader for its format, and a read that is not to be made again (see [`read_again`]).
fn unchanged(
    entry: Option<&Entry>,
    item: &UnitItem,
    settings: &str,
    registry: &Registry,
    password: bool,
    out_root: &Folder,
) -> bool {
    let Some(e) = entry else {
        return false;
    };
    e.kind == JournalKind::Unit
        && e.stamp == item.stamp
        && line_stands(e, settings, registry, password, out_root)
}

/// Whether the unit line `e` still stands, its source aside: it was read with `settings`, no
/// reason reads it again ([`read_again`]: its reader changed, a time stop cut it, a password)
/// and its outputs are there ([`outputs_there`]). The one check behind [`unchanged`], the
/// walk's text units that are read again and the carry of a mailbox's message lines.
fn line_stands(
    e: &Entry,
    settings: &str,
    registry: &Registry,
    password: bool,
    out_root: &Folder,
) -> bool {
    e.settings == settings && !read_again(e, registry, password) && outputs_there(out_root, e)
}

/// Whether no output the line `e` names is known to be gone from `out_root`. A unit whose
/// output is gone (moved or deleted by mistake: its folder or the name is not there) is read
/// again, so the file is written back. Where the output cannot be looked at (a folder on the
/// way is a link, or cannot be opened) or is something else now, nothing is known and the
/// unit stays as it is: a read would not write there either, and the removal step says so.
/// The work is one look per output of each unchanged unit.
fn outputs_there(out_root: &Folder, e: &Entry) -> bool {
    count_output_look();
    e.outputs.iter().all(|o| {
        let parts: Vec<&str> = o.path.split('/').collect();
        let Some((name, dirs)) = parts.split_last() else {
            return true;
        };
        let mut folder: Option<Folder> = None;
        for d in dirs {
            match folder.as_ref().unwrap_or(out_root).sub(d, false) {
                Ok(next) => folder = Some(next),
                Err(err) if err.kind() == io::ErrorKind::NotFound => return false,
                Err(_) => return true,
            }
        }
        !matches!(
            folder.as_ref().unwrap_or(out_root).kind(OsStr::new(name)),
            Ok(None)
        )
    })
}

#[cfg(debug_assertions)]
thread_local! {
    static OUTPUT_LOOKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one look of [`outputs_there`] on this thread.
fn count_output_look() {
    #[cfg(debug_assertions)]
    OUTPUT_LOOKS.with(|n| n.set(n.get().saturating_add(1)));
}

/// How many unit lines the runs of this thread looked at for their outputs so far (one look
/// per line, whatever its outputs), the work an unchanged unit costs; `None` in a release
/// build, which does not count them. A test reads it before and after a run.
pub fn output_looks() -> Option<u64> {
    #[cfg(debug_assertions)]
    {
        Some(OUTPUT_LOOKS.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// What the walk makes of the unit line of a file whose stamp stayed (see [`text_line`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextLine {
    /// No text unit of a run that reads mail: nothing was looked at.
    Other,
    /// Read again through the same detect and split as a new file.
    ReadAgain,
    /// A text unit whose line stands ([`line_stands`], looked at here).
    Stands,
}

/// Whether the text unit line `e` of a file is read again although its file stayed (its line
/// no longer stands, see [`line_stands`]): it may be a file whose mbox split found no message,
/// so it goes through the same detect and split as a new one. A unit line with format mbox (a
/// run without the mail reader wrote it) is always looked at again when `mail_on`: with mail
/// an mbox is a level or text, never such a unit. Never when the run reads no mail. The one
/// check is [`line_stands`], the one [`unchanged`] makes: a text line that stands here is
/// taken by the read decision as it is ([`Run::text_stood`]).
fn text_line(ctx: &Ctx<'_>, e: &Entry, mail_on: bool) -> TextLine {
    if !mail_on || e.kind != JournalKind::Unit {
        return TextLine::Other;
    }
    match e.format {
        Some(FormatId::Mbox) => TextLine::ReadAgain,
        Some(FormatId::Text)
            if line_stands(
                e,
                &ctx.settings,
                ctx.pipeline.registry(),
                ctx.request.password.is_some(),
                &ctx.out_root,
            ) =>
        {
            TextLine::Stands
        }
        Some(FormatId::Text) => TextLine::ReadAgain,
        _ => TextLine::Other,
    }
}

/// Whether the unit line `e` is read again although its source and the settings stayed: the
/// reader of its format changed, a time stop cut its read, or a password stopped its read and
/// the request has a password (`password`), which may be the right one now, or it is a mail
/// that an older Rezzer read into its level folder (see [`old_layout`]). The fingerprint
/// says only whether a password is given, so a wrong one would else stay until the run
/// folder is deleted. A wrong password given again reads the unit again on every run: the
/// cost of storing nothing made from a password.
fn read_again(e: &Entry, registry: &Registry, password: bool) -> bool {
    e.time_cut
        || (e.encrypted && password)
        || e.format.and_then(|f| reader_of(registry, f)) != e.reader
        || old_layout(e, registry)
}

/// Whether a run with `registry` reads mail: then a Maildir is a mailbox of mail units, else a
/// plain folder of files.
#[cfg(feature = "mail")]
fn reads_mail(registry: &Registry) -> bool {
    mail::is_mail_unit(registry, FormatId::Eml)
}

#[cfg(not(feature = "mail"))]
fn reads_mail(_: &Registry) -> bool {
    false
}

/// Whether `e` is a mail line an older Rezzer wrote into its level folder (see
/// `mail::old_layout`); never without the `mail` feature.
#[cfg(feature = "mail")]
fn old_layout(e: &Entry, registry: &Registry) -> bool {
    mail::old_layout(e, registry)
}

#[cfg(not(feature = "mail"))]
fn old_layout(_: &Entry, _: &Registry) -> bool {
    false
}

/// Whether the journal's line for `item` settled it as not read (see `Done::Settled`) at this
/// stamp and these settings.
fn settled(entry: Option<&Entry>, item: &UnitItem, settings: &str) -> bool {
    entry.is_some_and(|e| {
        e.kind == JournalKind::NotRead
            && e.settled
            && e.stamp == item.stamp
            && e.settings == settings
    })
}

fn completeness_name(c: Completeness) -> &'static str {
    match c {
        Completeness::Complete => "complete",
        Completeness::Partial => "partial",
        Completeness::Failed => "failed",
    }
}

/// A plain reason for an I/O error, without the operating system's number.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::NotFound => "gone".to_string(),
        kind => format!("could not be read ({kind})"),
    }
}

/// What every worker of a run shares. Only the stop flag changes while the run works.
struct Ctx<'a> {
    pipeline: &'a Pipeline,
    opts: &'a ConvertOptions,
    request: Request,
    settings: String,
    source: PathBuf,
    /// The source as `run.json` names it.
    source_text: String,
    /// The source folder; `None` when the source is an archive.
    src_root: Option<Folder>,
    /// The source archive, when the source is one.
    top: Option<Top>,
    /// The name of the source mbox in `src_root` (its folder), when the source is one.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mbox_top: Option<OsString>,
    /// The largest member held in memory (see [`archive`]).
    cut: u64,
    tmp: Folder,
    out_root: Folder,
    /// Level folders opened or made in this run, by address; the parent of each one made was
    /// synced. A worker makes a level folder when its first unit writes into it; the lock
    /// keeps the make and the parent sync together, so no worker uses a folder whose name is
    /// not durable yet.
    made: Mutex<BTreeSet<String>>,
    /// Set when an output write error stops the run: the workers start no more units.
    halt: AtomicBool,
    /// The account's addresses of this run, set by the copy choice after the walk (the
    /// setting and the From addresses of the Sent mailboxes, see `mail::plan_mail`).
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mail_accounts: std::sync::OnceLock<Vec<String>>,
    /// The hashes of the derived parts spilled in this run (see `mail::DERIVED_DIR`): the first
    /// claim of a part writes its bytes, later ones only add their names.
    #[cfg(feature = "mail")]
    spilled: Mutex<HashSet<String>>,
    /// The keys of the mail units of this run, set after the copy choice: a forward with one of
    /// them is that unit's mail, never read from the forward.
    #[cfg(feature = "mail")]
    mail_keys: std::sync::OnceLock<HashSet<String>>,
}

/// The run on the calling thread: the journal and the counts. Only this thread appends to the
/// journal, so its lines stay whole and in one order per unit.
struct Run<'a> {
    ctx: &'a Ctx<'a>,
    /// The state folder, for the run file stored after the walk.
    state: &'a Folder,
    /// The run file as stored at the start (status running), for the store after the walk.
    run_file: RunFile,
    /// The most lines the journal may hold now, as the run file says: the lines loaded, then
    /// the bound stored after the walk, then the lines of the compacted journal.
    journal_lines: u64,
    /// A journal append of this run failed. The line may be torn and the pages would name
    /// lines that are not there, so the run appends nothing more: no further unit, and no
    /// write-ahead of the overviews, which are then not written (see [`Run::end`]).
    journal_broken: bool,
    leaf: String,
    journal: Option<Journal>,
    entries: BTreeMap<String, Entry>,
    titles: BTreeMap<String, String>,
    summary: Summary,
    /// The folder the walk leaves out (device, inode): the output root, or the run folder
    /// when the output root is the source root.
    skip: Option<(u64, u64)>,
    /// What the walk gave, once it is done.
    seen: Option<Seen>,
    /// The time the run's own pages carry in `generated.at`, the same for all of them.
    generated_at: String,
    /// The source's name, the run root's title.
    title: String,
    /// The archives walked in this run, by their number.
    archives: Vec<Archive>,
    /// The container levels walked in this run with their stamps: a clean end stores each
    /// stamp in its level line, so the next run skips an unchanged container whole.
    containers: Vec<(String, String, u64)>,
    /// The Info note of a file read as text because its split found no message, by source
    /// path, with the stamp of the file it was made of: the lines that looked like separators.
    text_notes: HashMap<String, (String, String)>,
    /// The mbox files split in this run, by their number ([`At::MboxRange::mbox`]), closed:
    /// the feeder opens one again when it has a message to read from it. Empty without the
    /// `mail` feature.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mboxes: Vec<MboxFile>,
    /// The addresses of the mbox levels of this run, split or carried: their level lines say
    /// `format: mbox`, so the next run knows an unchanged one without opening it.
    mbox_levels: HashSet<String>,
    /// The mailbox path of each plain folder of a folder walk, by level address (see
    /// [`Walked::plain_folders`]): a mail file in one is a mail of that mailbox.
    #[cfg(feature = "mail")]
    plain_folders: HashMap<String, mailstore::MailboxPath>,
    /// Members unpacked into a temporary file.
    spills: u64,
    /// The detections the walk made of files that are no archive, by source path, with the
    /// stamp of the file they were made of: each read takes its own, so a file is detected once.
    detected: HashMap<String, (String, (FormatId, Detection))>,
    /// The text unit lines the walk found standing ([`TextLine::Stands`]) at the stamp it saw:
    /// the read decision takes them as they are, so their outputs are looked at once per run.
    text_stood: HashSet<String>,
    /// The files in the shared folders this run kept and counted in `shared_kept`: the end of a
    /// run may run the removal twice, and a file counts once.
    shared_counted: BTreeSet<String>,
    /// The lines of old read copies that become copy lines (`same_as`), by the address of the
    /// copy read in their place: journalled right before its line, and only when its read wrote
    /// the mail's document, so one line owns the document at any time.
    demote: HashMap<String, Vec<Entry>>,
    /// The mbox files the walk carried, by level address, with what it takes to walk one after
    /// all (its container item, place and stamp suffix): the copy choice may need its mail.
    #[cfg(feature = "mail")]
    carried_mboxes: HashMap<String, (UnitItem, Option<crate::walk::MboxPlace>, String)>,
    /// Containers the walk must not carry (the copy choice walks them after all).
    #[cfg(feature = "mail")]
    force_walk: HashSet<String>,
    /// The copy chosen to be read, by address, whose mail's read copy is gone from the
    /// source: the address of that old line. Should this read fail, its not-read line keeps
    /// the old line's outputs, so the mail's document waits for the copy's read.
    #[cfg(feature = "mail")]
    inherit: HashMap<String, String>,
    /// Mails read with derived parts, waiting for the derived phase (spec S3: a mail's line is
    /// appended only after every file it derived is written).
    #[cfg(feature = "mail")]
    held: Vec<ReadUnit>,
    /// The derived parts the held mails claimed, by id (see `mail::Claim`).
    #[cfg(feature = "mail")]
    claims: BTreeMap<String, mail::Claim>,
    /// The keys of the mails read in this run: a forward with one of them is not read.
    #[cfg(feature = "mail")]
    read_keys: HashSet<String>,
    /// The keys of the forwarders read again because a forward changed hands, and their
    /// addresses (see `mail::Run::plan_forwarders`).
    #[cfg(feature = "mail")]
    forced_keys: HashSet<String>,
    #[cfg(feature = "mail")]
    forced_addresses: HashSet<String>,
    /// The names and best rank each derived part had in the journal before the run (see
    /// `mail::Run::donors`).
    #[cfg(feature = "mail")]
    old_parts: HashMap<String, (BTreeSet<String>, crate::journal::PartRank)>,
    /// Not-read lines of units whose last line named derived parts or forwards, waiting for the
    /// derived phase like the held mails (see `mail::Run::holds`).
    #[cfg(feature = "mail")]
    held_lines: Vec<Entry>,
    /// The mailboxes the walk carried whole, by level address: a donor in one is read from a
    /// side walk of it (see `mail::Run::side_walk`).
    #[cfg(feature = "mail")]
    carried_boxes: BTreeMap<String, crate::walk::CarriedBox>,
    /// The outermost archives that hold a mail and were carried whole, by level address: the
    /// copy choice walks one after all when a group with a mail in it does not stand, and a
    /// donor in one is read from a side walk of it (see `mail::Run::walk_again`).
    #[cfg(feature = "mail")]
    carried_archives: BTreeMap<String, Archive>,
}

/// What the copy choice gives the work of a run (see `mail::Run::plan_copies`).
#[derive(Default)]
struct CopyPlan {
    /// Copy lines to journal before the reads (new copies, nothing to own).
    now: Vec<Entry>,
    /// Units that are copies of a mail read from another unit: not read.
    skip: HashSet<String>,
    /// Units read although their own line stands: their copy group changed.
    reread: HashSet<String>,
}

/// What the walk of a run gave, for the end of the run.
struct Seen {
    /// Every journal key the walk gave: unit and level addresses and walk-loss keys.
    present: HashSet<String>,
    /// The walk saw every entry its settings allow (see [`crate::Walked::complete`]).
    complete: bool,
    /// Levels whose contents are unknown (see [`crate::Walked::unknown_levels`]).
    unknown: Vec<String>,
    /// The source paths of the hidden entries the walk left out.
    hidden: HashSet<String>,
}

impl Seen {
    /// Whether `key` (a journal key or an output path) is at or under a level whose contents
    /// are unknown.
    fn unknown_at(&self, key: &str) -> bool {
        self.unknown.iter().any(|level| at_or_under(key, level))
    }

    /// Whether the run keeps the journal line `key`: the walk gave it, it is under a level
    /// whose contents are unknown, or the walk was cut (then nothing is dropped, see
    /// [`Run::end`]).
    #[cfg(feature = "mail")]
    fn keeps(&self, key: &str) -> bool {
        !self.complete || self.present.contains(key) || self.unknown_at(key)
    }
}

/// Whether `key` (an address, a walk-loss key `<level>//<name>` or an output path) is `level`
/// or lies under it, by whole segments: `src/subway` is not under `src/sub`.
fn at_or_under(key: &str, level: &str) -> bool {
    key.strip_prefix(level)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The journal keys of the walk losses `losses`, in order: `<level>//<name>`, and `#2`, `#3`
/// for a second and third loss of one name (two folders of a mailbox can hold one name), never
/// a key in `reserved` (the carried lines' keys) and never one key twice.
fn loss_keys(losses: &[WalkLoss], reserved: &HashSet<&str>) -> Vec<String> {
    let mut keys: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(losses.len());
    for loss in losses {
        let name = loss
            .address
            .strip_prefix(&format!("{}/", loss.parent))
            .unwrap_or(if loss.address == loss.parent {
                ""
            } else {
                &loss.address
            });
        let base = format!("{}//{name}", loss.parent);
        let mut key = base.clone();
        let mut n = 2;
        while reserved.contains(key.as_str()) || !keys.insert(key.clone()) {
            key = format!("{base}#{n}");
            n += 1;
        }
        out.push(key);
    }
    out
}

/// The message lines of an unchanged mailbox (see [`Run::mailbox_unchanged`]).
struct MailboxLines {
    /// The journal keys of its message units.
    units: Vec<String>,
    /// Their output leaves.
    leaves: Vec<String>,
    /// Its walk loss lines in its message folders.
    losses: Vec<OldLoss>,
}

/// A walk loss line of the journal, as an unchanged mailbox carries it.
struct OldLoss {
    /// Its journal key.
    key: String,
    /// Its source, below the run root.
    source: String,
    /// What was not read (its kind: file, folder, symbolic link).
    what: String,
}

/// The journal's lines by the address of their level, for [`Run::mailbox_unchanged`]: one pass
/// over the journal, so each mailbox looks only at its own lines.
fn lines_by_parent(entries: &BTreeMap<String, Entry>) -> HashMap<&str, Vec<(&str, &Entry)>> {
    let mut by: HashMap<&str, Vec<(&str, &Entry)>> = HashMap::new();
    for (k, e) in entries {
        by.entry(e.parent.as_str())
            .or_default()
            .push((k.as_str(), e));
    }
    by
}

/// What a journal line of a mailbox level is to the walk of its messages.
#[derive(Debug, PartialEq, Eq)]
enum MessageLine {
    /// Not of the message walk: a child level, a plain file of the level, a not-read line of
    /// the level's own listing, a removed-file marker.
    No,
    /// A message unit: its stamp is a message stamp (`m:` of a Maildir file, `e:` of an
    /// `.emlx`).
    Unit,
    /// A walk loss in the mailbox's message folders: its source lies two or more folders below
    /// the level (`cur/x`, `Messages/x`, `<uuid>/Data/...`), where the level's own listing
    /// never names anything.
    Loss,
    /// A not-read line of a unit (a message, or a plain file next to them: the line does not
    /// tell): it is tried again.
    NotRead,
}

/// What the line `e` (journal key `k`) of a mailbox level whose source path is `level_source`
/// is to the walk of its messages.
fn is_message_line(k: &str, e: &Entry, level_source: &str) -> MessageLine {
    let message_stamp = e.stamp.starts_with("m:") || e.stamp.starts_with("e:");
    match e.kind {
        JournalKind::Level | JournalKind::Page => MessageLine::No,
        JournalKind::Unit if message_stamp => MessageLine::Unit,
        JournalKind::Unit => MessageLine::No,
        JournalKind::NotRead if is_removed_marker(e) => MessageLine::No,
        JournalKind::NotRead if k.contains("//") => {
            let rest = if level_source.is_empty() {
                Some(e.source.as_str())
            } else {
                e.source
                    .strip_prefix(level_source)
                    .and_then(|r| r.strip_prefix('/'))
            };
            if rest.is_some_and(|r| r.contains('/')) {
                MessageLine::Loss
            } else {
                MessageLine::No
            }
        }
        JournalKind::NotRead => MessageLine::NotRead,
    }
}

/// The lines of the containers a run skipped as unchanged.
#[derive(Default)]
struct Carried {
    /// Every journal key at or under them.
    keys: Vec<String>,
    /// Their unit lines.
    units: u64,
    /// Their not-read lines.
    not_read: u64,
}

/// An mbox file the walk split and closed: where it is and which file it was, so the feeder
/// opens the same file again, from the source folder handles and never through a link.
#[cfg_attr(not(feature = "mail"), allow(dead_code))]
struct MboxFile {
    dirs: Vec<OsString>,
    name: OsString,
    source_rel: String,
    /// The stamp of the handle the walk split, taken before the split.
    stamp: String,
    /// The device and inode of that handle: a file put in its place is another file.
    id: Option<(u64, u64)>,
}

/// The device and inode of an open file (on Windows the volume serial number and file id);
/// `None` where the file system gives none.
#[cfg_attr(not(feature = "mail"), allow(dead_code))]
fn file_id(file: &std::fs::File) -> Option<(u64, u64)> {
    rezzer_pipeline::file_meta(file)
        .ok()
        .filter(|m| m.ino != 0)
        .map(|m| (m.dev, m.ino))
}

/// The mbox handles the feeder opened that are still open, and the most at once.
#[derive(Default)]
struct MboxHandles {
    now: std::sync::atomic::AtomicUsize,
    most: std::sync::atomic::AtomicUsize,
}

/// An mbox opened again by the feeder, counted in its run's [`MboxHandles`] until the last job
/// that shares it drops it.
#[cfg_attr(not(feature = "mail"), allow(dead_code))]
struct MboxHandle {
    file: std::fs::File,
    count: Arc<MboxHandles>,
}

#[cfg_attr(not(feature = "mail"), allow(dead_code))]
impl MboxHandle {
    fn new(file: std::fs::File, count: &Arc<MboxHandles>) -> MboxHandle {
        let now = count.now.fetch_add(1, Ordering::SeqCst) + 1;
        count.most.fetch_max(now, Ordering::SeqCst);
        MboxHandle {
            file,
            count: count.clone(),
        }
    }
}

impl Drop for MboxHandle {
    fn drop(&mut self) {
        self.count.now.fetch_sub(1, Ordering::SeqCst);
    }
}

thread_local! {
    static MBOX_HANDLES_MOST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The most mbox handles open at once in the last feed of a run on this thread (the feeder's
/// and those its jobs share; the walk opens one at a time); `None` in a release build. A test
/// reads it after a run.
pub fn mbox_handles_most() -> Option<usize> {
    #[cfg(debug_assertions)]
    {
        Some(MBOX_HANDLES_MOST.with(std::cell::Cell::get))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// A message of an mbox for its worker: the open mbox, shared by the jobs of its messages, and
/// the message's span; the worker reads it by position.
#[cfg_attr(not(feature = "mail"), allow(dead_code))]
struct MboxSpan {
    file: Arc<MboxHandle>,
    offset: u64,
    len: u64,
}

/// One unit for a worker: its walk item, its level's title and, for an archive member, the
/// unpacked member.
struct Job<'w> {
    item: &'w UnitItem,
    title: String,
    member: Option<Member<'w>>,
    /// The output paths (relative to the level folder) the journal says Rezzer wrote for this
    /// address: the read may replace them although they name another source (the unit's
    /// source moved between an archive and a folder of the same name).
    owned: Vec<String>,
    /// The walk's detection of this file, when it made one.
    detected: Option<(FormatId, Detection)>,
    /// A message of an mbox: the worker reads it, unquotes it and checks it against the
    /// walk's hash.
    mbox: Option<MboxSpan>,
    /// An Info note the read adds to the document (see [`Run::text_notes`]).
    note: Option<String>,
    /// The mailbox path of the plain folder that holds this file, should it be a mail file
    /// (see [`Run::plain_folders`]); `None` for a mailbox's message, an archive member and a
    /// file in a folder of a mail store's layout.
    #[cfg(feature = "mail")]
    folder: Option<mailstore::MailboxPath>,
    /// A mail read for its derived parts alone (a donor): nothing is written or journalled.
    #[cfg(feature = "mail")]
    parts_only: bool,
}

/// A unit read on its worker, its files synced.
struct ReadUnit {
    /// The line to journal.
    entry: Entry,
    completeness: Completeness,
    /// The level folder and the files the read made new in it, removed again when the line
    /// cannot be journalled.
    out: Option<Folder>,
    /// The files were made in the output root (a mail unit), not in `out`.
    at_root: bool,
    created: Vec<WrittenFile>,
    /// A mail unit's derived parts and its own document's counts (see `mail::MailRead`).
    #[cfg(feature = "mail")]
    mail: Option<Box<mail::MailRead>>,
}

/// What became of one unit on its worker.
enum Done<'w> {
    /// Read (any completeness), its files synced: the line to journal.
    Read(Box<ReadUnit>),
    /// Not read, with the reason: the calling thread makes the line (it keeps the outputs of
    /// the unit's last line).
    NotRead(&'w UnitItem, String),
    /// Not read for a reason that depends only on the member's bytes and the settings (an
    /// archive inside past a limit, or one zipguard refuses): the line keeps the member's
    /// stamp, and the member is not read again while its stamp and the settings stay.
    Settled(&'w UnitItem, String, &'static str),
    /// Cut by a cancel: not journalled, the files its read made are removed, read again on
    /// resume.
    Cut,
    /// Not started, because the run stops.
    Skipped,
    /// A mail unit's outcome `then`, with the files its read made new under the output root
    /// that are not to stay (a cut, held, failed or panicked read, a refused path). The calling
    /// thread removes each one that no line names: none appended in this run, and no old line
    /// of another unit (a forward or attachment of another mail may be the same file).
    /// `left` are the other files the read made new under the output root (attachments and
    /// forwards, which another mail may share): they stay, and the calling thread records them
    /// in the pending outputs of the run root's line, so the removal step of a run moves them
    /// when no line of any journal names them (never a file no journal records).
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    Unclaimed {
        address: String,
        created: Vec<WrittenFile>,
        left: Vec<WrittenFile>,
        then: Box<Done<'w>>,
    },
    /// Writing or syncing the output failed: the run stops with this message. Not journalled;
    /// the files its read made are removed and the unit is read again on resume. A source
    /// file that cannot be read is a not-read line instead: one bad file never stops a run.
    Stop(String),
    /// A mail read for its parts alone (see [`Job::parts_only`]): the parts it holds.
    #[cfg(feature = "mail")]
    Parts(Vec<mail::Claim>),
}

/// How often the run folder is planned before the run gives up: the plan is made before the
/// lock, so another run may make a clashing folder in between. One retry settles a race of two
/// first runs; a second change means the output keeps changing, and the run says so.
const PLAN_ATTEMPTS: usize = 2;

/// A run folder that is open and locked.
struct Locked {
    plan: Plan,
    src_root: Option<Folder>,
    out_root: Folder,
    run_path: PathBuf,
    state: Folder,
    state_path: PathBuf,
    lock: RunLock,
    skip: Option<(u64, u64)>,
}

/// What [`lock_run`] gives.
enum Start {
    /// The run folder is locked and its leaf still holds.
    Locked(Box<Locked>),
    /// The leaf changed between planning and locking: from, to.
    Moved(String, String),
}

fn write_error(path: &Path, e: io::Error) -> ConvertError {
    ConvertError::Write(format!("cannot write {}: {e}", path.display()))
}

/// Plans the run, opens or makes the output root and the run folder, takes the lock and checks
/// that the leaf still holds next to the output's entries (rule: two runs never share a
/// permalink). On a changed leaf, what this attempt made (an empty run folder, its `.rezzer/`
/// and lock) is removed again.
fn lock_run(opts: &ConvertOptions, mail: bool) -> Result<Start, ConvertError> {
    let plan = plan(&opts.source, &opts.output, mail)?;
    let src_root = match plan.form {
        Form::Folder => Some(
            Folder::open(&plan.source)
                .map_err(|e| {
                    ConvertError::Source(format!("cannot open {}: {e}", plan.source.display()))
                })?
                .ok_or_else(|| {
                    ConvertError::Source(format!("{} is gone", plan.source.display()))
                })?,
        ),
        // The folder that holds the mbox: the file is opened from it, never through a link,
        // and nothing else in it is walked.
        Form::Mbox => {
            let parent = plan.source.parent().unwrap_or(&plan.source);
            Some(
                Folder::open(parent)
                    .map_err(|e| {
                        ConvertError::Source(format!("cannot open {}: {e}", parent.display()))
                    })?
                    .ok_or_else(|| ConvertError::Source(format!("{} is gone", parent.display())))?,
            )
        }
        Form::ZipFile(_) | Form::ZipBytes(_) => None,
    };
    // Taken now, from the folder just opened: on Unix the handle keeps the identity whatever
    // happens to the path; on Windows a `Folder` keeps its path, so a source moved after this
    // point would have no identity left to compare.
    let src_id = src_root
        .as_ref()
        .and_then(|root| root.self_meta().ok())
        .map(|m| (m.dev, m.ino));
    if let Some(hook) = &opts.hooks.after_plan {
        hook(&plan.leaf);
    }
    let out_root = match Folder::open(&opts.output) {
        Ok(Some(root)) => root,
        Ok(None) => Folder::create(&opts.output).map_err(|e| write_error(&opts.output, e))?,
        Err(e) => return Err(write_error(&opts.output, e)),
    };
    let run_path = out_root.path().join(&plan.leaf);
    let (run, run_made) = sub_made(&out_root, &plan.leaf).map_err(|e| write_error(&run_path, e))?;
    if run_made {
        out_root.sync().map_err(|e| write_error(&opts.output, e))?;
    }
    // The path check of the plan cannot see a folder moved since; the identity can.
    let run_id = run.self_meta().ok().map(|m| (m.dev, m.ino));
    if run_id.is_some_and(|id| id.1 != 0) && run_id == src_id {
        return Err(same_as_source(&run_path));
    }
    // The walk leaves the output root out; when the output root is the source root, only the
    // run folder in it.
    let out_id = out_root.self_meta().ok().map(|m| (m.dev, m.ino));
    let skip = if out_id.is_some_and(|id| id.1 != 0) && out_id == src_id {
        run_id
    } else {
        out_id
    };
    let state_path = run.path().join(STATE_DIR);
    let (state, state_made) = sub_made(&run, STATE_DIR).map_err(|e| write_error(&state_path, e))?;
    if state_made {
        run.sync().map_err(|e| write_error(&run_path, e))?;
    }
    let lock = RunLock::acquire(&state)?;
    let existing: Vec<OsString> = out_root
        .entries()
        .map_err(|e| write_error(&opts.output, e))?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let now = settle_run_leaf(plan.planned.clone(), &plan.name, &existing)
        .map_err(|e| ConvertError::OutputName(e.to_string()))?;
    if now != plan.leaf {
        // Only what this attempt made, and only when empty again: never another run's files.
        // On Unix the lock file and `.rezzer/` go while the lock is still held, so no other run
        // can take this lock in between and then lose its lock file. Windows cannot remove an
        // open file: there the lock file stays, and the next run counts the folder as an
        // unfinished run folder of Rezzer's (see `is_run_state`).
        #[cfg(not(unix))]
        let _ = state_made;
        #[cfg(unix)]
        if state_made {
            let _ = state.remove_file(OsStr::new("lock"));
            let _ = run.remove_dir(STATE_DIR);
        }
        drop(state);
        drop(lock);
        if let Some(hook) = &opts.hooks.after_unlock {
            hook(&plan.leaf);
        }
        drop(run);
        if run_made {
            let _ = out_root.remove_dir(&plan.leaf);
        }
        return Ok(Start::Moved(plan.leaf, now));
    }
    Ok(Start::Locked(Box::new(Locked {
        plan,
        src_root,
        out_root,
        run_path,
        state,
        state_path,
        lock,
        skip,
    })))
}

/// Stores the run file as stopped with `err` as its message (the lock is still held), and
/// gives `err` back: a run that fails after it said `running` never stays `running`.
fn stopped(state: &Folder, run_file: &mut RunFile, err: ConvertError) -> ConvertError {
    run_file.status = RunStatus::Stopped;
    run_file.message = Some(err.to_string());
    // The error at hand is the one to report; a run file that cannot be stored either is
    // read as a crashed run.
    let _ = run_file.store(state);
    err
}

/// Converts a folder into `opts.output/<run leaf>/`, unit by unit, with a journal. See the
/// module docs.
pub fn convert(pipeline: &Pipeline, opts: &ConvertOptions) -> Result<RunReport, ConvertError> {
    /// Marks the progress finished when the run is over, on every way out (an error, a stop,
    /// a panic that unwinds through the run), after the run file was stored.
    struct Finish<'a>(&'a ProgressCell);
    impl Drop for Finish<'_> {
        fn drop(&mut self) {
            self.0.finish();
        }
    }
    // Reset before the guard exists, so a watcher never sees the last run's flag on this one.
    opts.progress.begin("planning");
    let _finish = Finish(&opts.progress);
    convert_run(pipeline, opts)
}

fn convert_run(pipeline: &Pipeline, opts: &ConvertOptions) -> Result<RunReport, ConvertError> {
    let started = Instant::now();
    let mut request = opts.request.clone();
    request.output_dir = None;
    let settings = settings_fingerprint(pipeline, &request)?;
    let mut moved = Vec::new();
    let locked = loop {
        match lock_run(opts, reads_mail(pipeline.registry()))? {
            Start::Locked(locked) => break *locked,
            Start::Moved(from, to) => {
                moved.push(format!("{from} to {to}"));
                if moved.len() == PLAN_ATTEMPTS {
                    return Err(ConvertError::OutputName(format!(
                        "the run folder in {} changed while the run was planned ({}); another \
                         run is making folders there, run again when it is done",
                        opts.output.display(),
                        moved.join(", then ")
                    )));
                }
            }
        }
    };
    let Locked {
        plan,
        src_root,
        out_root,
        run_path,
        state,
        state_path,
        lock,
        skip,
    } = locked;
    let source_text = plan.source_text.clone();
    // Checked before anything is written into the run folder, and before an archive on disk
    // is hashed, so a refused run never leaves `planning`.
    let previous = RunFile::load(&state)?;
    if let Some(prev) = &previous
        && prev.source != source_text
    {
        return Err(ConvertError::OtherSource {
            run: run_path,
            theirs: prev.source.clone(),
        });
    }
    // An archive is hashed once, from the handle the plan opened, for `run.json`. That can
    // take a while for a large one, so it is a phase of its own.
    if !matches!(plan.form, Form::Folder | Form::Mbox) {
        opts.progress.update(|p| p.phase = "hashing".to_string());
        if let Some(hook) = &opts.hooks.events {
            hook(&format!("hash {}", plan.leaf));
        }
    }
    // An mbox source is not hashed: as an mbox in a folder, it is known by its file stamp, so
    // an unchanged one is not read at all.
    let mbox_name = match plan.form {
        Form::Mbox => plan.source.file_name().map(OsStr::to_os_string),
        _ => None,
    };
    let (source_kind, source_sha256, top) = match plan.form {
        Form::Folder => (SourceKind::Folder, None, None),
        Form::Mbox => (SourceKind::Mbox, None, None),
        Form::ZipFile(file) => {
            let sha = match hash_file(&file, &opts.request.cancel) {
                Ok(sha) => sha,
                // Stopped before the run wrote anything: its run file stays as the last run
                // left it, which still says what the folder holds, and the run ends stopped.
                Err(_) if opts.request.cancel.is_cancelled() => {
                    return Ok(RunReport {
                        run_dir: run_path,
                        address: plan.leaf,
                        summary: Summary::default(),
                        status: RunStatus::Stopped,
                        message: Some(
                            "stopped while the archive was hashed, before anything was written"
                                .to_string(),
                        ),
                        spills: 0,
                    });
                }
                Err(e) => {
                    return Err(ConvertError::Source(format!(
                        "cannot read {}: {e}",
                        plan.source.display()
                    )));
                }
            };
            (SourceKind::Zip, Some(sha), Some(Top::File(file)))
        }
        Form::ZipBytes(bytes) => {
            let sha = hex(&Sha256::digest(&bytes));
            (SourceKind::Zip, Some(sha), Some(Top::Bytes(bytes)))
        }
    };
    // Bytes sent inline have no place of their own: other bytes under the same name are
    // another source. They are known only once hashed.
    if let Some(prev) = &previous
        && matches!(top, Some(Top::Bytes(_)))
        && prev.source_sha256 != source_sha256
    {
        return Err(ConvertError::OtherSource {
            run: run_path,
            theirs: format!("{} with other bytes", prev.source),
        });
    }
    let tmp = lock.open_tmp(&state)?;
    let mut run_file = RunFile {
        v: RunFile::VERSION,
        source: source_text,
        source_kind,
        source_sha256,
        settings: settings.clone(),
        status: RunStatus::Running,
        message: None,
        // The journal is as the last run left it until this run appends, which it does only
        // after it stored its own bound (see `Run::allow_appends`).
        journal_lines: previous.as_ref().and_then(|p| p.journal_lines),
        last: previous.and_then(|p| p.last),
    };
    run_file
        .store(&state)
        .map_err(|e| write_error(&state_path, e))?;
    // From here on every failure stores the run file as stopped before the lock goes. Every
    // line is read: the run reads what earlier runs wrote, also more than the limits allow.
    let loaded = match load_bounded(&state, u64::MAX, usize::MAX) {
        Ok(loaded) => loaded,
        Err(e) => return Err(stopped(&state, &mut run_file, e)),
    };
    let mut journal_lines = loaded.lines_read;
    let loaded = loaded.loaded;
    if loaded.torn {
        if let Err(e) = rewrite(&state, &loaded.entries) {
            // A new line must not be glued to the torn one.
            return Err(stopped(&state, &mut run_file, write_error(&state_path, e)));
        }
        journal_lines = loaded.entries.len() as u64;
    }
    let journal = match Journal::open(&state, Clock::Real) {
        Ok(journal) => journal,
        Err(e) => return Err(stopped(&state, &mut run_file, write_error(&state_path, e))),
    };

    let ctx = Ctx {
        pipeline,
        opts,
        request,
        settings,
        source: plan.source,
        source_text: plan.source_text,
        src_root,
        top,
        mbox_top: mbox_name,
        cut: opts.hooks.member_in_memory_max.unwrap_or(IN_MEMORY_MAX),
        tmp,
        out_root,
        made: Mutex::new(BTreeSet::from([plan.leaf.clone()])),
        halt: AtomicBool::new(false),
        mail_accounts: std::sync::OnceLock::new(),
        #[cfg(feature = "mail")]
        spilled: Mutex::new(HashSet::new()),
        #[cfg(feature = "mail")]
        mail_keys: std::sync::OnceLock::new(),
    };
    let mut r = Run {
        ctx: &ctx,
        state: &state,
        run_file: run_file.clone(),
        journal_lines,
        journal_broken: false,
        leaf: plan.leaf.clone(),
        journal: Some(journal),
        entries: loaded.entries,
        titles: BTreeMap::new(),
        summary: Summary::default(),
        skip,
        seen: None,
        generated_at: generated_at(&ctx.request),
        title: plan.name.to_string_lossy().into_owned(),
        archives: Vec::new(),
        containers: Vec::new(),
        mboxes: Vec::new(),
        mbox_levels: HashSet::new(),
        #[cfg(feature = "mail")]
        plain_folders: HashMap::new(),
        text_notes: HashMap::new(),
        spills: 0,
        detected: HashMap::new(),
        text_stood: HashSet::new(),
        shared_counted: BTreeSet::new(),
        demote: HashMap::new(),
        #[cfg(feature = "mail")]
        carried_mboxes: HashMap::new(),
        #[cfg(feature = "mail")]
        force_walk: HashSet::new(),
        #[cfg(feature = "mail")]
        inherit: HashMap::new(),
        #[cfg(feature = "mail")]
        held: Vec::new(),
        #[cfg(feature = "mail")]
        claims: BTreeMap::new(),
        #[cfg(feature = "mail")]
        read_keys: HashSet::new(),
        #[cfg(feature = "mail")]
        forced_keys: HashSet::new(),
        #[cfg(feature = "mail")]
        forced_addresses: HashSet::new(),
        #[cfg(feature = "mail")]
        old_parts: HashMap::new(),
        #[cfg(feature = "mail")]
        held_lines: Vec::new(),
        #[cfg(feature = "mail")]
        carried_boxes: BTreeMap::new(),
        #[cfg(feature = "mail")]
        carried_archives: BTreeMap::new(),
    };
    let ended = r.work();
    // The derived parts' spills are of this run only.
    #[cfg(feature = "mail")]
    mail::remove_spills(&ctx.tmp);
    let clean = matches!(ended, Ok(false));
    let (status, message) = match ended {
        Ok(false) => (RunStatus::Done, None),
        Ok(true) => (RunStatus::Stopped, None),
        Err(e) => (RunStatus::Stopped, Some(e)),
    };
    let ended = r.end(&state, clean);
    let (status, message) = match ended {
        Ok(note) => (status, message.or(note)),
        Err(e) => (RunStatus::Stopped, Some(message.unwrap_or(e))),
    };
    r.summary.seconds = started.elapsed().as_secs();
    count_mail(&r.entries, &mut r.summary);
    run_file.status = status;
    run_file.message = message.clone();
    run_file.last = Some(r.summary);
    run_file.journal_lines = Some(r.journal_lines);
    run_file
        .store(&state)
        .map_err(|e| write_error(&state_path, e))?;
    drop(lock);
    // The counts once more, as the summary ends: a run with nothing to step through shows
    // its losses too.
    opts.progress.advance(0, &r.summary);
    // A stopped run stays in the phase it stopped in (see `Progress::phase`).
    if status == RunStatus::Done {
        opts.progress.update(|p| p.phase = "done".to_string());
    }
    Ok(RunReport {
        run_dir: run_path,
        address: plan.leaf,
        summary: r.summary,
        status,
        message,
        spills: r.spills,
    })
}

/// Sets the mail counts of `summary` from `entries`, the journal as the run leaves it: what the
/// run folder holds, not what this run read, so a re-run and a fresh run of the same source
/// count the same (see [`Summary::mails`]). Each line counts as [`overview::mail_count`] says,
/// the rule the overviews count by, so the run root's overview agrees. Attachments are the
/// `attachment/` parts the mail lines name, each once.
fn count_mail(entries: &BTreeMap<String, Entry>, summary: &mut Summary) {
    let mut attachments: BTreeSet<&str> = BTreeSet::new();
    let (mut mails, mut copies) = (0u64, 0u64);
    for (read, folded) in entries.values().filter_map(overview::mail_count) {
        copies += folded;
        if let Some(mail) = read {
            mails += 1;
            attachments.extend(overview::attachment_parts(mail).map(|p| p.id.as_str()));
        }
    }
    summary.mails = mails;
    summary.attachments = attachments.len() as u64;
    summary.copies = copies;
}

/// The request's time, else [`rezzer_pipeline::GENERATED_AT_ENV`], else now: as the pipeline
/// stamps a unit.
fn generated_at(request: &Request) -> String {
    request
        .generated_at
        .clone()
        .or_else(|| {
            std::env::var(rezzer_pipeline::GENERATED_AT_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .or_else(|| rezzer_detect::rfc3339(std::time::SystemTime::now()))
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// The files a read of the unit `leaf` may have placed in its level folder `out`, with their
/// SHA-256, as `/`-joined paths relative to `out`: `<leaf>.md`, `<leaf>.json` and the files in
/// `<stem>.assets/` and `<stem>.parts/` (one level, as the pipeline writes them). Only what is
/// there now, never through a link. Used when a read stopped before it could say what it wrote.
fn slots_on_disk(out: &Folder, leaf: &str) -> Vec<(String, String, Option<u64>)> {
    let stem = folder_stem(leaf);
    let mut found = Vec::new();
    for name in [format!("{leaf}.md"), format!("{leaf}.json")] {
        if let Some(sha) = file_sha256(out, OsStr::new(&name)) {
            found.push((name, sha, None));
        }
    }
    for dir in [format!("{stem}.assets"), parts_folder(&stem)] {
        let Ok(folder) = out.sub(&dir, false) else {
            continue;
        };
        let Ok(mut entries) = folder.entries() else {
            continue;
        };
        entries.sort();
        for (name, kind) in entries {
            if kind != EntryKind::File {
                continue;
            }
            let Some(text) = name.to_str() else {
                continue;
            };
            if let Some(sha) = file_sha256(&folder, &name) {
                found.push((format!("{dir}/{text}"), sha, None));
            }
        }
    }
    found
}

/// The SHA-256 (lower case hex) of the regular file `name` in `folder`; `None` when it is not
/// there or cannot be read.
fn file_sha256(folder: &Folder, name: &OsStr) -> Option<String> {
    let mut file = folder.open_file(name).ok()??;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Opens the subfolder `name`, made when missing; says whether it was made.
fn sub_made(parent: &Folder, name: &str) -> io::Result<(Folder, bool)> {
    let existed = parent.kind(OsStr::new(name))?.is_some();
    Ok((parent.sub(name, true)?, !existed))
}

impl Ctx<'_> {
    /// Tells the events hook, if one is set; the text is made only then.
    fn event(&self, what: impl FnOnce() -> String) {
        if let Some(hook) = &self.opts.hooks.events {
            hook(&what());
        }
    }

    fn entry(&self, kind: JournalKind, address: String, parent: String, source: String) -> Entry {
        Entry {
            v: Entry::VERSION,
            kind,
            address,
            parent,
            source,
            size: 0,
            stamp: String::new(),
            sha256: None,
            reader: None,
            settings: self.settings.clone(),
            format: None,
            title: None,
            date: None,
            losses: 0,
            completeness: None,
            outputs: Vec::new(),
            what: None,
            why: None,
            time_cut: false,
            encrypted: false,
            settled: false,
            pending: Vec::new(),
            mail: None,
            seen: None,
        }
    }

    fn sync(&self, folder: &Folder) -> Result<(), String> {
        folder
            .sync()
            .map_err(|err| format!("cannot sync {}: {err}", folder.path().display()))?;
        self.event(|| format!("sync {}", folder.path().display()));
        Ok(())
    }

    /// Stops the run: no worker starts another unit.
    fn stop<'w>(&self, message: String) -> Done<'w> {
        self.halt.store(true, Ordering::SeqCst);
        Done::Stop(message)
    }

    /// A worker's whole work on one unit. A panic outside the guarded read stops the run.
    fn read<'w>(&self, job: Job<'w>) -> Done<'w> {
        if self.halt.load(Ordering::SeqCst) || self.request.cancel.is_cancelled() {
            return Done::Skipped;
        }
        let address = job.item.address.clone();
        catch_unwind(AssertUnwindSafe(|| self.unit(job))).unwrap_or_else(|_| {
            self.stop(format!(
                "the read of {address} stopped with an internal error"
            ))
        })
    }

    /// Reads one unit into its level folder and makes its files durable; the calling thread
    /// journals it.
    fn unit<'w>(&self, job: Job<'w>) -> Done<'w> {
        // A member's temporary file stays until this read is done.
        let Job {
            item,
            title,
            mut member,
            owned,
            detected,
            mbox,
            note,
            #[cfg(feature = "mail")]
            folder,
            #[cfg(feature = "mail")]
            parts_only,
        } = job;
        if let Some(hook) = &self.opts.hooks.before_read {
            hook(&item.address);
        }
        let mut e = self.entry(
            JournalKind::Unit,
            item.address.clone(),
            item.parent.clone(),
            item.source_rel.clone(),
        );
        e.size = item.size;
        e.stamp = item.stamp.clone();
        #[cfg(feature = "mail")]
        {
            e.seen = item.mail.as_deref().and_then(mail::seen_of);
        }
        let opened = match member.as_mut() {
            Some(member) => match self.open_member(member) {
                // An archive the walk did not take as a level of its own: it says why.
                Ok(opened) if opened.source().format == FormatId::Zip => {
                    return match self.nested_why(member, opened.source().bytes()) {
                        Some(why) => Done::Settled(item, why, ARCHIVE_WHAT),
                        None => Done::NotRead(
                            item,
                            "a ZIP archive that could not be unpacked when its archive was \
                             walked, not read"
                                .to_string(),
                        ),
                    };
                }
                Ok(opened) => opened,
                Err(OpenError::Io(error)) => {
                    return Done::NotRead(item, format!("could not be read: {error}"));
                }
                Err(err) => return failed(e, err.to_string()),
            },
            None => match mbox {
                // A message of an mbox, read here by position: a mail by its place.
                #[cfg(feature = "mail")]
                Some(span) => {
                    let bytes = match mbox_read(item, &span) {
                        Ok(bytes) => bytes,
                        Err(why) => return Done::NotRead(item, why),
                    };
                    drop(span);
                    match self
                        .pipeline
                        .open_bytes(crate::walk::MBOX_MESSAGE_NAME, bytes, None)
                    {
                        Ok(opened) => opened,
                        Err(OpenError::Io(error)) => {
                            return Done::NotRead(item, format!("could not be read: {error}"));
                        }
                        Err(err) => return failed(e, err.to_string()),
                    }
                }
                _ => match self.open_unit_file(item, detected) {
                    Ok(Ok(opened)) => opened,
                    Ok(Err(err)) => return failed(e, err.to_string()),
                    Err(why) => return Done::NotRead(item, why),
                },
            },
        };
        // A mailbox's message is a mail unit whatever its bytes detect as (one that starts
        // with a `From ` line detects as an mbox): it never goes to its level folder.
        #[cfg(feature = "mail")]
        if item.mail.is_some()
            || mail::is_mail_unit(self.pipeline.registry(), opened.source().format)
        {
            return self.mail_unit(item, e, &opened, folder.as_ref(), parts_only);
        }
        // Made only now that the unit writes into it: a level whose units are all not read
        // gets no empty output folder.
        let out = match self.level_folder(&item.parent) {
            Ok(out) => out,
            Err(error) => return self.stop(error),
        };
        let format = opened.source().format;
        e.sha256 = Some(opened.source().sha256.clone());
        e.format = Some(format);
        e.reader = reader_of(self.pipeline.registry(), format);

        let unit = UnitMeta {
            address: item.address.clone(),
            parent_address: item.parent.clone(),
            leaf: item.leaf.clone(),
            resource: member
                .as_ref()
                .map(|m| format!("{}#{}", m.container, m.path)),
            container: member.as_ref().map(|m| m.container.clone()),
            member_path: member.as_ref().map(|m| m.path.clone()),
            name_encoding: member
                .as_ref()
                .filter(|m| m.name_cp437)
                .map(|_| "cp437".to_string()),
            member_of: Some(Link {
                title,
                href: OVERVIEW_FILE.to_string(),
            }),
        };
        let after = self.opts.hooks.after_run_into.clone();
        // The registry's read, with the note added as one Info loss.
        let noted = |src: &rezzer_model::Source,
                     opts: &rezzer_model::ReadOptions,
                     budget: &rezzer_limits::Budget| {
            let mut outcome = self.pipeline.read_registered(src, opts, budget);
            if let Some(note) = &note {
                outcome.document.losses.push(rezzer_model::Loss {
                    location: "document".to_string(),
                    what: note.clone(),
                    why: LossReason::Uncertain,
                    severity: rezzer_model::Severity::Info,
                });
            }
            outcome
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            let result = if note.is_some() {
                self.pipeline.run_into_owning_read(
                    opened,
                    &self.request,
                    &out,
                    Some(&self.tmp),
                    Some(unit),
                    owned,
                    &noted,
                )
            } else {
                self.pipeline.run_into_owning(
                    opened,
                    &self.request,
                    &out,
                    Some(&self.tmp),
                    Some(unit),
                    owned,
                )
            };
            if let Some(hook) = &after {
                hook(&item.address);
            }
            result
        }));
        // Read right when the read ended: a unit that finished before a cancel is kept.
        let cut = self.request.cancel.is_cancelled();
        let (written, result) = match result {
            Ok(result) => {
                let written: Vec<(String, String, Option<u64>)> = result
                    .written
                    .iter()
                    .map(|w| (w.path.clone(), w.sha256.clone(), known_size(w)))
                    .collect();
                (written, Some(result))
            }
            // The read may have placed files before it stopped: every slot of this unit that
            // holds a file is named, so a later removal can clean it.
            Err(_) => (slots_on_disk(&out, &item.leaf), None),
        };
        if let Some(error) = result.as_ref().and_then(|r| r.write_error.clone()) {
            // Not a failed read: the run stops and the next one reads this unit again.
            remove_created(&out, result.as_ref().map_or(&[], |r| &r.written));
            return self.stop(error);
        }
        if let Some(held) = result.as_ref().filter(|r| r.held) {
            // A path it writes is held by something that is not this unit's output: nothing
            // was written, and the unit is tried again on every run until the path is free.
            remove_created(&out, &held.written);
            let why = held
                .message
                .clone()
                .unwrap_or_else(|| "its output path is held by another file".to_string());
            return Done::NotRead(item, why);
        }
        if cut {
            // Cut by the stop: read again on resume.
            if let Some(result) = &result {
                remove_created(&out, &result.written);
            }
            return Done::Cut;
        }
        let mut completeness = result
            .as_ref()
            .map_or(Completeness::Failed, |r| r.completeness);
        if result.is_none() {
            e.why = Some("the read stopped with an internal error".to_string());
        }
        // Every output stays inside the unit's level folder.
        let (outputs, refused) = unit_outputs(&item.parent, false, &written);
        if !refused.is_empty() {
            completeness = Completeness::Failed;
            e.why = Some(format!(
                "an output path is not inside the folder of {}",
                item.address
            ));
        }
        e.outputs = outputs;
        let folders = folders_of(
            written
                .iter()
                .map(|(path, _, _)| path.as_str())
                .filter(|path| !refused.iter().any(|r| r == path)),
        );
        // Make every written file durable before a journal line claims it: the folders it
        // and its assets and parts went into, then the level folder, then tmp (the renames
        // came out of it).
        if let Err(error) = self.sync_unit(&out, &folders) {
            if let Some(result) = &result {
                remove_created(&out, &result.written);
            }
            return self.stop(error);
        }
        self.event(|| format!("synced {}", item.address));

        if let Some(result) = &result {
            if let Some(document) = &result.document {
                e.title = document.properties.title.clone();
                e.date = rezzer_render::source_date(document).map(|(d, _)| d.to_string());
                e.losses = document.losses.len() as u64;
            }
            if completeness == Completeness::Failed && e.why.is_none() {
                e.why = result.message.clone();
            }
            e.time_cut = result.time_cut;
            e.encrypted = completeness != Completeness::Complete
                && result
                    .document
                    .as_ref()
                    .is_some_and(|d| d.losses.iter().any(|l| l.why == LossReason::Encrypted));
        }
        e.completeness = Some(completeness_name(completeness).to_string());
        let created = result.map_or_else(Vec::new, |r| {
            r.written
                .into_iter()
                .filter(|w| w.written == Written::Created)
                .collect()
        });
        Done::Read(Box::new(ReadUnit {
            entry: e,
            completeness,
            out: Some(out),
            at_root: false,
            created,
            #[cfg(feature = "mail")]
            mail: None,
        }))
    }

    /// Opens and detects the unit's file of the source folder, never through a link. The
    /// outer error is the not-read reason (the file changed or could not be read: one bad
    /// source file never stops a run); the inner one a failed read.
    fn open_unit_file(
        &self,
        item: &UnitItem,
        detected: Option<(FormatId, Detection)>,
    ) -> Result<Result<rezzer_pipeline::Opened, OpenError>, String> {
        let (At::File { dirs, name } | At::MailFile { dirs, name }) = &item.at else {
            return Err("not a file of this folder".to_string());
        };
        let dir = self.source_dir(dirs)?;
        let Some(folder) = dir.as_ref().or(self.src_root.as_ref()) else {
            return Err("not a file of this folder".to_string());
        };
        let file = self.open_checked(folder, name, &item.stamp)?;
        let mut path = self.source.clone();
        path.extend(dirs);
        path.push(name);
        let injected = self
            .opts
            .hooks
            .open_error
            .as_ref()
            .and_then(|hook| hook(&item.address));
        let opened = match injected {
            Some(error) => Err(OpenError::Io(format!("{}: {error}", path.display()))),
            None => self
                .pipeline
                .open_file_detected(file, &path, None, detected),
        };
        match opened {
            // Reading the open file failed: a not-read line, and the run goes on. A file that
            // changed meanwhile (it grew while it was read) says so; else the I/O error is
            // named. Either way the line is no unit line, so every later run reads the file
            // again.
            Err(OpenError::Io(error)) => {
                Err(self.swapped(folder, name, item).unwrap_or_else(|| {
                    let shown = format!("{}: ", path.display());
                    format!(
                        "could not be read: {}",
                        error.strip_prefix(&shown).unwrap_or(&error)
                    )
                }))
            }
            other => Ok(other),
        }
    }

    /// Why the member, a ZIP archive, was not walked as a level: it is nested too deep, it is
    /// larger than `max_nested_container_bytes`, or zipguard refuses it (bytes in front of the
    /// archive, for example), in that order. Each depends only on the member's bytes and the
    /// settings, so the line is settled until one of them changes. `None` when none of them
    /// holds (the walk could not unpack it): then the member is tried again.
    fn nested_why(&self, member: &Member<'_>, bytes: &[u8]) -> Option<String> {
        let limits = &self.pipeline.config().limits;
        if member.nest + 1 > limits.max_container_depth {
            return Some(archive::nested_depth_why(limits.max_container_depth));
        }
        if member.size > limits.max_nested_container_bytes {
            return Some(archive::nested_size_why(
                member.size,
                limits.max_nested_container_bytes,
            ));
        }
        let max = usize::try_from(limits.max_container_entries).unwrap_or(usize::MAX);
        zipguard::SeekArchive::open(std::io::Cursor::new(bytes), max)
            .err()
            .map(|e| OpenFail::Bad(e).why())
    }

    /// Opens and detects an unpacked member, as bytes or from its temporary file, under the
    /// member's own name, so it detects as the member and never as the temporary file.
    fn open_member(&self, member: &mut Member<'_>) -> Result<rezzer_pipeline::Opened, OpenError> {
        match &mut member.payload {
            Payload::Bytes(bytes) => {
                self.pipeline
                    .open_bytes(&member.name, std::mem::take(bytes), None)
            }
            Payload::Spilled(temp) => {
                let file = self
                    .tmp
                    .open_file(OsStr::new(&temp.name))
                    .map_err(|e| OpenError::Io(format!("the unpacked member: {e}")))?
                    .ok_or_else(|| OpenError::Io("the unpacked member is gone".to_string()))?;
                self.pipeline.open_unpacked(file, &member.name)
            }
        }
    }

    /// The output folder of the level at `address`, opened from the output root by leaf.
    /// Folders made here have their parent synced (under the lock), so their names survive a
    /// crash before a journal line names a file in them.
    fn level_folder(&self, address: &str) -> Result<Folder, String> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        let mut segments = address.split('/');
        let first = segments.next().unwrap_or_default();
        let cannot = |path: &Path, e: io::Error| format!("cannot write {}: {e}", path.display());
        let mut folder = self
            .out_root
            .sub(first, false)
            .map_err(|e| cannot(self.out_root.path(), e))?;
        let mut at = first.to_string();
        for seg in segments {
            at = format!("{at}/{seg}");
            if made.contains(&at) {
                folder = folder
                    .sub(seg, false)
                    .map_err(|e| cannot(folder.path(), e))?;
                continue;
            }
            let (next, was_made) = sub_made(&folder, seg).map_err(|e| cannot(folder.path(), e))?;
            if was_made {
                self.sync(&folder)?;
            }
            made.insert(at.clone());
            folder = next;
        }
        Ok(folder)
    }

    /// Syncs the sub folders a unit wrote into (deepest first), its level folder and tmp.
    fn sync_unit(&self, out: &Folder, folders: &BTreeSet<Vec<&str>>) -> Result<(), String> {
        for dirs in folders.iter().rev() {
            let mut folder: Option<Folder> = None;
            for d in dirs {
                let next = folder
                    .as_ref()
                    .unwrap_or(out)
                    .sub(d, false)
                    .map_err(|err| format!("cannot open {}: {err}", out.path().display()))?;
                folder = Some(next);
            }
            if let Some(folder) = folder {
                self.sync(&folder)?;
            }
        }
        self.sync(out)?;
        self.sync(&self.tmp)
    }

    /// Opens the folder of a unit's file from the source root, never through a link; `None`
    /// for the source root itself. The error is the not-read reason.
    fn source_dir(&self, dirs: &[OsString]) -> Result<Option<Folder>, String> {
        let Some(root) = &self.src_root else {
            return Err("no source folder".to_string());
        };
        let mut folder: Option<Folder> = None;
        for d in dirs {
            let next = folder
                .as_ref()
                .unwrap_or(root)
                .sub_os(d)
                .map_err(|e| changed(&format!("folder {}", reason(&e))))?;
            folder = Some(next);
        }
        Ok(folder)
    }

    /// Opens the file `name` in `folder` (from [`Ctx::source_dir`]), never through a link, and
    /// checks it is the file the walk saw (its `stamp`). The error is the not-read reason.
    fn open_checked(
        &self,
        folder: &Folder,
        name: &OsStr,
        stamp: &str,
    ) -> Result<std::fs::File, String> {
        let file = match folder.open_file(name) {
            Ok(Some(file)) => file,
            Ok(None) => {
                let symlink = folder.meta(name).ok().flatten().is_some_and(|m| m.symlink);
                return Err(changed(if symlink {
                    "now a symbolic link"
                } else {
                    "now not a regular file"
                }));
            }
            Err(e) => return Err(changed(&reason(&e))),
        };
        let meta = file_meta(&file).map_err(|e| changed(&reason(&e)))?;
        // A content stamp (an `.emlx` message's hash) is checked by the read.
        if stamp_now(stamp, &meta).is_some_and(|now| now != stamp) {
            return Err(changed("size or time changed"));
        }
        Ok(file)
    }

    /// Why the unit's file `name` in `folder` is no longer the file the walk saw (looked at
    /// again, never through a link); `None` when it still is.
    fn swapped(&self, folder: &Folder, name: &OsStr, item: &UnitItem) -> Option<String> {
        match folder.meta(name) {
            Ok(None) => Some(changed("gone")),
            Err(e) => Some(changed(&reason(&e))),
            Ok(Some(m)) if m.symlink => Some(changed("now a symbolic link")),
            Ok(Some(m)) if m.kind != EntryKind::File => Some(changed("now not a regular file")),
            Ok(Some(m)) if stamp_now(&item.stamp, &m).is_some_and(|now| now != item.stamp) => {
                Some(changed("size or time changed"))
            }
            Ok(Some(_)) => None,
        }
    }
}

/// The not-read reason of a unit's file that changed after the walk.
fn changed(what: &str) -> String {
    format!("changed while Rezzer was reading: {what}")
}

/// `e` as a failed read with `why`.
fn failed<'w>(mut e: Entry, why: String) -> Done<'w> {
    e.completeness = Some(completeness_name(Completeness::Failed).to_string());
    e.why = Some(why);
    Done::Read(Box::new(ReadUnit {
        entry: e,
        completeness: Completeness::Failed,
        out: None,
        at_root: false,
        created: Vec::new(),
        #[cfg(feature = "mail")]
        mail: None,
    }))
}

/// The folders (as path parts, relative to where the read wrote) that hold the files `paths`:
/// each folder above a file, the deepest last.
fn folders_of<'p>(paths: impl Iterator<Item = &'p str>) -> BTreeSet<Vec<&'p str>> {
    let mut folders = BTreeSet::new();
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        for depth in 1..parts.len() {
            folders.insert(parts[..depth].to_vec());
        }
    }
    folders
}

/// Removes the files a read made new in `out` (never one it replaced or kept: those are
/// written again on resume), then the folders they were in when that leaves them empty.
/// Best effort: a file left behind is written again by the next read of the unit.
fn remove_created(out: &Folder, written: &[WrittenFile]) {
    remove_files(out, written, false);
}

/// The size of a written file for its journal record: known when its hash is (a file found on
/// disk without a hash has neither).
pub(crate) fn known_size(w: &WrittenFile) -> Option<u64> {
    (!w.sha256.is_empty()).then_some(w.size)
}

/// As [`remove_created`], for files a mail unit made under the output root: the shared
/// folders `mail/` and `attachment/` stay, also when they are empty, so a worker writing into
/// one never finds it gone.
fn remove_created_at_root(root: &Folder, written: &[WrittenFile]) {
    remove_files(root, written, true);
}

fn remove_files(out: &Folder, written: &[WrittenFile], keep_top: bool) {
    let mut folders: BTreeSet<Vec<&str>> = BTreeSet::new();
    for file in written.iter().filter(|w| w.written == Written::Created) {
        let parts: Vec<&str> = file.path.split('/').collect();
        if !parts.iter().all(|p| is_plain_component(OsStr::new(p))) {
            continue;
        }
        let Some((name, dirs)) = parts.split_last() else {
            continue;
        };
        in_folder(out, dirs, |folder| {
            let _ = folder.remove_file(OsStr::new(name));
        });
        let shared = |top: &str| keep_top && (top == MAIL_DIR || top == ATTACHMENT_DIR);
        for depth in 1..=dirs.len() {
            if depth == 1 && shared(dirs[0]) {
                continue;
            }
            folders.insert(dirs[..depth].to_vec());
        }
    }
    // Deepest first; `remove_dir` leaves a folder with entries alone.
    for dirs in folders.iter().rev() {
        if let Some((name, parent)) = dirs.split_last() {
            in_folder(out, parent, |folder| {
                let _ = folder.remove_dir(name);
            });
        }
    }
}

/// Calls `f` with the folder at `dirs` under `out`, opened never through a link; not when it
/// is not there.
fn in_folder(out: &Folder, dirs: &[&str], f: impl FnOnce(&Folder)) {
    let mut folder: Option<Folder> = None;
    for d in dirs {
        match folder.as_ref().unwrap_or(out).sub(d, false) {
            Ok(next) => folder = Some(next),
            Err(_) => return,
        }
    }
    f(folder.as_ref().unwrap_or(out));
}

impl Run<'_> {
    /// Appends `e` unless the journal already says the same, and keeps it in the map.
    fn record(&mut self, e: Entry) -> Result<(), String> {
        if self.entries.get(&e.address) == Some(&e) {
            return Ok(());
        }
        if self.journal_broken {
            return Err(JOURNAL_BROKEN.to_string());
        }
        if let Some(error) =
            (self.ctx.opts.hooks.journal_error.as_ref()).and_then(|h| h(&e.address))
        {
            self.journal_broken = true;
            return Err(format!("cannot write the journal: {error}"));
        }
        let journal = self
            .journal
            .as_mut()
            .expect("the journal is open while working");
        if let Err(err) = journal.append(&e) {
            self.journal_broken = true;
            return Err(format!("cannot write the journal: {err}"));
        }
        if e.kind == JournalKind::Unit {
            self.ctx.event(|| format!("append {}", e.address));
        }
        self.entries.insert(e.address.clone(), e);
        Ok(())
    }

    /// Walks the source: the folder (with every ZIP file in it as a container) or the run's own
    /// archive. Gives the walk and the counts of the containers skipped as unchanged.
    fn walk(&mut self, walk_opts: &WalkOptions) -> Result<(Walked, Carried), String> {
        let ctx = self.ctx;
        let limits = &ctx.pipeline.config().limits;
        let mut walked;
        let mut mailbox_carried = Carried::default();
        // The loss lines of carried mailboxes, carried unless this walk names them again.
        let mut box_losses: Vec<OldLoss> = Vec::new();
        let mut found: Vec<Archive> = Vec::new();
        #[cfg(feature = "mail")]
        if let Some(name) = &ctx.mbox_top {
            return self.walk_top_mbox(name, walk_opts);
        }
        match (&ctx.src_root, &ctx.top) {
            (Some(root), _) => {
                // What the journal knows of a file at this stamp: a unit or a container. Only
                // files new or changed since, and text units read again (see below), are opened
                // to detect an archive or an mbox.
                let known: HashMap<&str, &Entry> = self
                    .entries
                    .values()
                    .filter(|e| e.stamp.starts_with("f:"))
                    .map(|e| (e.source.as_str(), e))
                    .collect();
                let hidden = walk_opts.include_hidden;
                // An mbox file is a mailbox level only when the run reads mail.
                let mail_on = cfg!(feature = "mail") && !walk_opts.mail_as_files;
                // The text unit lines that stand at their stamp, for the read decision.
                let mut stood: HashSet<String> = HashSet::new();
                let mut detected: HashMap<String, (String, (FormatId, Detection))> = HashMap::new();
                // The container files that are mbox files, by source path.
                let mut mboxes: HashSet<String> = HashSet::new();
                let mut classify =
                    |folder: &Folder, name: &OsStr, meta: &rezzer_pipeline::Meta, rel: &str| {
                        ctx.event(|| format!("classify {rel}"));
                        let entry = known.get(rel).copied();
                        let was = entry.map(|e| {
                            (
                                e.kind == JournalKind::Level,
                                e.stamp.as_str(),
                                e.format == Some(FormatId::Mbox),
                            )
                        });
                        // An mbox level of a run that read mail, looked at again by one that
                        // does not. (An mbox read as a file by a run without mail is looked at
                        // again by one with mail through `text_read_again`.)
                        let stale = was.is_some_and(|(level, _, mbox)| mbox && level && !mail_on);
                        // An mbox level stays one unless detection says otherwise below.
                        if was.is_some_and(|(level, _, mbox)| level && mbox && mail_on) {
                            mboxes.insert(rel.to_string());
                        }
                        if let Some((level, stamp, _)) = was
                            && !stale
                        {
                            let now = file_stamp(meta);
                            let now = if level {
                                container_stamp(&now, hidden)
                            } else {
                                now
                            };
                            if stamp == now {
                                match entry.map(|e| (e, text_line(ctx, e, mail_on))) {
                                    Some((_, TextLine::ReadAgain)) => {}
                                    Some((e, TextLine::Stands)) => {
                                        stood.insert(e.address.clone());
                                        return level;
                                    }
                                    _ => return level,
                                }
                            }
                        }
                        // A file that cannot be read now stays what it was: an archive whose
                        // contents are unknown keeps its members' outputs (see `OpenFail`).
                        let unreadable = was.is_some_and(|(level, _, _)| level) && !stale;
                        let Ok(Some(file)) = folder.open_file(name) else {
                            return unreadable;
                        };
                        let zip = match may_be_zip(&file) {
                            Ok(zip) => zip,
                            Err(_) => return unreadable,
                        };
                        // Only a file that starts with a separator line is opened further.
                        let mbox = mail_on && !zip && starts_like_mbox(&file).unwrap_or(false);
                        if !zip && !mbox {
                            return false;
                        }
                        // Detected once, here: a file that is no container takes its detection
                        // to its read (`Job::detected`).
                        match ctx.pipeline.detect_file(&file, &name.to_string_lossy()) {
                            Ok(found) if found.0 == FormatId::Zip => {
                                mboxes.remove(rel);
                                true
                            }
                            Ok(found) if mail_on && found.0 == FormatId::Mbox => {
                                mboxes.insert(rel.to_string());
                                true
                            }
                            Ok(found) => {
                                detected.insert(rel.to_string(), (file_stamp(meta), found));
                                false
                            }
                            Err(_) => unreadable,
                        }
                    };
                // A mailbox whose message list is as the journal has it is carried whole: its
                // message lines are taken over, and none of its header blocks is read.
                let lines = lines_by_parent(&self.entries);
                let mut boxes = Carried::default();
                let mut check = |address: &str, stamp: &str| {
                    let lines = self.mailbox_unchanged(&lines, address, stamp)?;
                    boxes.units += lines.units.len() as u64;
                    boxes.keys.extend(lines.units);
                    box_losses.extend(lines.losses);
                    Some(lines.leaves)
                };
                walked = walk_folder_mail(
                    root,
                    &self.leaf,
                    limits,
                    walk_opts,
                    &mut classify,
                    &mut check,
                )
                .map_err(|e| format!("cannot list {}: {e}", ctx.source.display()))?;
                drop(classify);
                drop(check);
                drop(lines);
                self.text_stood = stood;
                if walked.cancelled {
                    return Ok((walked, Carried::default()));
                }
                // Each mailbox seen whole keeps its stamp after a clean end, walked or carried
                // (its level line is journalled again in every run, without a stamp).
                for m in &walked.mailboxes {
                    self.containers
                        .push((m.address.clone(), m.stamp.clone(), 0));
                }
                mailbox_carried = boxes;
                self.detected = detected;
                #[cfg(feature = "mail")]
                {
                    self.plain_folders = std::mem::take(&mut walked.plain_folders)
                        .into_iter()
                        .collect();
                }
                #[cfg(feature = "mail")]
                let places: HashMap<String, crate::walk::MboxPlace> =
                    std::mem::take(&mut walked.mbox_places)
                        .into_iter()
                        .map(|p| (p.address.clone(), p))
                        .collect();
                // The source paths of the mbox files that are mailbox levels, walked or carried.
                #[cfg(feature = "mail")]
                let mut mbox_rels: HashSet<String> = HashSet::new();
                for item in std::mem::take(&mut walked.containers) {
                    #[cfg(feature = "mail")]
                    if mboxes.contains(&item.source_rel) {
                        let place = places.get(&item.address).cloned();
                        let (address, rel) = (item.address.clone(), item.source_rel.clone());
                        self.walk_mbox(
                            item,
                            place,
                            "",
                            walk_opts,
                            &mut walked,
                            &mut mailbox_carried,
                        );
                        if walked.cancelled {
                            return Ok((walked, Carried::default()));
                        }
                        if self.mbox_levels.contains(&address) {
                            mbox_rels.insert(rel);
                        }
                        continue;
                    }
                    let At::File { dirs, name } = item.at else {
                        continue;
                    };
                    let mut path = ctx.source.clone();
                    path.extend(&dirs);
                    path.push(&name);
                    let depth = item.address.matches('/').count() as u32;
                    let archive = Archive {
                        address: item.address.clone(),
                        from: Origin::Folder {
                            dirs,
                            name: name.clone(),
                        },
                        stamp: item.stamp,
                        container: path.to_string_lossy().into_owned(),
                        prefix: String::new(),
                        nest: 1,
                        size: 0,
                        place: ZipPlace {
                            number: 0,
                            parent: item.parent,
                            title: name.to_string_lossy().into_owned(),
                            source_rel: item.source_rel,
                            depth,
                        },
                    };
                    found.push(archive);
                }
                #[cfg(feature = "mail")]
                msf_losses(&mut walked, &mbox_rels);
                #[cfg(feature = "mail")]
                self.key_loose(&mut walked);
            }
            (None, Some(top)) => {
                walked = Walked {
                    complete: true,
                    ..Walked::default()
                };
                let stamp = match top {
                    Top::File(file) => {
                        let meta = rezzer_pipeline::file_meta(file)
                            .map_err(|e| format!("cannot read {}: {e}", ctx.source.display()))?;
                        file_stamp(&meta)
                    }
                    // Bytes have no file time: their hash is their stamp, so the same bytes
                    // sent again are not opened again.
                    Top::Bytes(bytes) => format!("b:{}", hex(&Sha256::digest(bytes))),
                };
                let archive = Archive {
                    address: self.leaf.clone(),
                    from: Origin::Top,
                    stamp,
                    container: ctx.source_text.clone(),
                    prefix: String::new(),
                    nest: 1,
                    size: 0,
                    place: ZipPlace {
                        number: 0,
                        parent: String::new(),
                        title: self.title.clone(),
                        source_rel: String::new(),
                        depth: 0,
                    },
                };
                found.push(archive);
            }
            (None, None) => return Err("the run has no source".to_string()),
        }

        let mut carried = mailbox_carried;
        let known = self.known_members();
        for archive in found {
            if walked.cancelled {
                break;
            }
            self.walk_outermost(archive, &known, walk_opts, &mut walked, &mut carried)?;
        }
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked
            .levels
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked.losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        walked.unknown_levels.sort();
        // A carried mailbox's losses of its listing were named again by this walk, which
        // listed it: those lines are this walk's, the others (from reading its messages) are
        // carried with their keys. A loss is the same when its source and kind are: a key
        // depends on the order of the losses of one name, which differs between a walked and a
        // carried run. The writer gives this walk's losses keys the carried lines do not hold.
        let fresh: HashSet<(&str, &str)> = walked
            .losses
            .iter()
            .map(|l| (l.source_rel.as_str(), l.what.as_str()))
            .collect();
        for old in box_losses {
            if !fresh.contains(&(old.source.as_str(), old.what.as_str())) {
                carried.keys.push(old.key);
                carried.not_read += 1;
            }
        }
        Ok((walked, carried))
    }

    /// Walks the run's source mbox `name` (in the source folder, its folder) with the level
    /// code of an mbox in a folder ([`Run::walk_mbox`]): the same stamps, carry, losses and
    /// handle bound, at the run leaf, its mailbox path the file name as at a folder's top. A
    /// source whose split gives no message keeps its text: one text unit below the run level,
    /// not split again while it stays. An `<name>.msf` next to it is one not-read line naming
    /// the mailbox only; nothing else in the folder is looked at.
    #[cfg(feature = "mail")]
    fn walk_top_mbox(
        &mut self,
        name: &OsStr,
        walk_opts: &WalkOptions,
    ) -> Result<(Walked, Carried), String> {
        let ctx = self.ctx;
        let Some(root) = ctx.src_root.as_ref() else {
            return Err("the run has no source".to_string());
        };
        let cannot =
            |e: &dyn std::fmt::Display| format!("cannot read {}: {e}", ctx.source.display());
        let file = match root.open_file(name) {
            Ok(Some(file)) => file,
            Ok(None) => return Err(cannot(&"not a regular file")),
            Err(e) => return Err(cannot(&e)),
        };
        let meta = file_meta(&file).map_err(|e| cannot(&e))?;
        drop(file);
        let rel = name.to_string_lossy().into_owned();
        let mut msf = name.to_os_string();
        msf.push(MSF_SUFFIX);
        let msf_there = matches!(root.kind(&msf), Ok(Some(EntryKind::File)));
        let siblings = [name.to_os_string(), msf.clone()].map(|name| Sibling {
            name,
            kind: SiblingKind::Unit,
        });
        let leaves =
            plan_names(&siblings, crate::names::RESERVED_IN_LEVEL).map_err(|e| e.to_string())?;
        let leaf = self.leaf.clone();
        let item = UnitItem {
            address: leaf.clone(),
            parent: String::new(),
            leaf: leaf.clone(),
            source_rel: rel.clone(),
            size: meta.size,
            stamp: file_stamp(&meta),
            at: At::File {
                dirs: Vec::new(),
                name: name.to_os_string(),
            },
            mail: None,
        };
        let mut walked = Walked {
            complete: true,
            ..Walked::default()
        };
        let mut carried = Carried::default();
        let text_at = format!("{leaf}/{}", leaves[0]);
        // A text unit from an earlier failed split, while its file and line stand.
        let known_text = self.entries.get(&text_at).is_some_and(|e| {
            e.kind == JournalKind::Unit
                && e.source == rel
                && e.stamp == item.stamp
                && e.format == Some(FormatId::Text)
                && text_line(ctx, e, true) != TextLine::ReadAgain
        });
        if known_text {
            walked.units.push(item);
        } else {
            let path = mailstore::mailbox_path(
                mailstore::DirKind::Plain,
                &[(
                    crate::walk::mbox_file_segment(&rel),
                    mailstore::DirKind::Plain,
                )],
            )
            .unwrap_or_else(|| mailstore::MailboxPath(Vec::new()));
            let place = crate::walk::MboxPlace {
                address: leaf.clone(),
                path,
                account: None,
            };
            // The index's presence is part of the level's stamp: one that comes or goes walks
            // the source again, so its line comes or goes.
            let suffix = if msf_there { MSF_STAMP } else { "" };
            self.walk_mbox(
                item,
                Some(place),
                suffix,
                walk_opts,
                &mut walked,
                &mut carried,
            );
            if walked.cancelled {
                return Ok((walked, Carried::default()));
            }
        }
        // The run level, unless the split gave it or the carry took its line over (a text
        // source, a source that could not be read).
        if !walked.levels.iter().any(|l| l.address == leaf) && !carried.keys.contains(&leaf) {
            walked.levels.push(LevelItem {
                address: leaf.clone(),
                parent: String::new(),
                title: self.title.clone(),
                source_rel: String::new(),
            });
        }
        // The text unit goes below the run level.
        for unit in &mut walked.units {
            if unit.address == leaf {
                unit.address.clone_from(&text_at);
                unit.parent.clone_from(&leaf);
                unit.leaf.clone_from(&leaves[0]);
            }
        }
        // A loss of the run's own file is a line of the run level, as for a ZIP source.
        for loss in &mut walked.losses {
            if loss.address == leaf && loss.parent.is_empty() {
                loss.parent.clone_from(&leaf);
            }
        }
        if msf_there && self.mbox_levels.contains(&leaf) {
            let loss = WalkLoss {
                address: format!("{leaf}/{}", leaves[1]),
                parent: leaf.clone(),
                source_rel: msf.to_string_lossy().into_owned(),
                what: "file".to_string(),
                why: msf_why(&rel),
            };
            // A carried mbox carried the line too: this walk names it again.
            let key = format!("{leaf}//{}", leaves[1]);
            if let Some(at) = carried.keys.iter().position(|k| *k == key) {
                carried.keys.remove(at);
                carried.not_read = carried.not_read.saturating_sub(1);
            }
            walked.losses.push(loss);
        }
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked
            .levels
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked.losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        walked.unknown_levels.sort();
        Ok((walked, carried))
    }

    /// Walks the mbox file `item` (a container of the folder walk) as a mailbox level at
    /// `place`: carried whole when its level line has its file stamp and nothing under it is to
    /// be read again (it is not opened), else opened from the source folder handles, never
    /// through a link, split ([`MboxReader`]) and closed. The run keeps its place and identity
    /// ([`MboxFile`]) for the feeder. The stamp stored is the one of the open handle before the
    /// split, and only when the split saw the whole file: a change during the split gives the
    /// next walk another stamp, so the file is split again. `suffix` ends the level stamp (a
    /// source mbox's `.msf` index, see [`MSF_STAMP`]).
    #[cfg(feature = "mail")]
    #[allow(clippy::too_many_arguments)]
    fn walk_mbox(
        &mut self,
        item: UnitItem,
        place: Option<crate::walk::MboxPlace>,
        suffix: &str,
        walk_opts: &WalkOptions,
        walked: &mut Walked,
        carried: &mut Carried,
    ) {
        use crate::walk::{ContainerReader, MboxReader};
        let ctx = self.ctx;
        let limits = &ctx.pipeline.config().limits;
        let hidden = walk_opts.include_hidden;
        self.mbox_levels.insert(item.address.clone());
        let level_stamp = |stamp: &str| format!("{}{suffix}", container_stamp(stamp, hidden));
        if !self.force_walk.contains(&item.address)
            && self.container_unchanged(&item.address, &level_stamp(&item.stamp))
        {
            self.carry(&item.address, carried);
            self.carried_mboxes.insert(
                item.address.clone(),
                (item.clone(), place.clone(), suffix.to_string()),
            );
            return;
        }
        let lose = |why: String, walked: &mut Walked| {
            walked.unknown_levels.push(item.address.clone());
            walked.losses.push(WalkLoss {
                address: item.address.clone(),
                parent: item.parent.clone(),
                source_rel: item.source_rel.clone(),
                what: "file".to_string(),
                why,
            });
        };
        let At::File { dirs, name } = &item.at else {
            return;
        };
        let dir = match ctx.source_dir(dirs) {
            Ok(dir) => dir,
            Err(why) => return lose(why, walked),
        };
        let Some(folder) = dir.as_ref().or(ctx.src_root.as_ref()) else {
            return;
        };
        let file = match folder.open_file(name) {
            Ok(Some(file)) => file,
            Ok(None) => return lose(changed("now not a regular file"), walked),
            Err(e) => return lose(changed(&reason(&e)), walked),
        };
        let stamp_of = |file: &std::fs::File| file_meta(file).map(|m| file_stamp(&m)).ok();
        let Some(before) = stamp_of(&file) else {
            return lose(changed("its size and time cannot be read"), walked);
        };
        let (path, account) = place.map_or_else(
            || (mailstore::MailboxPath(Vec::new()), None),
            |p| (p.path, p.account),
        );
        ctx.event(|| format!("split {}", item.source_rel));
        let reader = MboxReader::new(&file, item.source_rel.clone(), path)
            .with_account(account)
            .with_number(self.mboxes.len());
        let got = reader.walk(&item.address, limits, walk_opts);
        let mut w = match got {
            Ok(w) => w,
            Err(e) => return lose(format!("could not be read: {}", reason(&e)), walked),
        };
        if w.cancelled {
            walked.cancelled = true;
            return;
        }
        for level in &mut w.levels {
            level.parent.clone_from(&item.parent);
        }
        let whole = w.complete && w.unknown_levels.is_empty();
        // A file whose split found no message is no mailbox: it stays a plain file unit, read
        // as the text it is (a memo that starts with `From ` and a header line). Its line then
        // says text, so the next run does not split it again while it stays.
        if whole && reader.messages_found() == 0 {
            self.mbox_levels.remove(&item.address);
            let found = (
                FormatId::Text,
                Detection {
                    confidence: rezzer_model::Confidence::Likely,
                    evidence: "starts like an mbox, but no line is a separator: plain text"
                        .to_string(),
                },
            );
            self.detected
                .insert(item.source_rel.clone(), (item.stamp.clone(), found));
            let (n, first) = reader.preamble_hints();
            if let Some(first) = first {
                let note = format!(
                    "possible mbox separators kept as text: {n} {} starting with From, the \
                     first is line {first}",
                    if n == 1 { "line" } else { "lines" }
                );
                self.text_notes
                    .insert(item.source_rel.clone(), (item.stamp.clone(), note));
            }
            walked.units.push(item);
            return;
        }
        // A mail file of a plain folder (named `.eml` or `.emlx`) that holds one message after
        // a `From ` line is a loose mail of that folder, as without the line: no level named
        // after the file.
        let mail_name = {
            let n = name.to_string_lossy().to_ascii_lowercase();
            n.ends_with(".eml") || n.ends_with(".emlx")
        };
        if whole
            && mail_name
            && reader.messages_found() == 1
            && w.units.len() == 1
            && w.losses.is_empty()
            && let Some(path) = self.plain_folders.get(&item.parent).cloned()
        {
            // A file of its folder, by its file stamp: while it stays, the next walk knows it
            // from its line and does not split it again; its read takes the message from the
            // file as this split does (`single_message`).
            self.mbox_levels.remove(&item.address);
            let mut unit = w.units.remove(0);
            if let Some(m) = unit.mail.as_deref_mut() {
                m.folder = path;
                // A plain folder is no layout, and a loose file no Takeout mbox: no labels.
                m.role = mailstore::MailboxRole::Unknown;
                m.labels.clear();
                m.takeout = false;
                m.source_format = rezzer_read_mail::SourceFormat::Eml;
                m.account = None;
                m.place.clone_from(&item.source_rel);
            }
            unit.address.clone_from(&item.address);
            unit.parent.clone_from(&item.parent);
            unit.leaf.clone_from(&item.leaf);
            unit.source_rel.clone_from(&item.source_rel);
            unit.stamp.clone_from(&item.stamp);
            unit.size = item.size;
            unit.at = item.at.clone();
            walked.units.push(unit);
            return;
        }
        walked.levels.extend(w.levels);
        walked.units.extend(w.units);
        walked.losses.extend(w.losses);
        walked.unknown_levels.extend(w.unknown_levels);
        if whole {
            self.containers
                .push((item.address.clone(), level_stamp(&before), 0));
        }
        self.mboxes.push(MboxFile {
            dirs: dirs.clone(),
            name: name.clone(),
            source_rel: item.source_rel.clone(),
            stamp: before,
            id: file_id(&file),
        });
    }

    /// What the journal knows of an archive member at its stamp: a unit or an archive of its
    /// own, by source path.
    fn known_members(&self) -> HashMap<String, (JournalKind, String)> {
        let settings = &self.ctx.settings;
        self.entries
            .values()
            .filter(|e| {
                e.stamp.starts_with("z:")
                    && (e.kind != JournalKind::NotRead || (e.settled && e.settings == *settings))
            })
            .map(|e| (e.source.clone(), (e.kind, e.stamp.clone())))
            .collect()
    }

    /// Walks the outermost archive `archive` ([`Run::walk_archive`]) with its own total and
    /// entry count, shared with the archives nested in it.
    fn walk_outermost(
        &mut self,
        archive: Archive,
        known: &HashMap<String, (JournalKind, String)>,
        walk_opts: &WalkOptions,
        walked: &mut Walked,
        carried: &mut Carried,
    ) -> Result<(), String> {
        let limits = &self.ctx.pipeline.config().limits;
        let mut shared = Shared {
            total: Total::new(limits),
            lines_left: limits.max_container_entries,
            unreadable: Vec::new(),
        };
        self.walk_archive(
            archive,
            None,
            None,
            &mut shared,
            known,
            walk_opts,
            walked,
            carried,
        )?;
        // A nested archive that could not be read may be read next time: no archive around it
        // is stored as unchanged, so the next run opens them and tries again.
        if !shared.unreadable.is_empty() {
            self.containers.retain(|(address, _, _)| {
                !shared
                    .unreadable
                    .iter()
                    .any(|lost| at_or_under(lost, address))
            });
        }
        Ok(())
    }

    /// Walks one archive: skipped as unchanged (its lines carried), or opened (from the source,
    /// or for a nested one from its open `parent`) and listed, then the archives nested in it,
    /// in archive order and depth first, so at most `max_container_depth` archives are open
    /// and at most `max_container_depth - 1` nested ones are held in memory at once, plus one
    /// member the walk unpacks to tell whether it is an archive. An archive that cannot be
    /// opened or passes a limit is one not-read line, and its contents are unknown.
    #[allow(clippy::too_many_arguments)]
    fn walk_archive(
        &mut self,
        mut archive: Archive,
        parent: Option<&mut archive::Open>,
        bytes: Option<Vec<u8>>,
        shared: &mut Shared,
        known: &HashMap<String, (JournalKind, String)>,
        walk_opts: &WalkOptions,
        walked: &mut Walked,
        carried: &mut Carried,
    ) -> Result<(), String> {
        let ctx = self.ctx;
        let limits = &ctx.pipeline.config().limits;
        if walk_opts.cancelled() {
            walked.cancelled = true;
            return Ok(());
        }
        let nested = archive.nest > 1;
        let stamp = if archive.stamp.is_empty() {
            String::new()
        } else {
            container_stamp(&archive.stamp, walk_opts.include_hidden)
        };
        if archive.nest > limits.max_container_depth {
            let why = archive::nested_depth_why(limits.max_container_depth);
            lose_archive(&archive, OpenFail::Why(why), shared, walked);
            return Ok(());
        }
        #[cfg(feature = "mail")]
        let forced = self.force_walk.contains(&archive.address);
        #[cfg(not(feature = "mail"))]
        let forced = false;
        if !stamp.is_empty() && !forced && self.container_unchanged(&archive.address, &stamp) {
            let mail = self.holds_mail(&archive.address);
            // An outermost archive that holds a mail is carried whole too: its mail lines join
            // the copy choice from the journal (each holds its key), and a group of them that
            // does not stand walks it after all (`mail::Run::walk_again`), from its own file,
            // with nothing else open. Without the mail feature such an archive is walked.
            if !nested && (!mail || cfg!(feature = "mail")) {
                self.carry(&archive.address, carried);
                #[cfg(feature = "mail")]
                if mail {
                    self.carried_archives
                        .insert(archive.address.clone(), archive);
                }
                return Ok(());
            }
            // A nested archive that holds a mail is walked whenever its outer archive is: a
            // walk after all would need the outer one open again, so it is never carried.
            // Another nested archive spends the total and the entry count of its outermost
            // one: it is carried only when it was walked whole and still fits, so the cut is
            // the one a fresh walk makes.
            if !mail
                && let Some((bytes, lines)) = self.carry_charge(&archive.address)
                && !shared.total.over
                && bytes <= shared.total.bytes_left
                && lines <= shared.lines_left
            {
                shared.total.bytes_left -= bytes;
                shared.lines_left -= lines;
                self.carry(&archive.address, carried);
                return Ok(());
            }
        }
        archive.place.number = self.archives.len();
        let opened = match parent {
            None => ctx.open_archive(&archive),
            Some(parent) => ctx.open_nested(parent, &archive, bytes),
        };
        let mut open = match opened {
            Ok(open) => open,
            Err(fail) => {
                if nested && matches!(fail, OpenFail::Unreadable(_)) {
                    shared.unreadable.push(archive.address.clone());
                }
                lose_archive(&archive, fail, shared, walked);
                return Ok(());
            }
        };
        let hidden = walk_opts.include_hidden;
        // The bytes detection unpacked, kept for the walk of each nested archive so it is
        // unpacked once: at most `max_nested_container_bytes` in all, and only for archives
        // within the depth. A nested archive's bytes move from here into its open archive, so
        // this cache and the nested archive open below it hold at most one such amount together.
        let mut cache: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut cache_left = limits.max_nested_container_bytes;
        let keep = archive.nest < limits.max_container_depth;
        let mut classify =
            |index: usize, info: &zipguard::EntryInfo, rel: &str, read: &mut ReadMember<'_>| {
                ctx.event(|| format!("classify {rel}"));
                let (nested, bytes) = is_nested_zip(ctx, known, hidden, info, rel, read);
                if let Some(bytes) = bytes
                    && keep
                    && bytes.len() as u64 <= cache_left
                {
                    cache_left -= bytes.len() as u64;
                    cache.insert(index, bytes);
                }
                nested
            };
        let w = open.walk_with(
            &archive.address,
            limits,
            walk_opts,
            &mut shared.total,
            &mut classify,
        );
        drop(classify);
        if w.cancelled {
            walked.cancelled = true;
            return Ok(());
        }
        let lines = (w.units.len() + w.levels.len() + w.losses.len()) as u64;
        if nested && lines > shared.lines_left {
            let why = archive::nested_entries_why(limits.max_container_entries);
            lose_archive(&archive, OpenFail::Why(why), shared, walked);
            return Ok(());
        }
        shared.lines_left = shared.lines_left.saturating_sub(lines);
        #[cfg_attr(not(feature = "mail"), allow(unused_mut))]
        let mut units = w.units;
        #[cfg(feature = "mail")]
        self.key_members(&mut units, &mut open, &archive, walk_opts);
        walked.units.extend(units);
        walked.levels.extend(w.levels);
        walked.losses.extend(w.losses);
        self.containers
            .push((archive.address.clone(), stamp, archive.size));
        let number = archive.place.number;
        let (container, prefix, nest) = (
            archive.container.clone(),
            archive.prefix.clone(),
            archive.nest,
        );
        self.archives.push(archive);
        for child in w.containers {
            let At::Member { index, .. } = child.at else {
                continue;
            };
            // Taken out first, so a nested archive that is carried frees its bytes at once.
            let bytes = cache.remove(&index);
            let Some(Ok(parts)) = open.entries().get(index).map(|e| e.parts.clone()) else {
                continue;
            };
            let depth = child.address.matches('/').count() as u32;
            let nested = Archive {
                address: child.address,
                from: Origin::Nested {
                    parent: number,
                    index,
                },
                stamp: child.stamp,
                container: container.clone(),
                prefix: format!("{prefix}{}/", parts.join("/")),
                nest: nest + 1,
                size: child.size,
                place: ZipPlace {
                    number: 0,
                    parent: child.parent,
                    title: parts.last().cloned().unwrap_or_default(),
                    source_rel: child.source_rel,
                    depth,
                },
            };
            self.walk_archive(
                nested,
                Some(&mut open),
                bytes,
                shared,
                known,
                walk_opts,
                walked,
                carried,
            )?;
            if walked.cancelled {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The bytes and lines the nested archive at `address` spent when it was walked: the
    /// declared sizes of its units and of the archives nested in it, and its lines. `None`
    /// when it was cut by the total or holds an archive that was not read, so it is walked
    /// again.
    fn carry_charge(&self, address: &str) -> Option<(u64, u64)> {
        let (mut bytes, mut lines) = (0u64, 0u64);
        for (k, e) in self
            .entries
            .range::<str, _>((
                std::ops::Bound::Included(address),
                std::ops::Bound::Unbounded,
            ))
            .take_while(|(k, _)| k.starts_with(address))
            .filter(|(k, _)| at_or_under(k, address))
        {
            lines += 1;
            match e.kind {
                JournalKind::Unit => bytes = bytes.saturating_add(e.size),
                JournalKind::Level if k != address && e.stamp.starts_with("z:") => {
                    bytes = bytes.saturating_add(e.size);
                }
                JournalKind::Level | JournalKind::Page => {}
                JournalKind::NotRead => {
                    let why = e.why.as_deref().unwrap_or_default();
                    if e.settled && !k.contains("//") {
                        // A member settled as not read: planned like a unit.
                        bytes = bytes.saturating_add(e.size);
                    } else if e.what.as_deref() == Some(ARCHIVE_WHAT) || why.starts_with(TOTAL_WHY)
                    {
                        return None;
                    }
                }
            }
        }
        Some((bytes, lines))
    }

    /// Whether the container at `address` is as the journal has it: its level line has this
    /// `stamp` (stored only after a run that read all of it) and these settings, and no line
    /// under it would be read again (see [`read_again`]; a member that could not be read).
    /// Then it is not opened at all.
    fn container_unchanged(&self, address: &str, stamp: &str) -> bool {
        let ctx = self.ctx;
        let Some(level) = self.entries.get(address) else {
            return false;
        };
        if level.kind != JournalKind::Level
            || level.stamp != stamp
            || level.settings != ctx.settings
        {
            return false;
        }
        let registry = ctx.pipeline.registry();
        let under = || {
            self.entries
                .range::<str, _>((
                    std::ops::Bound::Included(address),
                    std::ops::Bound::Unbounded,
                ))
                .take_while(|(k, _)| k.starts_with(address))
                .filter(|(k, _)| at_or_under(k, address))
        };
        // Archives inside that were not read (one line `<parent>//<leaf>` each): the old lines
        // under them stay as they were and say nothing about this archive now. Leaving them out
        // is safe because this check runs only after the stamp check above: the archive's
        // stamp is stored only after a run that walked it, and a run in which an inner archive
        // was `Unreadable` (an I/O error, a change while read) stores no stamp for any archive
        // around it (see `walk`). So only a loss that comes from the bytes and the settings
        // (damaged, past a limit) can be left out here, and that loss stays while they stay.
        let lost: Vec<String> = under()
            .filter(|(k, e)| {
                e.kind == JournalKind::NotRead
                    && e.what.as_deref() == Some(ARCHIVE_WHAT)
                    && k.contains("//")
            })
            .map(|(k, _)| k.replacen("//", "/", 1))
            .collect();
        under()
            .filter(|(k, _)| !lost.iter().any(|l| at_or_under(k, l)))
            .all(|(k, e)| match e.kind {
                JournalKind::Level => e.settings == ctx.settings,
                // A thread overview of the run root is written again at the end of every run.
                JournalKind::Page => true,
                // A mail's outputs are under the output root, outside the level: one that is
                // gone reads the mailbox again, as for a carried mailbox.
                JournalKind::Unit => {
                    e.settings == ctx.settings
                        && !read_again(e, registry, ctx.request.password.is_some())
                        && (e.mail.is_none() || outputs_there(&ctx.out_root, e))
                }
                // A walk loss is the same for the same archive, and so is a member settled as
                // not read; a member not read for another reason is tried again.
                JournalKind::NotRead => {
                    (k.contains("//") && !is_removed_marker(e))
                        || (e.settled && e.settings == ctx.settings)
                }
            })
    }

    /// The message lines of the mailbox at `address` when the journal holds it unchanged at
    /// `stamp`: its level line has this stamp (stored only after a run that walked its message
    /// list whole and ended clean) and these settings, and no message line would be read
    /// again (see [`unchanged`]: the reader, a cut, an output that is gone). Gives its message
    /// lines: the unit keys to carry, their output leaves, and its loss lines (carried unless
    /// this run's walk names them again). `lines` are the journal's lines by parent
    /// ([`lines_by_parent`]).
    ///
    /// Only the mailbox's own message lines count and are carried ([`is_message_line`]): its
    /// child levels (a Maildir++ `.Sent`, a child `.mbox`) and the plain files next to its
    /// messages are walked as always. A message that was not read (a not-read line of a unit)
    /// is tried again, so its mailbox is walked.
    fn mailbox_unchanged(
        &self,
        lines: &HashMap<&str, Vec<(&str, &Entry)>>,
        address: &str,
        stamp: &str,
    ) -> Option<MailboxLines> {
        let ctx = self.ctx;
        let level = self.entries.get(address)?;
        if level.kind != JournalKind::Level
            || level.stamp != stamp
            || level.settings != ctx.settings
        {
            return None;
        }
        let registry = ctx.pipeline.registry();
        let password = ctx.request.password.is_some();
        let mut got = MailboxLines {
            units: Vec::new(),
            leaves: Vec::new(),
            losses: Vec::new(),
        };
        for (k, e) in lines.get(address).map_or(&[][..], Vec::as_slice) {
            match is_message_line(k, e, &level.source) {
                MessageLine::No => {}
                MessageLine::Unit => {
                    if !line_stands(e, &ctx.settings, registry, password, &ctx.out_root) {
                        return None;
                    }
                    let leaf = k.strip_prefix(address)?.strip_prefix('/')?;
                    got.leaves.push(leaf.to_string());
                    got.units.push((*k).to_string());
                }
                MessageLine::Loss => got.losses.push(OldLoss {
                    key: (*k).to_string(),
                    source: e.source.clone(),
                    what: e.what.clone().unwrap_or_default(),
                }),
                MessageLine::NotRead => return None,
            }
        }
        Some(got)
    }

    /// Takes every line at or under the unchanged container `address` over as it is.
    /// Whether a line at or under `address` is a mail's (see [`Run::walk_archive`]).
    fn holds_mail(&self, address: &str) -> bool {
        self.entries
            .range::<str, _>((
                std::ops::Bound::Included(address),
                std::ops::Bound::Unbounded,
            ))
            .take_while(|(k, _)| k.starts_with(address))
            .filter(|(k, _)| at_or_under(k, address))
            .any(|(_, e)| e.mail.is_some())
    }

    fn carry(&mut self, address: &str, carried: &mut Carried) {
        for (k, e) in self
            .entries
            .range::<str, _>((
                std::ops::Bound::Included(address),
                std::ops::Bound::Unbounded,
            ))
            .take_while(|(k, _)| k.starts_with(address))
            .filter(|(k, _)| at_or_under(k, address))
        {
            carried.keys.push(k.clone());
            match e.kind {
                JournalKind::Unit => carried.units += 1,
                JournalKind::NotRead => carried.not_read += 1,
                JournalKind::Level | JournalKind::Page => {}
            }
        }
    }

    /// Walks, journals levels and losses, then reads every unit that is not unchanged on the
    /// worker pool. Gives whether a cancel stopped it; an error is a write failure, which
    /// stops the run.
    fn work(&mut self) -> Result<bool, String> {
        let ctx = self.ctx;
        ctx.opts
            .progress
            .update(|p| p.phase = "walking".to_string());
        // The message files the journal's unit lines hashed, at the stamp they had then.
        let seen_files: BTreeMap<String, (String, String)> = self
            .entries
            .values()
            .filter(|e| e.kind == JournalKind::Unit)
            .filter_map(|e| e.seen.as_ref())
            .map(|s| (s.source.clone(), (s.stamp.clone(), s.sha256.clone())))
            .collect();
        let walk_opts = WalkOptions {
            include_hidden: ctx.opts.include_hidden,
            skip: self.skip,
            password_given: ctx.request.password.is_some(),
            cancel: Some(ctx.request.cancel.clone()),
            mail_as_files: !reads_mail(ctx.pipeline.registry()),
            seen_files: std::sync::Arc::new(seen_files),
        };
        #[cfg_attr(not(feature = "mail"), allow(unused_mut))]
        let (mut walked, mut carried) = self.walk(&walk_opts)?;
        // A stop during the walk (or right after it) journals nothing of it: the run ends
        // stopped, and the next one walks again.
        if walked.cancelled || ctx.request.cancel.is_cancelled() {
            return Ok(true);
        }
        // The keys of the mail units, and the forwarders read again because a forward changed
        // hands: they join the copy choice as groups that do not stand.
        #[cfg(feature = "mail")]
        {
            self.set_mail_keys(&walked, &carried);
            self.plan_forwarders(&walked, &carried);
        }
        // The copy choice: which copy of each mail is read, before anything is journalled.
        #[cfg(feature = "mail")]
        let copies = self.plan_copies(&mut walked, &mut carried, &walk_opts);
        #[cfg(not(feature = "mail"))]
        let copies = CopyPlan::default();
        if walked.cancelled || ctx.request.cancel.is_cancelled() {
            return Ok(true);
        }
        self.allow_appends(&walked)?;

        for level in &walked.levels {
            self.titles
                .insert(level.address.clone(), level.title.clone());
            let mut e = ctx.entry(
                JournalKind::Level,
                level.address.clone(),
                level.parent.clone(),
                level.source_rel.clone(),
            );
            e.title = Some(level.title.clone());
            if self.mbox_levels.contains(&level.address) {
                e.format = Some(FormatId::Mbox);
            }
            // The overview stays named until the end of the run writes it again (and a line
            // that waits for its old overview to move keeps waiting). A container's stamp is
            // stored only when a run read all of it (see `stamp_containers`).
            if let Some(previous) = self.entries.get(&level.address) {
                if previous.kind == JournalKind::Level {
                    e.outputs = previous.outputs.clone();
                    e.pending = previous.pending.clone();
                    // A container walked at the stamp its line already holds (a mailbox or an
                    // archive with mail is walked every run) keeps it: the line stays as it
                    // is, and an unchanged store appends nothing (Review Focus 2). A stamp
                    // that differs, or other settings, are stored only by a run that read all
                    // of it (`stamp_containers`).
                    if previous.settings == ctx.settings
                        && self.containers.iter().any(|(a, stamp, size)| {
                            *a == level.address
                                && *stamp == previous.stamp
                                && *size == previous.size
                        })
                    {
                        e.stamp.clone_from(&previous.stamp);
                        e.size = previous.size;
                    }
                } else {
                    // A file that is a level now (a text file replaced by an archive of its
                    // name): its old outputs wait in `pending` for the removal.
                    let mut pending: BTreeMap<&str, &Output> = BTreeMap::new();
                    for o in previous.outputs.iter().chain(&previous.pending) {
                        pending.entry(o.path.as_str()).or_insert(o);
                    }
                    e.pending = pending.into_values().cloned().collect();
                }
            }
            self.record(e)?;
        }
        // The lines of copies that are not read and own nothing (new copies).
        for e in copies.now {
            self.record(e)?;
        }
        let reserved: HashSet<&str> = carried.keys.iter().map(String::as_str).collect();
        let keys = loss_keys(&walked.losses, &reserved);
        for (loss, key) in walked.losses.iter().zip(&keys) {
            let key = key.clone();
            let mut e = ctx.entry(
                JournalKind::NotRead,
                key,
                loss.parent.clone(),
                loss.source_rel.clone(),
            );
            e.what = Some(loss.what.clone());
            e.why = Some(loss.why.clone());
            self.record(e)?;
            self.summary.not_read += 1;
        }
        let mut present: HashSet<String> = keys.into_iter().collect();
        present.extend(walked.units.iter().map(|u| u.address.clone()));
        present.extend(walked.levels.iter().map(|l| l.address.clone()));
        present.extend(carried.keys);
        self.summary.not_read += carried.not_read;
        self.seen = Some(Seen {
            present,
            complete: walked.complete,
            unknown: walked.unknown_levels.clone(),
            hidden: walked
                .losses
                .iter()
                .filter(|l| l.why == HIDDEN_WHY)
                .map(|l| l.source_rel.clone())
                .collect(),
        });

        // A copy that is not read is part of its mail's unit: it counts nowhere.
        let total = (walked.units.len() - copies.skip.len()) as u64 + carried.units;
        self.summary.units = total;
        self.summary.unchanged += carried.units;
        ctx.opts.progress.update(|p| {
            p.phase = "reading".to_string();
            p.total = Some(total);
        });
        ctx.opts.progress.advance(carried.units, &self.summary);
        let registry = ctx.pipeline.registry();
        let mut todo = Vec::new();
        // Standing mail lines whose message file the walk saw at another file stamp with the
        // same message: they take the new stamp, so the next walk does not hash it again.
        #[cfg(feature = "mail")]
        let mut seen_again: Vec<Entry> = Vec::new();
        for item in &walked.units {
            if copies.skip.contains(&item.address) {
                // A copy line of a group that stands is not journalled again: its file stamp
                // is kept up to date all the same.
                #[cfg(feature = "mail")]
                seen_again.extend(mail::seen_again(self.entries.get(&item.address), item));
                continue;
            }
            // The walk detected this file (it was new, changed, or a text unit read again) as
            // another format than its line says: its line no longer stands (a memo a run
            // without the mail reader journalled as an mbox is text now).
            let redetected = self.entries.get(&item.address).is_some_and(|e| {
                self.detected
                    .get(&item.source_rel)
                    .is_some_and(|(stamp, found)| *stamp == item.stamp && Some(found.0) != e.format)
            });
            if settled(self.entries.get(&item.address), item, &ctx.settings) {
                self.summary.not_read += 1;
                ctx.opts.progress.advance(1, &self.summary);
                continue;
            }
            let entry = self.entries.get(&item.address);
            // A text line the walk found standing at this stamp was looked at in this run
            // already (its outputs too): nothing changed it since.
            let stood = self.text_stood.contains(&item.address)
                && entry.is_some_and(|e| e.kind == JournalKind::Unit && e.stamp == item.stamp);
            let stands = !redetected
                && (stood
                    || unchanged(
                        entry,
                        item,
                        &ctx.settings,
                        registry,
                        ctx.request.password.is_some(),
                        &ctx.out_root,
                    ));
            if stands && !copies.reread.contains(&item.address) {
                self.summary.unchanged += 1;
                ctx.opts.progress.advance(1, &self.summary);
                #[cfg(feature = "mail")]
                seen_again.extend(mail::seen_again(entry, item));
            } else {
                // A forwarder read again only because a forward changed hands.
                #[cfg(feature = "mail")]
                if stands && self.forced_addresses.contains(&item.address) {
                    mail::count_mail_read_again();
                }
                todo.push(item);
            }
        }
        #[cfg(feature = "mail")]
        for line in seen_again {
            self.record(line)?;
        }
        ctx.opts.progress.start_reading(todo.len() as u64);
        #[cfg(not(feature = "mail"))]
        if todo.is_empty() {
            self.stamp_containers()?;
            return Ok(false);
        }
        let (error, stopped) = self.read_units(todo, false);
        // The derived phase: the parts of the mails read, each once (and those whose naming
        // mails changed, through a donor).
        #[cfg(feature = "mail")]
        let (error, stopped) = self.after_mails(error, stopped, &walked, &walk_opts);
        match error {
            Some(error) => Err(error),
            None if stopped || ctx.request.cancel.is_cancelled() => Ok(true),
            None => {
                self.stamp_containers()?;
                Ok(false)
            }
        }
    }

    /// Reads the units `todo` on the worker pool and journals them (or, with `parts_only`, takes
    /// their derived parts alone, see [`Job::parts_only`]). Gives the error that stopped the
    /// run and whether a cancel left units unread.
    #[cfg_attr(not(feature = "mail"), allow(unused_variables))]
    fn read_units(&mut self, todo: Vec<&UnitItem>, parts_only: bool) -> (Option<String>, bool) {
        if todo.is_empty() {
            return (None, false);
        }
        let ctx = self.ctx;
        // No more workers than units to read.
        let workers = ctx.opts.workers.clamp(1, todo.len());
        let mut feed = Feeder {
            run: self,
            todo: todo.into_iter(),
            slots: HashSet::new(),
            error: None,
            journal_broken: false,
            stopped: false,
            open: Vec::new(),
            broken: HashMap::new(),
            mbox: None,
            mbox_broken: HashMap::new(),
            mbox_handles: Arc::default(),
            #[cfg(feature = "mail")]
            parts_only,
        };
        pool::run(workers, &mut feed, &|job| ctx.read(job));
        let (error, stopped) = (feed.error.take(), feed.stopped);
        let most = feed.mbox_handles.most.load(Ordering::SeqCst);
        // The count of the run's unit pool (a donor pool opens at most what it did).
        if !parts_only {
            MBOX_HANDLES_MOST.with(|c| c.set(most));
        }
        (error, stopped)
    }

    /// Stores in the run file the most lines the journal may hold by the end of this run, before
    /// the first line is appended, so navigation never reads fewer lines than the run wrote.
    /// The lines this run may append, by where they come from (each a line per key at most):
    /// - a line per level, per walk loss and per unit of the walk (each unit is journalled
    ///   once: read, not read or settled), and a line per container stamped at the end;
    /// - the write-ahead of the pages: a line per level line, in each of its two passes (see
    ///   [`Run::end`]); the level lines are the old ones and the walk's;
    /// - a removed-file line per old line that the walk no longer gives.
    ///
    /// The lines of the thread overviews are not counted here: [`Run::write_overviews`] raises
    /// the bound by their number before it appends them, when the threads are known.
    ///
    /// A walk key and an old key of the same address are both counted, so the bound is never
    /// short; it is exact only after the compaction at the end, which stores the line count.
    fn allow_appends(&mut self, walked: &Walked) -> Result<(), String> {
        let old = self.entries.len() as u64;
        let len = |n: usize| n as u64;
        let levels = old.saturating_add(len(walked.levels.len()));
        let appends = len(walked.levels.len())
            .saturating_add(len(walked.losses.len()))
            .saturating_add(len(walked.units.len()))
            .saturating_add(len(self.containers.len()))
            .saturating_add(levels.saturating_mul(2))
            .saturating_add(old);
        let bound = self.journal_lines.saturating_add(appends);
        self.run_file.journal_lines = Some(bound);
        self.run_file
            .store(self.state)
            .map_err(|e| format!("cannot write the run file: {e}"))?;
        self.journal_lines = bound;
        Ok(())
    }

    /// Stores each container's stamp in its level line, after a run that read all of it.
    fn stamp_containers(&mut self) -> Result<(), String> {
        for (address, stamp, size) in std::mem::take(&mut self.containers) {
            let Some(previous) = self.entries.get(&address) else {
                continue;
            };
            if previous.kind != JournalKind::Level
                || (previous.stamp == stamp && previous.size == size)
            {
                continue;
            }
            // A nested archive's level line keeps its declared size: a later run that carries
            // it spends that much of the outermost archive's total (see `carry_charge`).
            let mut e = previous.clone();
            e.stamp = stamp;
            e.size = size;
            self.record(e)?;
        }
        Ok(())
    }

    /// Names in `e.pending` every output the unit's last line named (or still had pending)
    /// that `e` does not name: the line that stops naming an output keeps track of it until
    /// the end of a complete run moves it, so no way a run ends loses it.
    fn carry_pending(&self, e: &mut Entry) {
        let Some(previous) = self.entries.get(&e.address) else {
            return;
        };
        let named: HashSet<&str> = e.outputs.iter().map(|o| o.path.as_str()).collect();
        let mut pending: BTreeMap<&str, &Output> = BTreeMap::new();
        for o in previous.outputs.iter().chain(&previous.pending) {
            if !named.contains(o.path.as_str()) {
                pending.entry(o.path.as_str()).or_insert(o);
            }
        }
        e.pending = pending.into_values().cloned().collect();
    }

    /// Journals a unit that was walked but not read.
    fn not_read(&mut self, item: &UnitItem, why: String) -> Result<(), String> {
        let e = self.not_read_entry(item, why);
        self.record_not_read(e)
    }

    /// A donor (a unit read for its derived parts alone) that cannot be read: its not-read
    /// line waits with the held lines (F1), keeps its outputs and its last stamp, and so the
    /// next run reads it in full and claims its parts. Without it the part would keep the
    /// names of a holder that is gone, and nothing would read the donor again.
    #[cfg(feature = "mail")]
    fn donor_not_read(&mut self, item: &UnitItem, why: String) {
        let e = self.not_read_entry(item, why);
        self.held_lines.push(e);
        // The donor stood (counted unchanged); it is not read now.
        self.summary.unchanged = self.summary.unchanged.saturating_sub(1);
        self.summary.not_read += 1;
    }

    /// The not-read line of a unit that was walked but not read.
    fn not_read_entry(&self, item: &UnitItem, why: String) -> Entry {
        let mut e = self.ctx.entry(
            JournalKind::NotRead,
            item.address.clone(),
            item.parent.clone(),
            item.source_rel.clone(),
        );
        e.what = Some("file".to_string());
        e.why = Some(why);
        // The outputs of the last read stay named: a file being written during the run must
        // not lose them. The unit is read again on the next run (the line is no unit line).
        if let Some(previous) = self.entries.get(&item.address) {
            e.outputs = previous.outputs.clone();
            e.pending = previous.pending.clone();
            // The stamp of the last read stays too, so the read that finally replaces the
            // outputs still sees that the unit's source moved (see `Feeder::take`).
            if matches!(previous.kind, JournalKind::Unit | JournalKind::NotRead) {
                e.stamp = previous.stamp.clone();
            }
            // A holder of derived parts or forwards keeps the mail of its last line (G1): it may
            // still hold them, so their names stay in this run, and the read that finally
            // replaces the line compares against them (a part it no longer holds is seen).
            #[cfg(feature = "mail")]
            if self.holds(&item.address) {
                e.mail = previous.mail.clone();
            }
        }
        // A copy that takes over from a read copy that is gone: the mail's document stays,
        // named here, until this copy is read.
        #[cfg(feature = "mail")]
        if let Some(old) = self
            .inherit
            .get(&item.address)
            .and_then(|a| self.entries.get(a))
        {
            for o in &old.outputs {
                if !e.outputs.iter().any(|x| x.path == o.path) {
                    e.outputs.push(o.clone());
                }
            }
            e.outputs.sort_by(|a, b| a.path.cmp(&b.path));
        }
        #[cfg(feature = "mail")]
        self.leave_unit_documents(item, &mut e);
        e
    }

    /// Journals a member settled as not read (see [`Done::Settled`]): its stamp, size and the
    /// settings say when it is to be read again.
    fn not_read_settled(&mut self, item: &UnitItem, why: String, what: &str) -> Result<(), String> {
        let mut e = self.ctx.entry(
            JournalKind::NotRead,
            item.address.clone(),
            item.parent.clone(),
            item.source_rel.clone(),
        );
        e.what = Some(what.to_string());
        e.why = Some(why);
        e.settled = true;
        e.stamp = item.stamp.clone();
        e.size = item.size;
        if let Some(previous) = self.entries.get(&item.address) {
            e.outputs = previous.outputs.clone();
            e.pending = previous.pending.clone();
        }
        self.record_not_read(e)
    }

    /// Journals the not-read line `e` of a unit, or (a unit whose last line named derived
    /// parts or forwards) keeps it for the end of the derived phase, so a stop before then
    /// leaves the last line and the next run sees the change again (N1).
    fn record_not_read(&mut self, e: Entry) -> Result<(), String> {
        #[cfg(feature = "mail")]
        if self.holds(&e.address) {
            self.held_lines.push(e);
            self.summary.not_read += 1;
            return Ok(());
        }
        self.record(e)?;
        self.summary.not_read += 1;
        Ok(())
    }

    /// Ends the run in the order of the module docs: drop the lines the walk no longer gives,
    /// the overviews, the removals, then the compaction. `clean` says the work ended without a
    /// stop or an error; only then, and only after a complete walk, is anything dropped or
    /// removed. Gives the run's message, if it has one.
    fn end(&mut self, state: &Folder, clean: bool) -> Result<Option<String>, String> {
        let Some(mut journal) = self.journal.take() else {
            return Ok(None);
        };
        let journal_error = |e: io::Error| format!("cannot write the journal: {e}");
        let clean = clean && !self.ctx.request.cancel.is_cancelled();
        let walked = self.seen.is_some();
        let finished = clean && self.seen.as_ref().is_some_and(|s| s.complete);
        let unknown = self
            .seen
            .as_ref()
            .map(|s| s.unknown.clone())
            .unwrap_or_default();
        let seen = self.seen.take().filter(|_| clean);
        let mut notes = Vec::new();
        let mut dropped = None;
        match &seen {
            Some(seen) if seen.complete => dropped = Some(self.drop_absent(seen)),
            Some(_) => notes.push(CUT_WALK_NOTE.to_string()),
            None => {}
        }
        // The lines of removed files that stayed in place last time are expected to stay
        // again, so a run that cannot move them writes each page once.
        let expected: BTreeMap<String, Entry> = dropped
            .iter()
            .flatten()
            .filter(|(_, e)| is_removed_marker(e))
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        // After a failed append no page is written: its write-ahead would need more appends,
        // and it would count from lines the journal may not hold. The pages stay as the last
        // run left them; the next run writes them.
        if self.journal_broken {
            notes.push(JOURNAL_BROKEN_PAGES.to_string());
        }
        if walked && !self.journal_broken {
            self.ctx
                .opts
                .progress
                .update(|p| p.phase = "writing overviews".to_string());
            self.write_overviews(finished, &unknown, &expected, &mut journal, &mut notes)?;
        }
        if let (Some(seen), Some(dropped)) = (&seen, dropped) {
            let keys: Vec<String> = dropped.keys().cloned().collect();
            self.remove(state, seen, &mut journal, dropped, &mut notes)?;
            // What stayed in place is counted and listed; when that is not what the pages
            // expected, they are written again, and the pages they no longer name move.
            let stayed: BTreeMap<String, Entry> = keys
                .into_iter()
                .filter_map(|k| {
                    let e = self.entries.get(&k).filter(|e| is_removed_marker(e))?;
                    Some((k, e.clone()))
                })
                .collect();
            if stayed != expected {
                self.write_overviews(
                    finished,
                    &unknown,
                    &BTreeMap::new(),
                    &mut journal,
                    &mut notes,
                )?;
                let mut more = Vec::new();
                self.remove(state, seen, &mut journal, BTreeMap::new(), &mut more)?;
                for note in more {
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                }
            }
        }
        self.drop_dead_pages();
        journal.finish().map_err(journal_error)?;
        // The moves are durable by now: only now does the journal stop naming them.
        self.ctx.event(|| "compact".to_string());
        let journal = compact(state, &self.entries, journal).map_err(journal_error)?;
        drop(journal);
        // One line per key now; the run file stored at the end says so.
        self.journal_lines = self.entries.len() as u64;
        Ok((!notes.is_empty()).then(|| notes.join("; ")))
    }

    /// Drops the lines whose key the walk no longer gives, except those at or under a level
    /// whose contents are unknown; gives them. The lines of the thread overviews are no walk's:
    /// [`Run::write_overviews`] keeps them as the threads are.
    fn drop_absent(&mut self, seen: &Seen) -> BTreeMap<String, Entry> {
        let gone: Vec<String> = self
            .entries
            .iter()
            .filter(|(k, e)| {
                e.kind != JournalKind::Page
                    && !seen.present.contains(k.as_str())
                    && !seen.unknown_at(k)
            })
            .map(|(k, _)| k.clone())
            .collect();
        gone.into_iter()
            .filter_map(|k| self.entries.remove_entry(&k))
            .collect()
    }

    /// Writes the overviews, the not-read pages and the thread overviews (counts so far unless
    /// `finished`), and makes each level line name its pages: what the line named before and
    /// no longer does (a not-read page that is not written any more) goes into its `pending`
    /// list, for the removal step. Each thread overview has a line of its own
    /// ([`JournalKind::Page`]); the line of a thread that is gone names its page as pending, and
    /// once the page moved the line goes (see [`Run::drop_dead_pages`]).
    ///
    /// A page that cannot be written (a level folder that is a link in the output, a full
    /// disk) does not stop the end of the run: overviews are counted again on every run, so the
    /// run says which ones it could not write, and that level's line keeps what it named.
    fn write_overviews(
        &mut self,
        finished: bool,
        unknown: &[String],
        expected: &BTreeMap<String, Entry>,
        journal: &mut Journal,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        let ctx = self.ctx;
        let pages = Pages {
            out_root: &ctx.out_root,
            tmp: Some(&ctx.tmp),
            run_leaf: &self.leaf,
            part_size: ctx
                .request
                .part_size
                .unwrap_or(ctx.pipeline.config().limits.part_size),
            generated_at: &self.generated_at,
            finished,
            unknown,
        };
        let prepared = pages.prepare(&self.entries, expected);
        let threads_at = overview::threads_address(&self.leaf);
        let page_lines = self.page_lines(&prepared, &threads_at);
        // The page lines are appended past the bound the run file says so far: it grows first,
        // so navigation reads every line the journal may hold, also after a crash.
        if !page_lines.is_empty() {
            let bound = self.journal_lines.saturating_add(page_lines.len() as u64);
            self.run_file.journal_lines = Some(bound);
            self.run_file
                .store(self.state)
                .map_err(|e| format!("cannot write the run file: {e}"))?;
            self.journal_lines = bound;
        }
        // Write-ahead: a page name no line names yet goes into its level line's `pending`
        // list, journalled and synced before the page is written. A crash before the
        // compaction then leaves it named, and the next complete run moves it if no line
        // names it as an output any more. A thread overview's line is written the same way,
        // and so is the line of a thread that is gone, its page pending.
        let mut appended = false;
        for e in page_lines {
            if let Err(err) = journal.append(&e) {
                self.journal_broken = true;
                return Err(format!("cannot write the journal: {err}"));
            }
            self.entries.insert(e.address.clone(), e);
            appended = true;
        }
        for (address, paths) in prepared.planned() {
            let Some(previous) = self.entries.get(address) else {
                continue;
            };
            let known: HashSet<&str> = previous
                .outputs
                .iter()
                .chain(&previous.pending)
                .map(|o| o.path.as_str())
                .collect();
            let new: Vec<Output> = paths
                .into_iter()
                .filter(|p| !known.contains(p.as_str()))
                .map(|path| Output {
                    path,
                    sha256: String::new(),
                    size: None,
                })
                .collect();
            if new.is_empty() {
                continue;
            }
            let mut e = previous.clone();
            e.pending.extend(new);
            e.pending.sort_by(|a, b| a.path.cmp(&b.path));
            if let Err(err) = journal.append(&e) {
                self.journal_broken = true;
                return Err(format!("cannot write the journal: {err}"));
            }
            self.entries.insert(address.to_string(), e);
            appended = true;
        }
        if appended {
            journal
                .finish()
                .map_err(|err| format!("cannot write the journal: {err}"))?;
        }
        let (written, failed) = pages.write(&prepared);
        if !failed.is_empty() {
            notes.push(format!(
                "{} overview or not-read pages could not be written; their levels keep the \
                 pages they had, and the next run tries again: {}",
                failed.len(),
                removal::capped(&failed)
            ));
        }
        for (address, outputs) in written {
            if address == threads_at {
                // Each thread overview is the one output of its own line.
                for o in outputs {
                    let line = o.path.strip_suffix(".md").unwrap_or(&o.path).to_string();
                    let Some(previous) = self.entries.get(&line) else {
                        continue;
                    };
                    let mut e = previous.clone();
                    e.outputs = vec![o];
                    self.carry_pending(&mut e);
                    self.entries.insert(line, e);
                }
                continue;
            }
            let Some(previous) = self.entries.get(&address) else {
                continue;
            };
            let mut e = previous.clone();
            e.outputs = outputs;
            self.carry_pending(&mut e);
            self.entries.insert(address, e);
        }
        Ok(())
    }

    /// The thread overview lines to append before the pages of `prepared` are written: a line
    /// for each planned page (under `threads_at`) that no line names yet, its page pending;
    /// and each old line whose page is not planned any more (its thread is gone), that page
    /// moved from its outputs to its pending list, for the removal step.
    fn page_lines(&self, prepared: &overview::Prepared, threads_at: &str) -> Vec<Entry> {
        let planned: BTreeSet<String> = prepared
            .planned()
            .filter(|(address, _)| *address == threads_at)
            .flat_map(|(_, paths)| paths)
            .collect();
        let mut lines = Vec::new();
        for path in &planned {
            let address = path.strip_suffix(".md").unwrap_or(path);
            let named = self.entries.get(address).is_some_and(|e| {
                e.kind == JournalKind::Page && e.named_paths().any(|p| p == path.as_str())
            });
            if named {
                continue;
            }
            let mut e = self.ctx.entry(
                JournalKind::Page,
                address.to_string(),
                threads_at.to_string(),
                String::new(),
            );
            e.pending = vec![Output {
                path: path.clone(),
                sha256: String::new(),
                size: None,
            }];
            lines.push(e);
        }
        for e in self
            .entries
            .values()
            .filter(|e| e.kind == JournalKind::Page)
        {
            if e.outputs.iter().all(|o| planned.contains(&o.path)) {
                continue;
            }
            let mut stale = e.clone();
            let (kept, gone): (Vec<Output>, Vec<Output>) = std::mem::take(&mut stale.outputs)
                .into_iter()
                .partition(|o| planned.contains(&o.path));
            stale.outputs = kept;
            for o in gone {
                if !stale.pending.iter().any(|p| p.path == o.path) {
                    stale.pending.push(o);
                }
            }
            stale.pending.sort_by(|a, b| a.path.cmp(&b.path));
            lines.push(stale);
        }
        lines
    }

    /// Drops the thread overview lines that name nothing any more: their thread is gone and
    /// the removal step moved their page.
    fn drop_dead_pages(&mut self) {
        self.entries.retain(|_, e| {
            e.kind != JournalKind::Page || !(e.outputs.is_empty() && e.pending.is_empty())
        });
    }
}

impl Run<'_> {
    /// Removes the files of `created` (made under the output root by the read of the unit
    /// `address`) that no line names: no line appended in this run and no old line of another
    /// unit. The line of `address` itself does not count: it is being replaced.
    ///
    /// Gives the files it meant to remove that are still there (a removal that failed), for
    /// [`Run::record_left`].
    fn remove_unclaimed(&self, address: &str, created: &[WrittenFile]) -> Vec<WrittenFile> {
        let named = |path: &str| {
            self.entries
                .values()
                .any(|e| e.address != address && e.named_paths().any(|p| p == path))
        };
        let free: Vec<WrittenFile> = created
            .iter()
            .filter(|w| !named(&w.path))
            .cloned()
            .collect();
        let root = &self.ctx.out_root;
        remove_created_at_root(root, &free);
        free.into_iter()
            .filter(|w| {
                let parts: Vec<&str> = w.path.split('/').collect();
                let Some((name, dirs)) = parts.split_last() else {
                    return false;
                };
                let mut there = false;
                in_folder(root, dirs, |folder| {
                    there = folder.kind(OsStr::new(name)).ok().flatten().is_some();
                });
                there
            })
            .collect()
    }

    /// Records the files `left` in the shared folders, that a mail read made and that no line
    /// of this run may name, in the pending outputs of the run root's line: the removal step
    /// then moves each one that no line of any journal names (see the removal module). Nothing
    /// is recorded after a journal write failed; the files then stay on disk, which is safe.
    fn record_left(&mut self, left: &[WrittenFile]) -> Result<(), String> {
        let shared = |path: &str| {
            let top = path.split('/').next().unwrap_or_default();
            path.contains('/') && (top == MAIL_DIR || top == ATTACHMENT_DIR)
        };
        if self.journal_broken || left.is_empty() {
            return Ok(());
        }
        let Some(mut root) = self.entries.get(&self.leaf).cloned() else {
            return Ok(());
        };
        let mut added = false;
        for w in left.iter().filter(|w| shared(&w.path)) {
            if root.named_paths().any(|p| p == w.path) {
                continue;
            }
            root.pending.push(Output {
                path: w.path.clone(),
                sha256: w.sha256.clone(),
                size: known_size(w),
            });
            added = true;
        }
        if !added {
            return Ok(());
        }
        root.pending.sort_by(|a, b| a.path.cmp(&b.path));
        self.record(root)
    }

    /// Journals the line of the unit read as `read`: the old read copy of a mail becomes a copy
    /// line right before it, the outputs the unit no longer names wait in its `pending`, and
    /// the counts go up. A line that cannot be journalled leaves no file that no line names;
    /// the error stops the run.
    fn journal_read(&mut self, read: ReadUnit) -> Result<(), String> {
        let ReadUnit {
            entry,
            completeness,
            out,
            at_root,
            created,
            ..
        } = read;
        let address = entry.address.clone();
        // A line that cannot be journalled leaves no file that no line names.
        let unclaimed = |run: &Self, out: Option<Folder>| {
            if let Some(out) = &out {
                remove_created(out, &created);
            } else if at_root {
                run.remove_unclaimed(&address, &created);
            }
        };
        if self.journal_broken {
            unclaimed(self, out);
            return Ok(());
        }
        let mut entry = entry;
        // A unit whose source moved between an archive and a folder of the same name (a
        // member stamp before, a file stamp now, or the other way): the old unit is gone, its
        // output replaced by the new one. A not-read line in between (a held first read) keeps
        // the stamp of the last read, so it counts here too.
        let kind = |stamp: &str| stamp.split(':').next().unwrap_or_default().to_string();
        let moved = self.entries.get(&entry.address).is_some_and(|old| {
            matches!(old.kind, JournalKind::Unit | JournalKind::NotRead)
                && !old.stamp.is_empty()
                && kind(&old.stamp) != kind(&entry.stamp)
        });
        // The old read copy of this mail becomes a copy line right before this line, and only
        // when this read wrote the mail's document: else it keeps owning it.
        if let Some(demoted) = self.demote.remove(&entry.address) {
            let main = entry
                .mail
                .as_ref()
                .map(|m| format!("{MAIL_DIR}/{}.md", m.key));
            if main.is_some_and(|main| entry.outputs.iter().any(|o| o.path == main)) {
                for mut copy in demoted {
                    self.carry_pending(&mut copy);
                    if let Err(error) = self.record(copy) {
                        unclaimed(self, out);
                        return Err(error);
                    }
                }
            }
        }
        self.carry_pending(&mut entry);
        if let Err(error) = self.record(entry) {
            unclaimed(self, out);
            return Err(error);
        }
        let summary = &mut self.summary;
        summary.read += 1;
        if moved {
            summary.removed += 1;
        }
        match completeness {
            Completeness::Complete => {}
            Completeness::Partial => summary.partial += 1,
            Completeness::Failed => summary.failed += 1,
        }
        self.ctx.opts.progress.advance(1, &self.summary);
        Ok(())
    }
}

/// The calling thread's side of the pool: gives the units to read one by one and journals
/// what the workers give back.
struct Feeder<'r, 'a, 'w> {
    run: &'r mut Run<'a>,
    todo: std::vec::IntoIter<&'w UnitItem>,
    /// Every output slot given to a worker in this run: two workers never write one name.
    slots: HashSet<(String, &'static str, String)>,
    /// The first error that stops the run.
    error: Option<String>,
    /// A journal write failed: no more lines are appended (one might be glued to a torn
    /// one); the units are read again on resume.
    journal_broken: bool,
    /// A cancel left units unread or cut one.
    stopped: bool,
    /// The archives whose members are being fed, by number: the chain from an outermost
    /// archive to the one being fed, each nested one unpacked from the one before it. Members
    /// come in address order, so a chain is opened at its first member to read and closed
    /// when a member of another chain comes.
    open: Vec<(usize, archive::Open)>,
    /// Archives that could not be opened again, with the reason their members get.
    broken: HashMap<usize, String>,
    /// The mbox being fed, by number, opened again: its messages come in address order, so it
    /// is opened at its first message to read and dropped when a unit of another source comes.
    /// Its jobs share the handle.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mbox: Option<(usize, Arc<MboxHandle>)>,
    /// The mbox handles open now and the most at once.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mbox_handles: Arc<MboxHandles>,
    /// Mbox files that could not be opened again, with the reason their messages get.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    mbox_broken: HashMap<usize, String>,
    /// The units are read for their derived parts alone (donors): nothing is journalled.
    #[cfg(feature = "mail")]
    parts_only: bool,
}

impl<'a: 'w, 'w> Feeder<'_, 'a, 'w> {
    /// [`Run::remove_unclaimed`].
    fn remove_unclaimed(&self, address: &str, created: &[WrittenFile]) -> Vec<WrittenFile> {
        self.run.remove_unclaimed(address, created)
    }

    /// [`Run::record_left`]; nothing after a journal write failed.
    fn record_left(&mut self, left: &[WrittenFile]) {
        if self.journal_broken {
            return;
        }
        let recorded = self.run.record_left(left);
        self.journal(recorded);
    }

    /// Unpacks the member `index` of archive `number` for the unit `item`.
    fn unpack(
        &mut self,
        item: &'w UnitItem,
        number: usize,
        index: usize,
    ) -> Result<Member<'w>, Unpacked> {
        let ctx: &'a Ctx<'a> = self.run.ctx;
        if let Some(why) = self.broken.get(&number) {
            return Err(Unpacked::NotRead(why.clone()));
        }
        // The chain of archives from the outermost one down to `number`.
        let mut chain = vec![number];
        while let Some(Archive {
            from: Origin::Nested { parent, .. },
            ..
        }) = self.run.archives.get(*chain.last().unwrap_or(&number))
        {
            chain.push(*parent);
        }
        chain.reverse();
        if let Some(why) = chain.iter().find_map(|n| self.broken.get(n)) {
            return Err(Unpacked::NotRead(why.clone()));
        }
        let keep = self
            .open
            .iter()
            .zip(&chain)
            .take_while(|((open, _), want)| open == *want)
            .count();
        self.open.truncate(keep);
        for &n in &chain[keep..] {
            let Some(archive) = self.run.archives.get(n) else {
                return Err(Unpacked::NotRead("not a member of this run".to_string()));
            };
            let opened = match self.open.last_mut() {
                None => ctx.open_archive(archive),
                Some((_, parent)) => ctx.open_nested(parent, archive, None),
            };
            match opened {
                Ok(open) => self.open.push((n, open)),
                Err(fail) => {
                    let why = fail.why();
                    self.broken.insert(n, why.clone());
                    return Err(Unpacked::NotRead(why));
                }
            }
        }
        let (Some(archive), Some((_, open))) =
            (self.run.archives.get(number), self.open.last_mut())
        else {
            return Err(Unpacked::NotRead("not a member of this run".to_string()));
        };
        let limits = &ctx.pipeline.config().limits;
        let (member, spilled) = archive::unpack(
            open,
            index,
            &item.stamp,
            &item.leaf,
            archive,
            (limits.max_file_bytes, u64::from(limits.max_ratio)),
            ctx.cut,
            &ctx.tmp,
            ctx.opts
                .hooks
                .member_read_error
                .as_ref()
                .and_then(|hook| hook(&item.address)),
            ctx.request.password.is_some(),
        )?;
        if spilled {
            self.run.spills += 1;
        }
        Ok(member)
    }

    /// The open mbox `mbox` for the jobs of its messages: the one being fed, or opened again
    /// from the source folder handles (never through a link) and checked to be the file the
    /// walk split, its stamp and, on Unix, its device and inode. The error is the not-read
    /// reason of its messages; it is given to each of them without opening it again.
    #[cfg(feature = "mail")]
    fn open_mbox(&mut self, mbox: usize) -> Result<Arc<MboxHandle>, String> {
        if let Some((n, file)) = &self.mbox
            && *n == mbox
        {
            return Ok(file.clone());
        }
        self.mbox = None;
        if let Some(why) = self.mbox_broken.get(&mbox) {
            return Err(why.clone());
        }
        let opened = self.reopen_mbox(mbox);
        match opened {
            Ok(file) => {
                let file = Arc::new(MboxHandle::new(file, &self.mbox_handles));
                self.mbox = Some((mbox, file.clone()));
                Ok(file)
            }
            Err(why) => {
                self.mbox_broken.insert(mbox, why.clone());
                Err(why)
            }
        }
    }

    #[cfg(feature = "mail")]
    fn reopen_mbox(&self, mbox: usize) -> Result<std::fs::File, String> {
        let ctx = self.run.ctx;
        let Some(m) = self.run.mboxes.get(mbox) else {
            return Err("not a message of this run".to_string());
        };
        ctx.event(|| format!("open mbox {}", m.source_rel));
        let dir = ctx.source_dir(&m.dirs)?;
        let Some(folder) = dir.as_ref().or(ctx.src_root.as_ref()) else {
            return Err("no source folder".to_string());
        };
        let file = ctx.open_checked(folder, &m.name, &m.stamp)?;
        if m.id.is_some() && file_id(&file) != m.id {
            return Err(changed("another file is in its place"));
        }
        Ok(file)
    }

    /// The next unit to read: none when the run stops or the list is done.
    fn next_item(&mut self) -> Option<&'w UnitItem> {
        if self.error.is_some() {
            return None;
        }
        if self.run.ctx.request.cancel.is_cancelled() {
            if self.todo.len() > 0 {
                self.stopped = true;
            }
            return None;
        }
        let item = self.todo.next()?;
        // `plan_names` gives distinct leaves and stems per level; a clash here is a bug, and
        // the run stops before two workers write one file.
        let stem = folder_stem(&item.leaf);
        if !self
            .slots
            .insert((item.parent.clone(), "file", item.leaf.clone()))
            || !self.slots.insert((item.parent.clone(), "folder", stem))
        {
            self.fail(format!(
                "two units of this run would write to the output of {}; the run stopped \
                 before either was written",
                item.address
            ));
            return None;
        }
        Some(item)
    }

    /// The job of `item`, with its level's title.
    fn job(&mut self, item: &'w UnitItem, member: Option<Member<'w>>) -> Job<'w> {
        let title = self
            .run
            .titles
            .get(&item.parent)
            .cloned()
            .unwrap_or_else(|| item.parent.clone());
        // What the journal says Rezzer wrote for this address, relative to its level folder.
        let prefix = format!("{}/", item.parent);
        let owned = self
            .run
            .entries
            .get(&item.address)
            .map(|e| {
                e.outputs
                    .iter()
                    .chain(&e.pending)
                    .filter_map(|o| o.path.strip_prefix(&prefix).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let detected = self
            .run
            .detected
            .remove(&item.source_rel)
            .filter(|(stamp, _)| *stamp == item.stamp)
            .map(|(_, found)| found);
        let note = self
            .run
            .text_notes
            .remove(&item.source_rel)
            .filter(|(stamp, _)| *stamp == item.stamp)
            .map(|(_, note)| note);
        #[cfg(feature = "mail")]
        let folder = match (&item.mail, &item.at) {
            (None, At::File { .. }) => self.run.plain_folders.get(&item.parent).cloned(),
            _ => None,
        };
        Job {
            item,
            title,
            member,
            owned,
            detected,
            mbox: None,
            note,
            #[cfg(feature = "mail")]
            folder,
            #[cfg(feature = "mail")]
            parts_only: self.parts_only,
        }
    }

    /// The reason `why` the unit `item` is not read, for its not-read line; none when that
    /// line is not journalled here: after a journal write failed, or for a donor (a read for
    /// the parts alone), whose line waits for the end of the derived phase (F1).
    #[cfg_attr(not(feature = "mail"), allow(clippy::unused_self))]
    fn lost(&mut self, item: &UnitItem, why: String) -> Option<String> {
        if self.journal_broken {
            return None;
        }
        #[cfg(feature = "mail")]
        if self.parts_only {
            self.run.donor_not_read(item, why);
            return None;
        }
        #[cfg(not(feature = "mail"))]
        let _ = item;
        Some(why)
    }

    fn fail(&mut self, error: String) {
        self.run.ctx.halt.store(true, Ordering::SeqCst);
        self.error.get_or_insert(error);
    }

    fn journal(&mut self, result: Result<(), String>) -> bool {
        match result {
            Ok(()) => true,
            Err(error) => {
                self.journal_broken = true;
                self.fail(error);
                false
            }
        }
    }
}

impl<'a: 'w, 'w> Feed for Feeder<'_, 'a, 'w> {
    type Job = Job<'w>;
    type Done = Done<'w>;

    fn next(&mut self) -> Option<Job<'w>> {
        loop {
            let item = self.next_item()?;
            #[cfg(feature = "mail")]
            if let At::MboxRange { mbox, offset, len } = item.at {
                match self.open_mbox(mbox) {
                    Ok(file) => {
                        let mut job = self.job(item, None);
                        job.mbox = Some(MboxSpan { file, offset, len });
                        return Some(job);
                    }
                    // An mbox that is no longer the file the walk split: its messages are
                    // not-read lines here, on the calling thread; the run goes on.
                    Err(why) => {
                        let Some(why) = self.lost(item, why) else {
                            continue;
                        };
                        let recorded = self.run.not_read(item, why);
                        if self.journal(recorded) {
                            self.run.ctx.opts.progress.advance(1, &self.run.summary);
                        }
                        continue;
                    }
                }
            }
            // A unit of another source: the mbox being fed is not needed any more.
            #[cfg(feature = "mail")]
            {
                self.mbox = None;
            }
            let At::Member { archive, index } = item.at else {
                return Some(self.job(item, None));
            };
            match self.unpack(item, archive, index) {
                Ok(member) => return Some(self.job(item, Some(member))),
                // A member that cannot be unpacked (a limit, a damaged entry, an archive that
                // changed) is a not-read line here, on the calling thread; the run goes on.
                Err(Unpacked::NotRead(why)) => {
                    let Some(why) = self.lost(item, why) else {
                        continue;
                    };
                    let recorded = self.run.not_read(item, why);
                    if self.journal(recorded) {
                        self.run.ctx.opts.progress.advance(1, &self.run.summary);
                    }
                }
                Err(Unpacked::Settled(why)) => {
                    let Some(why) = self.lost(item, why) else {
                        continue;
                    };
                    let recorded = self.run.not_read_settled(item, why, "file");
                    if self.journal(recorded) {
                        self.run.ctx.opts.progress.advance(1, &self.run.summary);
                    }
                }
                Err(Unpacked::Stop(error)) => {
                    self.fail(error);
                    return None;
                }
            }
        }
    }

    fn take(&mut self, done: Done<'w>) {
        // A read for the parts alone journals nothing: its parts join the run's claims.
        #[cfg(feature = "mail")]
        if self.parts_only {
            match done {
                Done::Parts(claims) => {
                    mail::count_mail_read_again();
                    for c in claims {
                        mail::merge_claim(&mut self.run.claims, c);
                    }
                }
                Done::Unclaimed { then, .. } => self.take(*then),
                Done::NotRead(item, why) | Done::Settled(item, why, _) => {
                    if !self.journal_broken {
                        self.run.donor_not_read(item, why);
                    }
                }
                Done::Cut | Done::Skipped => self.stopped = true,
                Done::Stop(error) => self.fail(error),
                _ => {}
            }
            return;
        }
        match done {
            Done::Read(read) => {
                if self.journal_broken {
                    let _ = self.run.journal_read(*read);
                    return;
                }
                // A mail whose derived parts are not read yet waits for the derived phase.
                #[cfg(feature = "mail")]
                {
                    if let Some(key) = read.entry.mail.as_ref().map(|m| m.key.clone()) {
                        self.run.read_keys.insert(key);
                    }
                    if read.mail.as_ref().is_some_and(|m| !m.keys.is_empty())
                        || self.run.holds(&read.entry.address)
                    {
                        self.run.hold(*read);
                        return;
                    }
                }
                let recorded = self.run.journal_read(*read);
                self.journal(recorded);
            }
            Done::Settled(item, why, what) => {
                if self.journal_broken {
                    return;
                }
                let recorded = self.run.not_read_settled(item, why, what);
                if self.journal(recorded) {
                    self.run.ctx.opts.progress.advance(1, &self.run.summary);
                }
            }
            Done::NotRead(item, why) => {
                if self.journal_broken {
                    return;
                }
                let recorded = self.run.not_read(item, why);
                if self.journal(recorded) {
                    self.run.ctx.opts.progress.advance(1, &self.run.summary);
                }
            }
            Done::Unclaimed {
                address,
                created,
                mut left,
                then,
            } => {
                left.extend(self.remove_unclaimed(&address, &created));
                self.record_left(&left);
                self.take(*then);
            }
            Done::Cut | Done::Skipped => self.stopped = true,
            Done::Stop(error) => self.fail(error),
            #[cfg(feature = "mail")]
            Done::Parts(..) => {}
        }
    }
}
