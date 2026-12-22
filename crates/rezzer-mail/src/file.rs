// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One mail file given alone: the pipeline case of the mail design (spec section 6a).
//!
//! [`convert_file`] writes the mail of an `.eml`, `.emlx` or Maildir file (or every mail of an
//! mbox file) and all its derived parts into an output folder, in the layout of a store run
//! (`mail/<key>.md`, `attachment/<key>.md`), so a later run into another folder links to it
//! by key. No state is kept between calls: the output and its links are the same whatever was
//! converted before. [`read_inline`] reads the mail without an output folder, with its
//! attachments and forwards as sections after the body, or the mail document alone.
//!
//! The folder of the mail comes from the layout above the file, when the layout shows one: the
//! Maildir above `cur/` or `new/`, the Apple Mail `<name>.mbox` above `Messages/`. A partial
//! `.emlx` in `Messages/` reads the bodies Apple Mail keeps in `Attachments/<stem>/<part>/`
//! next to `Messages/`.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use mailstore::{
    DirEntry, DirKind, MailboxPath, MailboxRole, MboxCaps, MboxEvent, Splitter, classify_dir,
    emlx_count_line, mailbox_path, mailbox_role, partial_part_path,
    plist_follows as emlx_plist_follows, unquote,
};
use rezzer_limits::Budget;
use rezzer_model::{
    Anchor, Block, Completeness, Document, FormatId, Inline, Loss, LossReason, MailCopies,
    ReadOptions, ReadOutcome, Severity, Source, VisionSelection,
};
use rezzer_pipeline::{EntryKind, Folder, Pipeline, Request, RunResult, Written, WrittenFile};
use rezzer_read_mail::{
    DerivedKind, MessageContext, PartialError, PartialFiles, SourceFormat, message_key,
    read_message,
};

use crate::{
    ATTACHMENT_DIR, Derived, DerivedBytes, MAIL_DIR, MBOX_HEAD_BYTES, MailOut,
    REFUSED_OUTPUT_NAMES, ZipAt, chain_with, clear_file_facts, failed, key_mismatch,
    message_source, partial, read_derived_in, read_mail, reads_for, refused_output_message,
    route_parts, sha256_hex, zip_members,
};

/// What [`convert_file`] did with one mail file.
#[derive(Debug, Clone)]
pub struct FileReport {
    /// The key of the file's mail (of the first mail of an mbox file); empty when it has none
    /// (the bytes hold no message, so nothing was written).
    pub mail: String,
    /// The keys of every mail of the file, in file order: one for an `.eml` or `.emlx`, one
    /// per message of an mbox file (a later copy of a key is left out).
    pub mails: Vec<String>,
    /// Every file written or kept, relative to the output folder (`mail/<key>.md`,
    /// `attachment/<key>.md`, their parts and assets), each once.
    pub written: Vec<WrittenFile>,
    /// The losses of all documents written, each document counted once.
    pub losses: u64,
    /// How many pictures the documents written have, each document counted once.
    pub assets: usize,
    /// The pictures of the documents written that need vision, in document order: the path of
    /// the written file relative to the output folder (`mail/<key>.assets/mail-2.gif`), or the
    /// picture's id when it has no file.
    pub needs_vision: Vec<String>,
    /// `Complete` when every document is complete; `Failed` when the mail itself (every mail of
    /// an mbox) failed; else `Partial`.
    pub completeness: Completeness,
    /// The first reason a document failed or a part was not read, and what the file holds
    /// besides its mails (an mbox's preamble, a message over the file limit).
    pub message: Option<String>,
}

/// Why [`convert_file`] wrote nothing of the mail. An mbox file reports a mail whose document
/// cannot be written in its [`FileReport`] instead and goes on with its next mail: what the
/// call wrote is always in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    /// The output folder is named `mail` or `attachment` ([`refused_output_message`]).
    OutputName(String),
    /// The file cannot be read as a mail: missing, a symlink, no regular file, over the file
    /// limit, not a mail.
    Source(String),
    /// The output folder or the document of the file's one mail cannot be written, or its
    /// path is held (by a file Rezzer did not write): none of its parts are written.
    Write(String),
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MailError::OutputName(m) | MailError::Source(m) | MailError::Write(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for MailError {}

/// Converts the mail file `path` into the output folder `output`, as one mail of a store run:
/// the mail into `mail/<key>.md` and every part it holds (attachments, forwards, the files of
/// those) into `mail/` and `attachment/`, read one at a time until none is left, each key once.
/// An mbox file writes each of its mails so. An output folder named `mail` or `attachment` (in
/// any case) is refused before anything is made.
///
/// The file is opened read-only, never through a symlink. The folder and role come from the
/// layout above the file ([`mailbox_role`] of the folder, `Unknown` without one); the account
/// addresses from the request or the config only. An `.emlx` is framed by its count line
/// before the read: only the count line and the counted message reach [`read_mail`] (the file
/// limit applies to the message), the property list after it never does.
///
/// One call is one run: an attachment lists the names it has in every mail of the call, and
/// a mail key is written once. An mbox file's own mails own their keys (a forwarded copy never
/// replaces one); copies of one key in the file give one document, from the copy with the
/// smallest hash (order-free), with `mail_copies` and `mail_copies_differ`. Every message is
/// in one folder, so the spec's other rules (outside Sent, earliest delivery) cannot tell them
/// apart; the delivery date is not compared.
pub fn convert_file(
    p: &Pipeline,
    path: &Path,
    req: &Request,
    output: &Path,
) -> Result<FileReport, MailError> {
    if let Some(name) = folder_name(output)
        && REFUSED_OUTPUT_NAMES
            .iter()
            .any(|refused| name.eq_ignore_ascii_case(refused))
    {
        return Err(MailError::OutputName(refused_output_message(
            &output.display().to_string(),
        )));
    }
    let mut file = MailFile::open(p, path).map_err(MailError::Source)?;
    let root = Folder::create(output).map_err(|e| {
        MailError::Write(format!(
            "cannot open the output folder {}: {e}",
            output.display()
        ))
    })?;
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: req.include_hidden,
    };
    let mut report = Report::default();
    let mut run = Run::default();
    match file.format {
        FormatId::Mbox => convert_mbox(p, &mut file, req, &out, &mut run, &mut report)?,
        _ => {
            let place = Layout::of(&file);
            let mut notes = Vec::new();
            let bytes = file.mail_bytes(p, &mut notes).map_err(MailError::Source)?;
            let addresses = p.account_addresses(req);
            let reads = reads_for(p);
            let files = place.partial_files(&file);
            let mut ctx = MessageContext::alone(file.source_format(&place));
            ctx.reads = &reads;
            ctx.account_addresses = &addresses;
            ctx.folders = place.folders.clone();
            ctx.role = place.role();
            ctx.partial = files.as_ref().map(|f| f as &(dyn PartialFiles + Sync));
            ctx.notes = notes;
            if let Converted::Stopped(why) =
                convert_mail(p, &file.name, bytes, &ctx, req, &out, &mut run, &mut report)
            {
                return Err(MailError::Write(why));
            }
        }
    }
    Ok(report.finish())
}

/// What [`write_mail`] did with one mail and every part it holds.
#[derive(Debug)]
pub struct MailWritten {
    /// The files written or kept, relative to the output root (`mail/<key>.md`,
    /// `attachment/<key>.md`, their parts and assets, and the failed documents of parts that
    /// were not read), each once; the counts and the first reason, as for one mail file.
    pub report: FileReport,
    /// The mail's own document (its facts are `document.facets.mail`), when the read made one.
    pub document: Option<Document>,
    /// A read of the mail or of one of its parts was cut by a stop that depends on time.
    pub time_cut: bool,
    /// The first file that could not be written (a document, a picture, the clean-up of a
    /// folder): not every file of the mail is on disk.
    pub write_error: Option<String>,
    /// Why nothing of the mail was written because a path of its document is held by a file
    /// Rezzer did not write. `None` when the document was written.
    pub held: Option<String>,
}

/// Writes the mail `bytes` (named `name`, read with `ctx`) and every part it holds into
/// `out`, as [`convert_file`] writes the mail of one `.eml`: the mail into `mail/<key>.md`,
/// its attachments, forwards and the files in those into `mail/` and `attachment/`, each key
/// once, a part that is not read as a failed document at its key. A folder run reads each mail
/// unit so, and journals every file of [`MailWritten::report`] as an output of the mail's line.
pub fn write_mail(
    p: &Pipeline,
    name: &str,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
    out: &MailOut<'_>,
) -> MailWritten {
    let mut run = Run::default();
    let mut report = Report {
        keep_own: true,
        ..Report::default()
    };
    let converted = convert_mail(p, name, bytes, ctx, req, out, &mut run, &mut report);
    let document = report.own.take();
    let time_cut = report.time_cut;
    let write_error = report.write_error.take();
    let held = match converted {
        Converted::Stopped(why) if write_error.is_none() => Some(why),
        _ => None,
    };
    MailWritten {
        report: report.finish(),
        document,
        time_cut,
        write_error,
        held,
    }
}

/// The name of the folder `path` names: its last part after `.` and `..` are resolved by the
/// path alone (`out/mail/sub/..` names `mail`), from the working folder for a relative path.
/// `None` when it names no folder with a UTF-8 name (the root).
fn folder_name(path: &Path) -> Option<String> {
    let path = std::path::absolute(path).ok()?;
    let mut parts: Vec<&OsStr> = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => parts.push(name),
            Component::ParentDir => {
                parts.pop();
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    parts.last()?.to_str().map(str::to_string)
}

/// Whether `path` is a regular file (not a symlink) that detects as a mail file: `eml`, `emlx`
/// or `mbox`. Nothing is read beyond what detection needs; any failure answers `false`, and
/// the caller then reads the path as any other file.
pub fn is_mail_file(p: &Pipeline, path: &Path) -> bool {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return false;
    };
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    matches!(
        p.detect_file(&file, &name),
        Ok((FormatId::Eml | FormatId::Emlx | FormatId::Mbox, _))
    )
}

/// Reads the mail file `path` without an output folder. With `merge_attachments` the mail's
/// document holds each readable attachment after its body as a section `Attachment: <name>`
/// (the attachment's body, its losses with the location prefix `attachment <name>: `, its
/// assets with the id prefix `att<n>-`) and each forward as a section `Forwarded mail:
/// <subject>`; without it the result is the mail's document alone. Paged as any read.
///
/// An mbox file of one mail reads as that mail; one of more answers that it is a mailbox to
/// convert, with the command line's way to do that. A file that cannot be read as a mail gives
/// a failed result without a document.
pub fn read_inline(p: &Pipeline, path: &Path, req: &Request, merge_attachments: bool) -> RunResult {
    read_inline_for(p, path, req, merge_attachments, Caller::Cli)
}

/// Who reads a mail file without an output folder: it decides how the answer for an mbox
/// mailbox says to convert it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The command line: `rezzer convert <path> -o <dir>`.
    Cli,
    /// The MCP tool `rez`: the same path again with `output_dir`.
    Mcp,
}

/// [`read_inline`] for `caller`, whose way to convert an mbox mailbox the answer names.
pub fn read_inline_for(
    p: &Pipeline,
    path: &Path,
    req: &Request,
    merge_attachments: bool,
    caller: Caller,
) -> RunResult {
    let mut file = match MailFile::open(p, path) {
        Ok(file) => file,
        Err(message) => return failed(message, None),
    };
    let place = Layout::of(&file);
    let files = place.partial_files(&file);
    let addresses = p.account_addresses(req);
    let reads = reads_for(p);
    let (name, bytes, format, notes) = if file.format == FormatId::Mbox {
        let max = p.config().limits.max_file_bytes;
        let shown = file.shown();
        // Every message counts, also one over the file limit: a mailbox of two mails is to be
        // converted even when only one of them can be read. Counted first, without spans: a
        // large mailbox is walked once.
        let n = mbox_count(&mut file, max);
        if n > 1 {
            return failed(
                match caller {
                    Caller::Cli => format!(
                        "{shown} is an mbox mailbox with {n} mails: convert it with rezzer \
                         convert {shown} -o <dir>"
                    ),
                    Caller::Mcp => format!(
                        "{shown} is an mbox mailbox with {n} mails: call rez again with the \
                         same path and an output_dir to write every mail"
                    ),
                },
                None,
            );
        }
        // One message is never a Takeout export: its labels are not read.
        let (spans, mut file_losses) = match mbox_spans(&mut file, max) {
            Ok(found) => (found.spans, found.losses),
            Err(message) => return failed(message, None),
        };
        let mut spans = spans.into_iter();
        let (Some(span), None) = (spans.next(), spans.next()) else {
            let why = if file_losses.is_empty() {
                String::new()
            } else {
                format!(": {}", file_losses.join("; "))
            };
            return failed(
                format!("{shown} is an mbox file without a mail that can be read{why}"),
                None,
            );
        };
        let bytes = match span.message(&mut file) {
            Ok(bytes) => bytes,
            Err(message) => return failed(message, None),
        };
        let mut notes = span.notes;
        notes.extend(file_losses.drain(..).map(|what| Loss {
            location: "mbox".to_string(),
            what,
            why: LossReason::Damaged,
            severity: Severity::Warning,
        }));
        (
            MBOX_MESSAGE_NAME.to_string(),
            bytes,
            SourceFormat::Mbox,
            notes,
        )
    } else {
        let mut notes = Vec::new();
        match file.mail_bytes(p, &mut notes) {
            Ok(bytes) => {
                let format = file.source_format(&place);
                (file.name.clone(), bytes, format, notes)
            }
            Err(message) => return failed(message, None),
        }
    };
    let mut ctx = MessageContext::alone(format);
    ctx.reads = &reads;
    ctx.account_addresses = &addresses;
    ctx.folders = place.folders.clone();
    ctx.role = place.role();
    ctx.partial = files.as_ref().map(|f| f as &(dyn PartialFiles + Sync));
    ctx.notes = notes;
    if merge_attachments {
        merged_read(p, &name, bytes, &ctx, req)
    } else {
        read_mail(p, &name, bytes, &ctx, req, None).result
    }
}

/// How much of an `.emlx` is looked at for its count line: mailstore's bound
/// ([`mailstore::EMLX_COUNT_LINE_BYTES`]), so a count line longer than that is no count line
/// here either, and the file is read whole so the reader says why.
const EMLX_COUNT_LINE_BYTES: u64 = mailstore::EMLX_COUNT_LINE_BYTES as u64;

/// How much after the counted message is looked at for the property list: white space and
/// its first tag fit; a file whose tail is only white space this long is said to have none.
const EMLX_TAIL_SNIFF_BYTES: u64 = 4096;

/// The name a message of an mbox file is read under: only a detection hint, a mail document
/// never shows it.
const MBOX_MESSAGE_NAME: &str = "message.eml";

/// A mail file, open for reading.
struct MailFile {
    /// The path as the caller gave it, for messages.
    path: PathBuf,
    /// The folder the file is in, as a real path when it can be made one (for the layout).
    dir: Option<PathBuf>,
    /// The file name, lossy where it is not UTF-8: the detection hint and the `.emlx` frame.
    name: String,
    file: File,
    /// The format by content, the name as a hint.
    format: FormatId,
}

impl MailFile {
    /// Opens `path` read-only through a handle of its folder, never through a symlink, and
    /// detects its format. Only `eml`, `emlx` and `mbox` are mail files.
    fn open(p: &Pipeline, path: &Path) -> Result<MailFile, String> {
        let shown = path.display();
        let Some(file_name) = path.file_name() else {
            return Err(format!("{shown} names no file"));
        };
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let folder = match Folder::open(parent) {
            Ok(Some(folder)) => folder,
            Ok(None) => return Err(format!("cannot open {shown}: its folder is missing")),
            Err(e) => return Err(format!("cannot open {shown}: {e}")),
        };
        let file = match folder.open_file(file_name) {
            Ok(Some(file)) => file,
            Ok(None) => {
                return Err(format!("{shown} is a symlink or no regular file: not read"));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(format!("cannot open {shown}: it is missing"));
            }
            Err(e) => return Err(format!("cannot open {shown}: {e}")),
        };
        let name = file_name.to_string_lossy().into_owned();
        let format = p
            .detect_file(&file, &name)
            .map_err(|e| format!("cannot read {shown}: {e}"))?
            .0;
        if !matches!(format, FormatId::Eml | FormatId::Emlx | FormatId::Mbox) {
            return Err(format!(
                "{shown} is not a mail file: it is detected as {}",
                format_name(format)
            ));
        }
        Ok(MailFile {
            path: path.to_path_buf(),
            dir: std::fs::canonicalize(parent).ok(),
            name,
            file,
            format,
        })
    }

    fn shown(&self) -> String {
        self.path.display().to_string()
    }

    /// The whole file, at most the file limit.
    fn bytes(&mut self, p: &Pipeline) -> Result<Vec<u8>, String> {
        let max = p.config().limits.max_file_bytes;
        let shown = self.shown();
        let mut bytes = Vec::new();
        self.file
            .seek(SeekFrom::Start(0))
            .and_then(|_| {
                (&self.file)
                    .take(max.saturating_add(1))
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| format!("cannot read {shown}: {e}"))?;
        if bytes.len() as u64 > max {
            return Err(format!(
                "{shown} is larger than the file limit of {max} bytes: not read"
            ));
        }
        Ok(bytes)
    }

    /// The bytes [`read_mail`] reads: for an `.emlx` the count line and exactly the counted
    /// message, the message within the file limit (a Warning in `notes` when what follows it
    /// is no property list: the count may be wrong); every other file whole
    /// ([`MailFile::bytes`]). An `.emlx` whose count line cannot be framed is read whole, so
    /// the reader says why.
    fn mail_bytes(&mut self, p: &Pipeline, notes: &mut Vec<Loss>) -> Result<Vec<u8>, String> {
        if self.format != FormatId::Emlx {
            return self.bytes(p);
        }
        match self.emlx_frame(p, notes)? {
            Some(bytes) => Ok(bytes),
            None => self.bytes(p),
        }
    }

    /// The framed range of an `.emlx` ([`MailFile::mail_bytes`]): `None` when the file has no
    /// count line in its first [`EMLX_COUNT_LINE_BYTES`] bytes, a count of 0 or a count past
    /// its end.
    fn emlx_frame(
        &mut self,
        p: &Pipeline,
        notes: &mut Vec<Loss>,
    ) -> Result<Option<Vec<u8>>, String> {
        let max = p.config().limits.max_file_bytes;
        let shown = self.shown();
        let cannot = |e: std::io::Error| format!("cannot read {shown}: {e}");
        let size = self.file.metadata().map_err(cannot)?.len();
        let mut head = Vec::new();
        self.file.seek(SeekFrom::Start(0)).map_err(cannot)?;
        (&self.file)
            .take(EMLX_COUNT_LINE_BYTES)
            .read_to_end(&mut head)
            .map_err(cannot)?;
        let Some((count, start)) = emlx_count_line(&head) else {
            return Ok(None);
        };
        let start = start as u64;
        if count == 0 || count > size.saturating_sub(start) {
            return Ok(None);
        }
        if count > max {
            return Err(format!(
                "{shown} holds a message of {count} bytes, larger than the file limit of {max} \
                 bytes: not read"
            ));
        }
        let end = start + count;
        let mut bytes = Vec::new();
        self.file.seek(SeekFrom::Start(0)).map_err(cannot)?;
        (&self.file)
            .take(end)
            .read_to_end(&mut bytes)
            .map_err(cannot)?;
        if (bytes.len() as u64) < end {
            return Err(format!("{shown} changed while it was read: not read"));
        }
        let mut after = Vec::new();
        (&self.file)
            .take(EMLX_TAIL_SNIFF_BYTES)
            .read_to_end(&mut after)
            .map_err(cannot)?;
        if !after.is_empty() && !emlx_plist_follows(&after) {
            notes.push(Loss {
                location: "document".to_string(),
                what: EMLX_TAIL_NOTE.to_string(),
                why: LossReason::Damaged,
                severity: Severity::Warning,
            });
        }
        Ok(Some(bytes))
    }

    /// The source format of the file's mail: `Emlx`, `Maildir` for a file in a Maildir,
    /// else `Eml`.
    fn source_format(&self, place: &Layout) -> SourceFormat {
        match self.format {
            FormatId::Emlx => SourceFormat::Emlx,
            FormatId::Mbox => SourceFormat::Mbox,
            _ if place.maildir => SourceFormat::Maildir,
            _ => SourceFormat::Eml,
        }
    }
}

/// What the folders above a mail file show.
#[derive(Default)]
struct Layout {
    /// The mailbox of the file (none, or one).
    folders: Vec<MailboxPath>,
    /// The file is in `cur/` or `new/` of a Maildir.
    maildir: bool,
    /// The folder that holds `Messages/` when the file is in one (Apple Mail).
    messages_parent: Option<PathBuf>,
}

/// How many levels above `Messages/` the Apple Mail mailbox folder may lie: `<uuid>/Data/` and
/// up to three digit folders (`Data/<d>/<d>/<d>/Messages/`), as Apple Mail V3 and later write.
const APPLE_MAX_CLIMB: usize = 6;
/// How many Apple Mail mailboxes may hold each other (`A.mbox/B.mbox/...`); a deeper nesting
/// keeps the innermost levels. A bound on the folders listed, not a rule of Apple Mail.
const APPLE_MAX_NESTING: usize = 16;

impl Layout {
    /// The layout above `file`, from the listings of its folders (never from a name alone):
    /// - in `cur/` or `new/` of a folder [`classify_dir`] calls a Maildir: that mailbox, named
    ///   by [`mailbox_path`] with the folder above it as the root (so `.Archive.2019` below a
    ///   Maildir++ root is `Archive/2019`, the root itself `INBOX`);
    /// - in `Messages/` below an Apple Mail mailbox (`<name>.mbox`, directly or through
    ///   `<uuid>/Data/<d>/...`): that mailbox, below the mailboxes that hold it;
    /// - else none. A folder that cannot be listed shows nothing.
    fn of(file: &MailFile) -> Layout {
        let Some(dir) = &file.dir else {
            return Layout::default();
        };
        let leaf = dir.file_name().and_then(OsStr::to_str).unwrap_or("");
        let mut layout = Layout::default();
        if file.format != FormatId::Emlx && matches!(leaf, "cur" | "new") {
            layout.maildir_above(dir);
        } else if leaf == "Messages" {
            layout.messages_parent = dir.parent().map(Path::to_path_buf);
            layout.apple_above(dir);
        }
        layout
    }

    fn maildir_above(&mut self, dir: &Path) {
        let Some(mailbox) = dir.parent() else {
            return;
        };
        let Some((name, kind)) = classified(mailbox) else {
            return;
        };
        if !matches!(kind, DirKind::Maildir | DirKind::MaildirRoot) {
            return;
        }
        self.maildir = true;
        let root = mailbox
            .parent()
            .and_then(classified)
            .map_or(DirKind::Plain, |(_, kind)| kind);
        if let Some(path) = mailbox_path(root, &[(name, kind)]).filter(|p| !p.0.is_empty()) {
            self.folders = vec![path];
        }
    }

    fn apple_above(&mut self, messages: &Path) {
        let mut at = messages.parent();
        let mut levels: Vec<(String, DirKind)> = Vec::new();
        for _ in 0..APPLE_MAX_CLIMB {
            let Some(dir) = at else {
                return;
            };
            let Some((name, kind)) = classified(dir) else {
                return;
            };
            if kind == DirKind::AppleMailbox {
                levels.push((name, kind));
                at = dir.parent();
                break;
            }
            if !is_apple_storage(&name) {
                return;
            }
            at = dir.parent();
        }
        if levels.is_empty() {
            return;
        }
        let mut root = DirKind::Plain;
        while let Some(dir) = at {
            let Some((name, kind)) = classified(dir) else {
                break;
            };
            if kind != DirKind::AppleMailbox || levels.len() >= APPLE_MAX_NESTING {
                root = kind;
                break;
            }
            levels.push((name, kind));
            at = dir.parent();
        }
        levels.reverse();
        if let Some(path) = mailbox_path(root, &levels).filter(|p| !p.0.is_empty()) {
            self.folders = vec![path];
        }
    }

    /// The role of the file's mailbox: [`mailbox_role`] of the folder the layout shows, else
    /// `Unknown`.
    fn role(&self) -> MailboxRole {
        self.folders
            .first()
            .map_or(MailboxRole::Unknown, |path| mailbox_role(path, true))
    }

    /// The files of a partial `.emlx` in `Messages/`: `Attachments/<stem>/<part>/` in the
    /// folder that holds `Messages/`. `None` for any other file (the reader then names each
    /// part it lacks).
    fn partial_files(&self, file: &MailFile) -> Option<AttachmentFiles> {
        if file.format != FormatId::Emlx {
            return None;
        }
        let stem = partial_stem(&file.name)?;
        let base = Folder::open(self.messages_parent.as_deref()?)
            .ok()
            .flatten()?;
        Some(AttachmentFiles {
            base,
            stem: stem.to_string(),
        })
    }
}

/// The name and [`classify_dir`] kind of the folder `dir`, from its listing; `None` when it
/// cannot be listed or has no UTF-8 name.
fn classified(dir: &Path) -> Option<(String, DirKind)> {
    let name = dir.file_name()?.to_str()?.to_string();
    let folder = Folder::open(dir).ok().flatten()?;
    let entries: Vec<DirEntry> = folder
        .entries()
        .ok()?
        .into_iter()
        .filter_map(|(name, kind)| {
            Some(DirEntry {
                name: name.to_str()?.to_string(),
                dir: kind == EntryKind::Dir,
            })
        })
        .collect();
    let kind = classify_dir(&name, &entries);
    Some((name, kind))
}

/// A folder Apple Mail puts between a mailbox and its `Messages/`: `Data`, a digit folder or a
/// UUID.
fn is_apple_storage(name: &str) -> bool {
    let uuid = name.len() == 36
        && name.bytes().enumerate().all(|(i, b)| {
            matches!(i, 8 | 13 | 18 | 23) == (b == b'-') && (b == b'-' || b.is_ascii_hexdigit())
        });
    name == "Data" || (!name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())) || uuid
}

/// The note of an `.emlx` whose bytes after the counted message are no property list. A folder
/// run gives the same note for a message of a mailbox.
pub const EMLX_TAIL_NOTE: &str = "emlx: the bytes after the counted message are no property \
                                  list: the count may be wrong, the message may be cut";

/// The suffix Apple Mail gives a message whose attachment bodies are stored outside it.
const PARTIAL_SUFFIX: &str = ".partial.emlx";

/// The stem of a partial `.emlx` file name (`4711` of `4711.partial.emlx`, ASCII case ignored),
/// `None` for any other name.
fn partial_stem(name: &str) -> Option<&str> {
    let cut = name.len().checked_sub(PARTIAL_SUFFIX.len())?;
    let (stem, suffix) = (name.get(..cut)?, name.get(cut..)?);
    (suffix.eq_ignore_ascii_case(PARTIAL_SUFFIX) && !stem.is_empty()).then_some(stem)
}

/// The bodies Apple Mail keeps outside a partial `.emlx`: the one file in
/// `Attachments/<stem>/<part>/` of the folder that holds `Messages/`, read through folder
/// handles, never through a symlink.
pub struct AttachmentFiles {
    base: Folder,
    stem: String,
}

impl AttachmentFiles {
    /// The files of the partial `.emlx` with the stem `stem` (`4711` of `4711.partial.emlx`),
    /// below `messages_parent`, the folder that holds its `Messages/`.
    pub fn new(messages_parent: Folder, stem: &str) -> AttachmentFiles {
        AttachmentFiles {
            base: messages_parent,
            stem: stem.to_string(),
        }
    }
}

impl PartialFiles for AttachmentFiles {
    /// The part's file must be the only regular file in its folder (names that start with a
    /// dot are not counted): with none or more than one, which bytes are the part is not known,
    /// and the part is `Missing` with the count. Its size is checked before it is read, and it
    /// is read through a reader bounded to `max_bytes + 1`.
    fn part_bytes(&self, part_id: &str, max_bytes: u64) -> Result<Vec<u8>, PartialError> {
        let Some(segments) = partial_part_path(&self.stem, part_id) else {
            return Err(PartialError::Missing(format!(
                "the part id {} cannot name a folder",
                part_id.escape_debug()
            )));
        };
        let shown = segments.join("/");
        let mut folder: Option<Folder> = None;
        for segment in &segments {
            let opened = match &folder {
                None => self.base.sub(segment, false),
                Some(f) => f.sub(segment, false),
            };
            folder = Some(opened.map_err(|e| match e.kind() {
                ErrorKind::NotFound => PartialError::Missing(format!("there is no folder {shown}")),
                _ => PartialError::Unreadable(format!("cannot open {shown}: {e}")),
            })?);
        }
        let folder = folder.ok_or_else(|| PartialError::Missing(format!("no folder {shown}")))?;
        let entries = folder
            .entries()
            .map_err(|e| PartialError::Unreadable(format!("cannot list {shown}: {e}")))?;
        let files: Vec<_> = entries
            .into_iter()
            .filter(|(name, kind)| {
                *kind == EntryKind::File && !name.as_encoded_bytes().starts_with(b".")
            })
            .map(|(name, _)| name)
            .collect();
        let name = match files.as_slice() {
            [one] => one,
            [] => {
                return Err(PartialError::Missing(format!(
                    "there is no regular file in {shown}"
                )));
            }
            more => {
                return Err(PartialError::Missing(format!(
                    "there are {} files in {shown}: which one holds the part is not known",
                    more.len()
                )));
            }
        };
        let file = match folder.open_file(name) {
            Ok(Some(file)) => file,
            Ok(None) => {
                return Err(PartialError::Missing(format!(
                    "the file in {shown} is a symlink or no regular file"
                )));
            }
            Err(e) => {
                return Err(PartialError::Unreadable(format!(
                    "cannot open the file in {shown}: {e}"
                )));
            }
        };
        let size = rezzer_pipeline::file_meta(&file)
            .map_err(|e| PartialError::Unreadable(format!("cannot read the file in {shown}: {e}")))?
            .size;
        if size > max_bytes {
            return Err(PartialError::TooLarge);
        }
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| {
                PartialError::Unreadable(format!("cannot read the file in {shown}: {e}"))
            })?;
        if bytes.len() as u64 > max_bytes {
            return Err(PartialError::TooLarge);
        }
        Ok(bytes)
    }
}

/// The partial files of a forward: the files of the outer `.emlx` under the forward's part id
/// and a dot before the forward's own part ids (`2.` and `1` is `2.1`), as the outer mail
/// numbers the parts of a `message/rfc822` part.
pub struct ForwardFiles<'a> {
    files: &'a (dyn PartialFiles + Sync),
    prefix: String,
}

impl<'a> ForwardFiles<'a> {
    /// The partial files `files` of the mail that holds a forward, seen with the forward's own
    /// part ids: each id is asked for with `prefix` before it (see [`forward_prefix`]).
    pub fn new(files: &'a (dyn PartialFiles + Sync), prefix: String) -> ForwardFiles<'a> {
        ForwardFiles { files, prefix }
    }
}

impl PartialFiles for ForwardFiles<'_> {
    fn part_bytes(&self, part_id: &str, max_bytes: u64) -> Result<Vec<u8>, PartialError> {
        self.files
            .part_bytes(&format!("{}{part_id}", self.prefix), max_bytes)
    }
}

/// The prefix of the part ids of the forward `d` in the mail whose own prefix is `holder`
/// (`Some("")` for the file's mail when it has partial files): `None` when the holder has no
/// partial files or `d` is no `message/rfc822` part of it.
pub fn forward_prefix(holder: Option<&str>, d: &Derived) -> Option<String> {
    let id = d.part.as_deref()?;
    let holder = holder?;
    (d.kind == DerivedKind::Forward).then(|| format!("{holder}{id}."))
}

/// What one call of [`convert_file`] wrote, document by document.
#[derive(Default)]
struct Report {
    mails: Vec<String>,
    /// By root-relative path, in the order first written.
    written: Vec<WrittenFile>,
    /// Losses and completeness by document (`mail/<key>`, `attachment/<key>`): a part read
    /// again counts once.
    documents: Vec<(String, u64, Completeness)>,
    /// The pictures of each document (`mail/<key>`): how many, and the ones that need vision
    /// ([`FileReport::needs_vision`]). A document read again counts once.
    pictures: Vec<(String, usize, Vec<String>)>,
    /// Whether any mail of the file was read (not failed).
    mail_read: bool,
    /// Whether the file held any mail at all.
    mail_seen: bool,
    messages: Vec<String>,
    /// Whether the document of the first mail read is kept in `own` ([`write_mail`] gives it).
    keep_own: bool,
    own: Option<Document>,
    /// A read was cut by a stop that depends on time.
    time_cut: bool,
    /// The first file that could not be written.
    write_error: Option<String>,
}

impl Report {
    /// Adds the result of the document `dir/key` (`key` empty for a mail without a key).
    fn add(&mut self, dir: &str, key: &str, result: &RunResult) {
        self.add_written(dir, result);
        let losses = result
            .document
            .as_ref()
            .map_or(0, |d| d.losses.len() as u64);
        let id = format!("{dir}/{key}");
        if let Some(document) = &result.document {
            // A picture that shows a block of the text is none of the document's.
            let own = || document.assets.iter().filter(|a| a.shows.is_none());
            let vision = document
                .assets
                .iter()
                .filter(|a| a.needs_vision)
                .map(|a| match &a.path {
                    Some(path) => format!("{dir}/{path}"),
                    None => a.id.clone(),
                })
                .collect();
            let entry = (id.clone(), own().count(), vision);
            match self.pictures.iter_mut().find(|(d, _, _)| *d == id) {
                Some(old) => *old = entry,
                None => self.pictures.push(entry),
            }
        }
        match self.documents.iter_mut().find(|(d, _, _)| *d == id) {
            Some(old) => *old = (id, losses, result.completeness),
            None => self.documents.push((id, losses, result.completeness)),
        }
        match &result.message {
            Some(message) => self.messages.push(message.clone()),
            None if result.held => self.messages.push(format!(
                "{dir}/{key}.md is not written: a path it writes is held"
            )),
            None => {}
        }
    }

    /// Adds the files `result` wrote under `dir`, also when its document is not written.
    fn add_written(&mut self, dir: &str, result: &RunResult) {
        self.time_cut |= result.time_cut;
        if self.write_error.is_none() {
            self.write_error.clone_from(&result.write_error);
        }
        for w in &result.written {
            let path = format!("{dir}/{}", w.path);
            let file = WrittenFile {
                path: path.clone(),
                ..w.clone()
            };
            match self.written.iter_mut().find(|f| f.path == path) {
                // A document this call created and wrote again (with more names) is still
                // created by the call.
                Some(old) if old.written == Written::Created => {
                    *old = WrittenFile {
                        written: Written::Created,
                        ..file
                    }
                }
                Some(old) => *old = file,
                None => self.written.push(file),
            }
        }
    }

    fn finish(self) -> FileReport {
        let all_complete = self
            .documents
            .iter()
            .all(|(_, _, c)| *c == Completeness::Complete);
        let completeness = if !self.mail_read {
            Completeness::Failed
        } else if all_complete && self.messages.is_empty() {
            Completeness::Complete
        } else {
            Completeness::Partial
        };
        let mut message = self.messages.into_iter();
        let first = message.next();
        let more = message.count();
        let message = first.map(|m| match more {
            0 => m,
            1 => format!("{m} (and 1 more)"),
            n => format!("{m} (and {n} more)"),
        });
        let message = match (message, self.mail_seen) {
            (None, false) => Some("the file holds no mail".to_string()),
            (m, _) => m,
        };
        FileReport {
            mail: self.mails.first().cloned().unwrap_or_default(),
            mails: self.mails,
            written: self.written,
            losses: self.documents.iter().map(|(_, n, _)| n).sum(),
            assets: self.pictures.iter().map(|(_, n, _)| n).sum(),
            needs_vision: self
                .pictures
                .into_iter()
                .flat_map(|(_, _, vision)| vision)
                .collect(),
            completeness,
            message,
        }
    }
}

/// What one call of [`convert_file`] keeps across its mails: one mbox file is one run.
#[derive(Default)]
struct Run {
    /// The names each attachment key has in the mails read so far.
    names: HashMap<String, BTreeSet<String>>,
    /// The names each attachment document was written with.
    written: HashMap<String, BTreeSet<String>>,
    /// The mail keys of the call, each with the hash of the copy its document is written from:
    /// the file's own mails from the start (an mbox's chosen copies), forwards as written.
    mails: HashMap<String, String>,
    /// A test seam: the read of message `index` of an mbox in walk 1 or 2 fails when this
    /// says so, as an I/O error or a change between the walks would make it fail.
    #[cfg(test)]
    fail_read: Option<Box<dyn Fn(u8, u64) -> bool>>,
}

impl Run {
    /// The message of `span` in walk `walk` (1 for the keys, 2 for the writes).
    fn read_span(&self, span: &Span, file: &mut MailFile, walk: u8) -> Result<Vec<u8>, String> {
        #[cfg(test)]
        if self
            .fail_read
            .as_ref()
            .is_some_and(|fail| fail(walk, span.index))
        {
            return Err(format!(
                "cannot read message {} of {}: a test makes it fail",
                span.index + 1,
                file.shown()
            ));
        }
        let _ = walk;
        span.message(file)
    }
}

/// Writes the mail `bytes` (named `name`, read with `ctx`) and every part it holds into `out`:
/// forwards before attachments, so the names a later mail gives an attachment are known before
/// it is written; a part met again under a name not written yet is written again with every
/// name (`run` holds the names of every mail of the call). A forward whose key the call
/// already writes is not written again; a copy that differs is said in the report. A mail
/// document that cannot be written, or whose path is held (by a file Rezzer did not write),
/// writes none of its parts: `Stopped` says why, and the caller decides (a mail file stops,
/// an mbox goes on with its next mail).
#[allow(clippy::too_many_arguments)]
fn convert_mail(
    p: &Pipeline,
    name: &str,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
    out: &MailOut<'_>,
    run: &mut Run,
    report: &mut Report,
) -> Converted {
    let first = !report.mail_seen;
    report.mail_seen = true;
    let same = same_mail_hash(&bytes);
    let mut mail = read_mail(p, name, bytes, ctx, req, Some(out));
    let key = mail
        .facts
        .as_ref()
        .map(|f| f.key.clone())
        .unwrap_or_default();
    if mail.result.main_file.is_none() {
        let why = match (&mail.result.write_error, mail.result.held) {
            (Some(error), _) => Some(format!("it cannot be written: {error}")),
            (None, true) => Some(
                mail.result
                    .message
                    .clone()
                    .unwrap_or_else(|| "a path it writes is held".to_string()),
            ),
            (None, false) => None,
        };
        if let Some(why) = why {
            report.add_written(MAIL_DIR, &mail.result);
            return Converted::Stopped(format!(
                "{MAIL_DIR}/{key}.md is not written: {why}; none of its parts are written"
            ));
        }
    }
    report.add(MAIL_DIR, &key, &mail.result);
    if first && report.keep_own {
        report.own = mail.result.document.take();
    }
    if let Some(error) = &mail.result.write_error {
        // The document is written; a picture of it or the clean-up of its folder is not.
        report
            .messages
            .push(format!("{MAIL_DIR}/{key}.md is written, but {error}"));
    }
    if mail.result.completeness != Completeness::Failed {
        report.mail_read = true;
    }
    if !key.is_empty() && mail.result.main_file.is_some() {
        if !report.mails.contains(&key) {
            report.mails.push(key.clone());
        }
        run.mails.entry(key).or_insert(same);
    }
    collect_names(&mut run.names, mail.facts.as_ref());
    let holder = ctx.partial.map(|_| String::new());
    let mut queue: Vec<(Derived, Option<String>)> = mail
        .derived
        .into_iter()
        .map(|d| (d, holder.clone()))
        .collect();
    while !queue.is_empty() {
        let at = queue
            .iter()
            .position(|(d, _)| d.kind == DerivedKind::Forward)
            .unwrap_or(0);
        let (d, holder) = queue.remove(at);
        let prefix = forward_prefix(holder.as_deref(), &d);
        let files = match (prefix.clone(), ctx.partial) {
            (Some(prefix), Some(files)) => Some(ForwardFiles { files, prefix }),
            _ => None,
        };
        let partial_files = files.as_ref().map(|f| f as &(dyn PartialFiles + Sync));
        let (dir, key) = match d.kind {
            DerivedKind::Forward => (MAIL_DIR, d.key.clone()),
            DerivedKind::Attachment => (ATTACHMENT_DIR, d.key.clone()),
        };
        let all: Vec<String> = match d.kind {
            DerivedKind::Forward => {
                let same = match &d.bytes {
                    DerivedBytes::Memory(bytes) => Some(same_mail_hash(bytes)),
                    DerivedBytes::Spilled { .. } => None,
                };
                if let Some(written) = run.mails.get(&key) {
                    match same {
                        Some(same) if same == *written => {}
                        Some(_) => report.messages.push(format!(
                            "{MAIL_DIR}/{key}.md is written once in this call: a forwarded \
                             copy that differs from the one written is not written"
                        )),
                        None => report.messages.push(format!(
                            "{MAIL_DIR}/{key}.md is written once in this call: a forwarded \
                             copy too large to compare in memory is not written"
                        )),
                    }
                    continue;
                }
                run.mails
                    .insert(key.clone(), same.unwrap_or_else(|| d.sha256.clone()));
                Vec::new()
            }
            DerivedKind::Attachment => {
                let mut all = run.names.get(&key).cloned().unwrap_or_default();
                all.extend(d.name.iter().cloned());
                all.extend(d.more_names.iter().cloned());
                match run.written.get(&key) {
                    Some(done) if all.is_subset(done) => continue,
                    _ => {}
                }
                run.written.insert(key.clone(), all.clone());
                all.into_iter().collect()
            }
        };
        let done = read_derived_in(p, d, &all, req, out, partial_files);
        report.add(dir, &key, &done.result);
        if dir == MAIL_DIR {
            let facts = done
                .result
                .document
                .as_ref()
                .and_then(|d| d.facets.mail.as_ref());
            collect_names(&mut run.names, facts);
        }
        queue.extend(done.derived.into_iter().map(|d| (d, prefix.clone())));
    }
    Converted::Done
}

/// The hash two copies of one mail are compared by in [`Run::mails`]: the bytes without the
/// line ends they end in. An mbox message may keep empty lines at its end (all but the one
/// before the next separator), a forwarded part does not; only the comparison uses this hash, never a document.
fn same_mail_hash(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|b| !matches!(b, b'\r' | b'\n'))
        .map_or(0, |i| i + 1);
    sha256_hex(&bytes[..end])
}

/// What [`convert_mail`] did with a mail.
enum Converted {
    /// The mail and its parts were read and written (or their failed documents).
    Done,
    /// The mail's document is held or cannot be written: nothing of the mail was written. Why.
    Stopped(String),
}

/// Adds the name of each attachment of `facts` to the names of its key: a second name for the
/// same bytes in one mail is only there, not in the derived parts.
fn collect_names(
    names: &mut HashMap<String, BTreeSet<String>>,
    facts: Option<&rezzer_model::MailFacts>,
) {
    for a in facts.into_iter().flat_map(|f| f.attachments.iter()) {
        if let (false, Some(name)) = (a.key.is_empty(), &a.name) {
            names.entry(a.key.clone()).or_default().insert(name.clone());
        }
    }
}

/// One message of an mbox file: its span and what the splitter said about it.
struct Span {
    offset: u64,
    len: u64,
    sha256: String,
    index: u64,
    notes: Vec<Loss>,
    /// Its header block holds `X-Gmail-Labels` (cut header blocks never do).
    labelled: bool,
}

/// The spans of an mbox file ([`mbox_spans`]).
struct Spans {
    spans: Vec<Span>,
    /// What of the file is not read, as text.
    losses: Vec<String>,
    /// The file is a Takeout export ([`mailstore::is_takeout`]): every message, those over the
    /// file limit included, was split and carries `X-Gmail-Labels`, and there are at least two.
    takeout: bool,
}

impl Span {
    /// The message: the span without its separator line, unquoted, checked against the hash
    /// the splitter made.
    fn message(&self, file: &mut MailFile) -> Result<Vec<u8>, String> {
        let shown = file.shown();
        let mut raw = Vec::new();
        file.file
            .seek(SeekFrom::Start(self.offset))
            .and_then(|_| (&file.file).take(self.len).read_to_end(&mut raw))
            .map_err(|e| format!("cannot read {shown}: {e}"))?;
        let body = raw
            .iter()
            .position(|b| *b == b'\n')
            .map_or(raw.len(), |i| i + 1);
        let message = unquote(&raw[body..]);
        if sha256_hex(&message) != self.sha256 {
            return Err(format!(
                "message {} of {shown} changed while it was read: not read",
                self.index + 1
            ));
        }
        Ok(message)
    }
}

/// The messages of the mbox `file` (each at most `max` bytes), and what else the file holds,
/// one line each (no message is dropped without one). The spans are collected first and read
/// after the walk: the splitter reads the file through the same handle.
fn mbox_spans(file: &mut MailFile, max: u64) -> Result<Spans, String> {
    let shown = file.shown();
    file.file
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("cannot read {shown}: {e}"))?;
    let caps = MboxCaps {
        max_message_bytes: max,
        max_head_bytes: MBOX_HEAD_BYTES,
    };
    let mut spans = Vec::new();
    let mut file_losses = Vec::new();
    let mut pending: Vec<Loss> = Vec::new();
    let mut too_large: u64 = 0;
    let mut cut = false;
    for event in Splitter::new(BufReader::new(&file.file), caps) {
        let event = match event {
            Ok(event) => event,
            Err(e) => {
                file_losses.push(format!("the rest of {shown} cannot be read: {e}"));
                cut = true;
                break;
            }
        };
        match event {
            MboxEvent::Message(entry) => spans.push(Span {
                offset: entry.offset,
                // The empty line before the next separator is not the message's.
                len: entry.len - entry.tail,
                labelled: !entry.head_cut && rezzer_read_mail::head_has_gmail_labels(&entry.head),
                sha256: entry.sha256,
                index: entry.index,
                notes: std::mem::take(&mut pending),
            }),
            MboxEvent::TooLarge { index, len, .. } => {
                too_large += 1;
                pending.clear();
                file_losses.push(format!(
                    "message {} of {len} bytes is larger than the file limit of {max} bytes: \
                     not read",
                    index + 1
                ));
            }
            MboxEvent::Preamble { len } => file_losses.push(format!(
                "{len} bytes before the first separator line are no message: not read"
            )),
            MboxEvent::UndatedFrom {
                index: Some(_),
                line,
            } => pending.push(Loss {
                location: format!("mbox line {line}"),
                what: "a line starting with From without a date is read as text of the \
                       message"
                    .to_string(),
                why: LossReason::Uncertain,
                severity: Severity::Info,
            }),
            // In the preamble: said with the preamble.
            MboxEvent::UndatedFrom { index: None, .. } => {}
            MboxEvent::PossibleSeparator {
                index: Some(_),
                line,
            } => pending.push(Loss {
                location: format!("mbox line {line}"),
                what: "a line starting with From and ending in a date is read as text of the \
                       message: it may start another message, so two messages may be merged"
                    .to_string(),
                why: LossReason::Uncertain,
                severity: Severity::Warning,
            }),
            MboxEvent::PossibleSeparator { index: None, line } => file_losses.push(format!(
                "line {line} before the first separator may start a message: not read"
            )),
        }
    }
    let labelled = spans.iter().filter(|s| s.labelled).count() as u64;
    let messages = spans.len() as u64 + too_large;
    let takeout = !cut && mailstore::is_takeout(messages, labelled);
    // Every message read and labelled, but not the whole file: the support is not known, and
    // each document says so (as the store walk does).
    if !takeout && mailstore::labels_unknown(messages, spans.len() as u64, labelled, cut) {
        for span in &mut spans {
            span.notes.push(Loss {
                location: "document".to_string(),
                what: mailstore::LABELS_UNKNOWN.to_string(),
                why: LossReason::Uncertain,
                severity: Severity::Info,
            });
        }
    }
    Ok(Spans {
        takeout,
        spans,
        losses: file_losses,
    })
}

/// How many messages the mbox `file` holds, over the file limit or not.
fn mbox_count(file: &mut MailFile, max: u64) -> u64 {
    if file.file.seek(SeekFrom::Start(0)).is_err() {
        return 0;
    }
    let caps = MboxCaps {
        max_message_bytes: max,
        max_head_bytes: MBOX_HEAD_BYTES,
    };
    Splitter::new(BufReader::new(&file.file), caps)
        .map_while(Result::ok)
        .filter(|e| matches!(e, MboxEvent::Message(_) | MboxEvent::TooLarge { .. }))
        .count() as u64
}

/// Writes every message of the mbox `file` as [`convert_mail`] writes a mail, each key once.
/// Copies of one key give one document, whatever their order in the file: the copy with the
/// smallest hash (the first of identical ones), with the number of copies and whether they
/// differ; the report names each copy left out. A message whose document cannot be written
/// is said in the report, and the next message is written.
///
/// The file is walked twice: once for the keys, once for the writes. No failed read is
/// silent. When the chosen copy cannot be read in the second walk, the next copy in (hash,
/// index) order is written. A message that could not be read in the first walk is said; when
/// it reads in the second, it is written only when no other message has its key.
fn convert_mbox(
    p: &Pipeline,
    file: &mut MailFile,
    req: &Request,
    out: &MailOut<'_>,
    run: &mut Run,
    report: &mut Report,
) -> Result<(), MailError> {
    let max = p.config().limits.max_file_bytes;
    let Spans {
        spans,
        losses: file_losses,
        takeout,
    } = mbox_spans(file, max).map_err(MailError::Source)?;
    let addresses = p.account_addresses(req);
    let reads = reads_for(p);
    // Walk 1: the key of each message, so the chosen copy does not depend on the order, and
    // the hash a forward is compared by ([`same_mail_hash`]).
    let mut keys: Vec<Result<Option<String>, String>> = Vec::with_capacity(spans.len());
    let mut same: Vec<String> = Vec::with_capacity(spans.len());
    for span in &spans {
        let read = run.read_span(span, file, 1);
        same.push(read.as_deref().map(same_mail_hash).unwrap_or_default());
        keys.push(read.map(|bytes| {
            message_key(&bytes, MBOX_MESSAGE_NAME, SourceFormat::Mbox).map(|k| k.key)
        }));
    }
    // The copies of each key in (hash, index) order, as positions in `spans`.
    let mut copies: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, key) in keys.iter().enumerate() {
        if let Ok(Some(key)) = key {
            copies.entry(key.clone()).or_default().push(at);
        }
    }
    for all in copies.values_mut() {
        all.sort_by(|a, b| {
            (spans[*a].sha256.as_str(), spans[*a].index)
                .cmp(&(spans[*b].sha256.as_str(), spans[*b].index))
        });
    }
    for (key, all) in &copies {
        run.mails.insert(key.clone(), same[all[0]].clone());
    }
    let ctx_of = |notes: Vec<Loss>, mail_copies: Option<MailCopies>| {
        let mut ctx = MessageContext::alone(SourceFormat::Mbox);
        ctx.reads = &reads;
        ctx.account_addresses = &addresses;
        ctx.notes = notes;
        ctx.copies = mail_copies;
        ctx.takeout = takeout;
        ctx
    };
    // Walk 2. A key is written at the place of its chosen copy.
    for (at, key) in keys.iter().enumerate() {
        let span = &spans[at];
        let key = match key {
            Ok(key) => key.clone(),
            Err(why) => {
                // Not read in walk 1: its key is not known to the copy rule.
                let bytes = match run.read_span(span, file, 2) {
                    Ok(bytes) => bytes,
                    Err(again) => {
                        report.messages.push(again);
                        continue;
                    }
                };
                let key = message_key(&bytes, MBOX_MESSAGE_NAME, SourceFormat::Mbox).map(|k| k.key);
                if let Some(key) = key.as_ref().filter(|k| run.mails.contains_key(*k)) {
                    report.messages.push(format!(
                        "message {} could not be read when the copies were compared ({why}): \
                         it has the key {key} of another message of the file and is not written",
                        span.index + 1
                    ));
                    continue;
                }
                report.messages.push(format!(
                    "message {} could not be read when the copies were compared ({why}): it is \
                     written, read the second time",
                    span.index + 1
                ));
                if let Some(key) = key {
                    run.mails.insert(key, same_mail_hash(&bytes));
                }
                write_message(
                    p,
                    bytes,
                    &ctx_of(span.notes.clone(), None),
                    req,
                    out,
                    run,
                    report,
                );
                continue;
            }
        };
        let Some(all) = key.as_ref().and_then(|k| copies.get(k)) else {
            match run.read_span(span, file, 2) {
                Ok(bytes) => write_message(
                    p,
                    bytes,
                    &ctx_of(span.notes.clone(), None),
                    req,
                    out,
                    run,
                    report,
                ),
                Err(message) => report.messages.push(message),
            }
            continue;
        };
        let key = key.unwrap_or_default();
        // Only at the place of the first copy in the file: the key is written once.
        if all.iter().min() != Some(&at) {
            continue;
        }
        let count = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let differ = all.iter().any(|i| spans[*i].sha256 != spans[all[0]].sha256);
        let mail_copies = (count > 1).then_some(MailCopies { count, differ });
        let mut written: Option<usize> = None;
        for &i in all {
            match run.read_span(&spans[i], file, 2) {
                Ok(bytes) => {
                    run.mails.insert(key.clone(), same_mail_hash(&bytes));
                    let ctx = ctx_of(spans[i].notes.clone(), mail_copies.clone());
                    write_message(p, bytes, &ctx, req, out, run, report);
                    written = Some(i);
                    break;
                }
                Err(message) => report.messages.push(message),
            }
        }
        match written {
            Some(w) => {
                let rule = if w == all[0] {
                    "the copy with the smallest hash"
                } else {
                    "the copy with the smallest hash that could be read"
                };
                for &i in all.iter().filter(|i| **i != w) {
                    report.messages.push(format!(
                        "message {} is a copy of the mail {key} of message {} of the file: one \
                         document is written, from {rule}",
                        spans[i].index + 1,
                        spans[w].index + 1
                    ));
                }
            }
            None => {
                run.mails.remove(&key);
                report.messages.push(format!(
                    "no copy of the mail {key} in the file can be read: it is not written"
                ));
            }
        }
    }
    report.messages.extend(file_losses);
    Ok(())
}

/// Writes one message of an mbox with [`convert_mail`]; a stopped mail is said in the report.
fn write_message(
    p: &Pipeline,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
    out: &MailOut<'_>,
    run: &mut Run,
    report: &mut Report,
) {
    if let Converted::Stopped(why) =
        convert_mail(p, MBOX_MESSAGE_NAME, bytes, ctx, req, out, run, report)
    {
        report.messages.push(why);
    }
}

/// Reads the mail `bytes` inline as one document: the mail, then each part it holds as a
/// section ([`merge_parts`]). The source is named by the mail's key, as [`read_mail`] names it.
fn merged_read(
    p: &Pipeline,
    name: &str,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
) -> RunResult {
    let opened = match p.open_bytes(name, bytes, None) {
        Ok(opened) => opened,
        Err(e) => return failed(e.to_string(), None),
    };
    let src = opened.source();
    let key = rezzer_pipeline::contained(|| message_key(src.bytes(), &src.name, ctx.source_format))
        .ok()
        .flatten();
    let expected = key.as_ref().map(|k| k.key.as_str());
    let include_hidden = req.include_hidden;
    let read = |src: &Source, opts: &ReadOptions, budget: &Budget| -> ReadOutcome {
        let mut read = read_message(src, ctx, opts, budget);
        let outcome = &mut read.outcome;
        clear_file_facts(&mut outcome.document.source);
        let got = outcome
            .document
            .facets
            .mail
            .as_ref()
            .map(|m| m.key.as_str());
        if let Some(what) = key_mismatch(expected, got) {
            outcome.document.losses.push(Loss {
                location: "document".into(),
                what,
                why: LossReason::Internal,
                severity: Severity::Error,
            });
            outcome.completeness = Completeness::Failed;
            return read.outcome;
        }
        if let Some(key) = &key {
            message_source(&mut outcome.document.source, key);
        }
        let max = budget.limits().max_container_depth;
        let parts = std::mem::take(&mut read.derived);
        let above = chain_with(&[], expected);
        let derived = route_parts(p, ctx.depth, max, &above, outcome, parts);
        let merge = Merge {
            p,
            opts,
            budget,
            include_hidden,
        };
        let holder = ctx.partial.map(|files| (files, String::new()));
        let mut n = 0;
        merge.parts(outcome, derived, holder, &mut n);
        read.outcome
    };
    p.run_with(opened, req, &read)
}

/// What an inline read of parts shares: the pipeline, the read's options and budget, and
/// whether hidden ZIP members are listed as read.
struct Merge<'a> {
    p: &'a Pipeline,
    opts: &'a ReadOptions,
    budget: &'a Budget,
    include_hidden: bool,
}

impl Merge<'_> {
    /// Appends each of `derived` to `outcome` as a section after its body: an attachment the
    /// registry has a reader for (a ZIP as its list of members), a forward as its mail with its
    /// own parts merged the same way. `holder` is the partial files of the mail that holds
    /// them, with that mail's part id prefix. `n` numbers the sections for the asset ids.
    /// A part that is not read is a loss in the mail, never a silent gap.
    fn parts(
        &self,
        outcome: &mut ReadOutcome,
        derived: Vec<Derived>,
        holder: Option<(&(dyn PartialFiles + Sync), String)>,
        n: &mut usize,
    ) {
        let max = self.budget.limits().max_container_depth;
        for d in derived {
            *n += 1;
            let tag = format!("att{n}-");
            let name = d.name.clone().unwrap_or_else(|| d.key.clone());
            let bytes = match d.bytes {
                DerivedBytes::Memory(ref bytes) => bytes.clone(),
                DerivedBytes::Spilled { .. } => {
                    outcome.document.losses.push(warning(
                        format!("attachment {name}"),
                        "its bytes are not in memory: not read inline".to_string(),
                        LossReason::Limit,
                    ));
                    partial(&mut outcome.completeness);
                    continue;
                }
            };
            match d.kind {
                DerivedKind::Attachment => self.attachment(outcome, &d, name, bytes, &tag),
                DerivedKind::Forward if d.depth > max => {
                    outcome.document.losses.push(warning(
                        format!("forward {}", d.key),
                        format!(
                            "the forwarded mail lies {} levels deep, past the limit of {max}: \
                             not read",
                            d.depth
                        ),
                        LossReason::Limit,
                    ));
                    partial(&mut outcome.completeness);
                }
                DerivedKind::Forward => {
                    let prefix = forward_prefix(holder.as_ref().map(|(_, p)| p.as_str()), &d);
                    let files = match (&holder, prefix) {
                        (Some((files, _)), Some(prefix)) => Some(ForwardFiles {
                            files: *files,
                            prefix,
                        }),
                        _ => None,
                    };
                    self.forward(outcome, &d, bytes, files.as_ref(), &tag, n);
                }
            }
        }
    }

    fn attachment(
        &self,
        outcome: &mut ReadOutcome,
        d: &Derived,
        name: String,
        bytes: Vec<u8>,
        tag: &str,
    ) {
        let shown = format!("attachment {name}");
        let opened = match self.p.open_bytes(&name, bytes, Some(&d.mime)) {
            Ok(opened) => opened,
            Err(e) => {
                outcome.document.losses.push(warning(
                    shown,
                    format!("not read: {e}"),
                    LossReason::Limit,
                ));
                partial(&mut outcome.completeness);
                return;
            }
        };
        let src = opened.source();
        let read = if src.format == FormatId::Zip {
            let at = ZipAt {
                depth: d.depth,
                include_hidden: self.include_hidden,
            };
            let mut members = Vec::new();
            let mut read = zip_members(self.p, src, at, &d.chain, self.budget, &mut members);
            if !members.is_empty() {
                read.document.losses.push(Loss {
                    location: "members".to_string(),
                    what: format!(
                        "{} not read in an inline read: convert the mail with an output \
                         folder to read them",
                        if members.len() == 1 {
                            "1 member is".to_string()
                        } else {
                            format!("{} members are", members.len())
                        }
                    ),
                    why: LossReason::Limit,
                    severity: Severity::Info,
                });
            }
            read
        } else if src.format == FormatId::Empty
            || self.p.registry().for_format(src.format).is_none()
        {
            outcome.document.losses.push(Loss {
                location: shown,
                what: format!(
                    "Rezzer has no reader for its format ({}): listed with the mail's parts, \
                     not read",
                    format_name(src.format)
                ),
                why: LossReason::Unsupported,
                severity: Severity::Info,
            });
            return;
        } else {
            let opts = self.part_options(tag);
            self.p.read_registered(src, &opts, self.budget)
        };
        append_section(outcome, format!("Attachment: {name}"), &shown, tag, read);
    }

    /// The read options of the part appended under `tag`. Vision IDs name the parts as this
    /// merge's document shows them (`att1-page-2`): the part reads its own IDs (`page-2`), so
    /// it gets the IDs under its tag without the tag, and no vision when none is under it. A
    /// forward's parts get them once more without their own tag (`att1-att2-page-2`).
    fn part_options(&self, tag: &str) -> ReadOptions {
        let mut opts = self.opts.clone();
        if let Some(VisionSelection::Ids(ids)) = &opts.vision {
            let own: Vec<String> = ids
                .iter()
                .filter_map(|id| id.strip_prefix(tag))
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect();
            opts.vision = (!own.is_empty()).then_some(VisionSelection::Ids(own));
        }
        opts
    }

    fn forward(
        &self,
        outcome: &mut ReadOutcome,
        d: &Derived,
        bytes: Vec<u8>,
        files: Option<&ForwardFiles<'_>>,
        tag: &str,
        n: &mut usize,
    ) {
        let format = d.mail_format.unwrap_or(SourceFormat::Eml);
        let shown = format!("forward {}", d.key);
        let opened = match self
            .p
            .open_bytes(&format!("{}.{}", d.key, format.name()), bytes, None)
        {
            Ok(opened) => opened,
            Err(e) => {
                outcome.document.losses.push(warning(
                    shown,
                    format!("not read: {e}"),
                    LossReason::Limit,
                ));
                partial(&mut outcome.completeness);
                return;
            }
        };
        let reads = reads_for(self.p);
        let mut ctx = MessageContext::alone(format);
        ctx.reads = &reads;
        ctx.depth = d.depth;
        ctx.partial = files.map(|f| f as &(dyn PartialFiles + Sync));
        let opts = self.part_options(tag);
        let mut read = read_message(opened.source(), &ctx, &opts, self.budget);
        let parts = std::mem::take(&mut read.derived);
        let max = self.budget.limits().max_container_depth;
        let above = chain_with(&d.chain, Some(&d.key));
        let nested = route_parts(self.p, d.depth, max, &above, &mut read.outcome, parts);
        let holder = files.map(|f| (f as &(dyn PartialFiles + Sync), String::new()));
        // The forward's own parts read the IDs under its tag, as the forward does.
        let inner = Merge {
            opts: &opts,
            ..*self
        };
        inner.parts(&mut read.outcome, nested, holder, n);
        let subject = read
            .outcome
            .document
            .facets
            .mail
            .as_ref()
            .and_then(|m| m.subject.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| d.key.clone());
        let shown = format!("forwarded mail {subject}");
        append_section(
            outcome,
            format!("Forwarded mail: {subject}"),
            &shown,
            tag,
            read.outcome,
        );
    }
}

/// The format's name for a message: its model name, lowercase.
fn format_name(format: FormatId) -> String {
    format!("{format:?}").to_ascii_lowercase()
}

/// A Warning at `location`.
fn warning(location: String, what: String, why: LossReason) -> Loss {
    Loss {
        location,
        what,
        why,
        severity: Severity::Warning,
    }
}

/// Appends the document of `part` to `outcome` as a section titled `title` after its body: its
/// body blocks, its losses at `<shown>: <location>`, its assets and their bytes with the id
/// prefix `tag` (also where its blocks name them). A part that is not complete makes the mail
/// partial.
fn append_section(
    outcome: &mut ReadOutcome,
    title: String,
    shown: &str,
    tag: &str,
    part: ReadOutcome,
) {
    let ReadOutcome {
        document,
        completeness,
        blobs,
        targets,
    } = part;
    let mut blocks = document.body;
    rename_media(&mut blocks, tag);
    // Every anchor of the part gets its tag, with or without vision: two attachments never
    // share an anchor (both have a page `p1`), and the anchors of a mail are the same whatever
    // the options of the read.
    rename_anchors(&mut blocks, tag);
    // The part's vision targets go with it, under its tag: their IDs as its assets, the
    // anchors they are placed at as its blocks, and their losses under `shown`.
    outcome.targets.extend(targets.into_iter().map(|mut t| {
        t.id = format!("{tag}{}", t.id);
        t.part = format!("{tag}{}", t.part);
        t.after = t.after.map(|a| Anchor(format!("{tag}{}", a.0)));
        t.scope = Some(match t.scope {
            Some(inner) => format!("{shown}: {inner}"),
            None => shown.to_string(),
        });
        t
    }));
    let doc = &mut outcome.document;
    doc.body.push(Block::Section {
        kind: rezzer_model::SectionKind::Part,
        title: Some(title),
        anchor: None,
        blocks,
    });
    doc.losses.extend(document.losses.into_iter().map(|mut l| {
        l.location = format!("{shown}: {}", l.location);
        l
    }));
    doc.assets.extend(document.assets.into_iter().map(|mut a| {
        a.id = format!("{tag}{}", a.id);
        a.shows = a.shows.map(|s| Anchor(format!("{tag}{}", s.0)));
        a
    }));
    outcome.blobs.extend(blobs.into_iter().map(|mut b| {
        b.asset = format!("{tag}{}", b.asset);
        b
    }));
    if completeness != Completeness::Complete {
        partial(&mut outcome.completeness);
    }
}

/// Puts `tag` before every anchor the blocks carry, at any depth: block anchors, table cell
/// anchors and anchor marks in the text. A walk with a stack: a hostile file can nest blocks
/// very deeply. In-page links are left: they name a heading's fragment, not an anchor.
fn rename_anchors(blocks: &mut [Block], tag: &str) {
    let tagged = |anchor: &mut Option<Anchor>| {
        if let Some(a) = anchor {
            a.0 = format!("{tag}{}", a.0);
        }
    };
    let mut stack: Vec<&mut Block> = blocks.iter_mut().collect();
    while let Some(block) = stack.pop() {
        match block {
            Block::Section { anchor, blocks, .. }
            | Block::Quote { anchor, blocks, .. }
            | Block::Callout { anchor, blocks, .. }
            | Block::ModelRead { anchor, blocks, .. } => {
                tagged(anchor);
                stack.extend(blocks.iter_mut());
            }
            Block::Heading {
                anchor, inlines, ..
            }
            | Block::Paragraph {
                anchor, inlines, ..
            }
            | Block::Task {
                anchor, inlines, ..
            } => {
                tagged(anchor);
                rename_marks(inlines, tag);
            }
            Block::List { anchor, items, .. } => {
                tagged(anchor);
                stack.extend(items.iter_mut().flat_map(|item| item.iter_mut()));
            }
            Block::Table { anchor, rows, .. } => {
                tagged(anchor);
                for cell in rows.iter_mut().flatten() {
                    tagged(&mut cell.anchor);
                    rename_marks(&mut cell.inlines, tag);
                }
            }
            Block::Code { anchor, .. }
            | Block::Spatial { anchor, .. }
            | Block::Math { anchor, .. }
            | Block::Media { anchor, .. }
            | Block::Rule { anchor } => tagged(anchor),
        }
    }
}

/// Puts `tag` before the anchor of every anchor mark in `inlines`, inside links too.
fn rename_marks(inlines: &mut [Inline], tag: &str) {
    let mut stack: Vec<&mut Inline> = inlines.iter_mut().collect();
    while let Some(inline) = stack.pop() {
        match inline {
            Inline::AnchorMark { anchor } => anchor.0 = format!("{tag}{}", anchor.0),
            Inline::Link { inlines, .. } => stack.extend(inlines.iter_mut()),
            _ => {}
        }
    }
}

/// Puts `tag` before every asset id the blocks name (media blocks and pictures in table cells,
/// at any depth) and before the target a model's reading names, as the part's vision targets
/// get it. A walk with a stack, as in [`rename_anchors`].
fn rename_media(blocks: &mut [Block], tag: &str) {
    let mut stack: Vec<&mut Block> = blocks.iter_mut().collect();
    while let Some(block) = stack.pop() {
        match block {
            Block::Media { asset, .. } => *asset = format!("{tag}{asset}"),
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => stack.extend(blocks.iter_mut()),
            Block::ModelRead { target, blocks, .. } => {
                *target = format!("{tag}{target}");
                stack.extend(blocks.iter_mut());
            }
            Block::List { items, .. } => {
                stack.extend(items.iter_mut().flat_map(|item| item.iter_mut()));
            }
            Block::Table { rows, .. } => {
                for media in rows.iter_mut().flatten().flat_map(|c| &mut c.media) {
                    media.asset = format!("{tag}{}", media.asset);
                }
            }
            Block::Heading { .. }
            | Block::Paragraph { .. }
            | Block::Task { .. }
            | Block::Code { .. }
            | Block::Spatial { .. }
            | Block::Math { .. }
            | Block::Rule { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_stems() {
        assert_eq!(partial_stem("4711.partial.emlx"), Some("4711"));
        assert_eq!(partial_stem("4711.PARTIAL.EMLX"), Some("4711"));
        assert_eq!(partial_stem(".partial.emlx"), None);
        assert_eq!(partial_stem("4711.emlx"), None);
        assert_eq!(partial_stem("ü.partial.emlx"), Some("ü"));
    }

    #[test]
    fn apple_storage_names() {
        for name in ["Data", "0", "12", "1A2B3C4D-0000-1111-2222-333344445555"] {
            assert!(is_apple_storage(name), "{name}");
        }
        for name in ["", "Inbox", "1A2B3C4D00001111222233334444555566", "Data2"] {
            assert!(!is_apple_storage(name), "{name}");
        }
    }

    #[test]
    fn nested_media_get_the_tag() {
        let media = |id: &str| Block::Media {
            asset: id.to_string(),
            alt: None,
            anchor: None,
            place: None,
        };
        let mut blocks = vec![
            media("a"),
            Block::Section {
                kind: rezzer_model::SectionKind::Part,
                title: None,
                anchor: None,
                blocks: vec![Block::List {
                    ordered: false,
                    start: None,
                    items: vec![vec![media("b")]],
                    anchor: None,
                }],
            },
        ];
        rename_media(&mut blocks, "att1-");
        let ids: Vec<String> = format!("{blocks:?}")
            .split("asset: \"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap().to_string())
            .collect();
        assert_eq!(ids, vec!["att1-a", "att1-b"]);
    }

    /// A model's reading gets the tag on the target it names and on the pictures in it.
    #[test]
    fn media_in_a_model_reading_get_the_tag() {
        let mut blocks = vec![Block::ModelRead {
            target: "page-1".to_string(),
            model: "m".to_string(),
            certainty: 0.5,
            blocks: vec![Block::Media {
                asset: "a".to_string(),
                alt: None,
                anchor: None,
                place: None,
            }],
            differs: Vec::new(),
            anchor: None,
        }];
        rename_media(&mut blocks, "att1-");
        let Block::ModelRead { target, blocks, .. } = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(target, "att1-page-1");
        assert!(
            matches!(&blocks[0], Block::Media { asset, .. } if asset == "att1-a"),
            "{blocks:?}"
        );
    }

    fn mail_pipeline() -> Pipeline {
        let mut registry = rezzer_model::Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        registry.register(Box::new(rezzer_read_mail::MailReader));
        let config = rezzer_pipeline::Config {
            cache: false,
            ..rezzer_pipeline::Config::default()
        };
        Pipeline::new(config, registry)
    }

    fn copy(body: &str) -> String {
        format!(
            "From: Anne <anne@example.org>\r\nTo: Bert <bert@example.org>\r\n\
             Subject: Copy\r\nDate: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
             Message-ID: <walks@example.org>\r\nContent-Type: text/plain\r\n\r\n{body}\r\n"
        )
    }

    /// Converts the mbox [copy one, copy two, another mail] with the read seam `fail`: the
    /// report and the text of every document written.
    fn walks(fail: Option<Box<dyn Fn(u8, u64) -> bool>>) -> (FileReport, String) {
        let dir = tempfile::tempdir().unwrap();
        let other = copy("Another mail.").replace("walks@", "other-walks@");
        let mut mbox = String::new();
        for m in [copy("Copy one."), copy("Copy two."), other] {
            mbox.push_str("From anne@example.org Mon Dec  7 09:30:00 2026\n");
            mbox.push_str(&m);
            mbox.push('\n');
        }
        let path = dir.path().join("walks.mbox");
        std::fs::write(&path, mbox).unwrap();
        let p = mail_pipeline();
        let mut file = MailFile::open(&p, &path).unwrap();
        let root = Folder::create(&dir.path().join("out")).unwrap();
        let out = MailOut {
            root: &root,
            tmp: None,
            include_hidden: false,
        };
        let mut run = Run {
            fail_read: fail,
            ..Run::default()
        };
        let mut report = Report::default();
        let req = Request::default();
        convert_mbox(&p, &mut file, &req, &out, &mut run, &mut report).unwrap();
        let mut all = String::new();
        for w in &report.written {
            all.push_str(&std::fs::read_to_string(dir.path().join("out").join(&w.path)).unwrap());
        }
        (report.finish(), all)
    }

    /// Which copy (0 or 1) the smallest-hash rule picks, from a run without a seam.
    fn chosen_copy() -> u64 {
        let (_, all) = walks(None);
        if all.contains("Copy one.") { 0 } else { 1 }
    }

    /// Re-review N2, W1: a copy that walk 1 cannot read never replaces the chosen copy, and
    /// the failure is said.
    #[test]
    fn a_copy_unread_in_walk_one_is_said_and_replaces_nothing() {
        let other = 1 - chosen_copy();
        let (report, all) = walks(Some(Box::new(move |walk, index| {
            walk == 1 && index == other
        })));
        let (kept, left) = if other == 0 {
            ("Copy two.", "Copy one.")
        } else {
            ("Copy one.", "Copy two.")
        };
        assert!(all.contains(kept), "{all}");
        assert!(!all.contains(left), "{all}");
        assert_eq!(report.completeness, Completeness::Partial);
        let message = report.message.unwrap_or_default();
        assert!(
            message.contains(&format!("message {}", other + 1)),
            "{message}"
        );
    }

    /// Re-review N2, W2: when walk 2 cannot read the chosen copy, the next copy is written.
    #[test]
    fn a_chosen_copy_unread_in_walk_two_hands_over() {
        let chosen = chosen_copy();
        let (report, all) = walks(Some(Box::new(move |walk, index| {
            walk == 2 && index == chosen
        })));
        let next = if chosen == 0 {
            "Copy two."
        } else {
            "Copy one."
        };
        assert!(all.contains(next), "{all}");
        assert!(all.contains("Another mail."), "{all}");
        assert_eq!(report.completeness, Completeness::Partial);
        let message = report.message.unwrap_or_default();
        assert!(message.contains("a test makes it fail"), "{message}");
        assert!(
            !message.contains("from the copy with the smallest hash\""),
            "{message}"
        );
    }

    /// Review finding 5, M8: a picture in a table cell of a merged part gets the prefix too.
    #[test]
    fn table_cell_media_get_the_tag() {
        let mut cell = rezzer_model::Cell::new(Vec::new());
        cell.media.push(rezzer_model::CellMedia {
            asset: "pic".to_string(),
            alt: None,
            place: None,
        });
        let mut blocks = vec![Block::Table {
            caption: None,
            header_rows: 0,
            role: None,
            rows: vec![vec![cell]],
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        }];
        rename_media(&mut blocks, "att2-");
        let Block::Table { rows, .. } = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(rows[0][0].media[0].asset, "att2-pic");
    }
}
