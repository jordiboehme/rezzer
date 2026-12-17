// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A mail and its attachments as documents of their own: one mail into `mail/<key>.md`, each
//! of its plain attachments into `attachment/<key>.md`, under an output root.
//!
//! The documents are named by their keys alone, so a mail read from an `.eml`, from an mbox or
//! from a store lands on the same file, and an attachment sent under two names, or in two
//! mails, is one document that lists every name. Neither carries the facts of the file it was
//! read from (path, file times, download address, file tags): they change without a change in
//! the mail. An attachment's `resource` is `attachment:<sha256>`.
//!
//! A part holds parts of its own, each a document of its own, linked from the document that
//! holds it with `has_attachment`: a forwarded mail (`mail/<key>`), and an attachment that is
//! a mail by its bytes (an `.eml` sent as `application/octet-stream`) is routed the same way;
//! a PDF's embedded files and a ZIP archive's members (`attachment/<key>`, or `mail/<key>`
//! for one that is a mail). Nothing deeper than `Limits::max_container_depth` is derived: the
//! document that holds it says so in a Warning.
//!
//! The engine (folder runs) and `convert_file` both drive these functions; the refusal of an
//! output folder named `mail` or `attachment` is worded here once.

#![forbid(unsafe_code)]

mod file;

pub use file::{
    AttachmentFiles, Caller, EMLX_TAIL_NOTE, FileReport, ForwardFiles, MailError, MailWritten,
    convert_file, forward_prefix, is_mail_file, read_inline, read_inline_for, write_mail,
};

use std::ffi::OsStr;
use std::io::{Cursor, Read};
use std::sync::{Mutex, PoisonError};

use mailstore::attachment_key;
use mailstore::{MboxCaps, MboxEvent, Splitter, parse_emlx, unquote};
use rezzer_limits::Budget;
use rezzer_model::{
    AttachmentFacts, Block, Cell, Completeness, DocLink, Document, FormatId, Inline, Loss,
    LossReason, MailFacts, MailRef, ReadOptions, ReadOutcome, Severity, Source, SourceInfo,
    source_info,
};
use rezzer_pipeline::{
    EntryKind, Folder, Pipeline, Place, Request, RunResult, folder_stem, main_name, parts_folder,
};
use rezzer_read_mail::{
    DerivedKind, DerivedPart, MessageContext, MessageKey, PartialFiles, SourceFormat, forward_ref,
    message_key, read_message,
};
use sha2::{Digest, Sha256};
use zipguard::{Caps, EntryInfo, Listed, SeekArchive, ZipError, listable_members};

/// The mail layout's folder names and the refusal of an output folder named like them live in
/// the pipeline, so a build without mail (a folder run of other files) refuses the same names
/// with the same words.
pub use rezzer_pipeline::{ATTACHMENT_DIR, MAIL_DIR, REFUSED_OUTPUT_NAMES, refused_output_message};

/// Where a mail and its derived parts are written: `root` holds `mail/` and `attachment/`;
/// a temporary file is made in `tmp` when given, else in the folder it writes.
/// `include_hidden` reads the hidden members of a ZIP attachment (a path part that starts
/// with a dot), as a folder run with hidden files on reads them; else each is an Info loss.
pub struct MailOut<'a> {
    pub root: &'a Folder,
    pub tmp: Option<&'a Folder>,
    pub include_hidden: bool,
}

/// The bytes of a derived part: in memory, or written by the caller to the file `name` in
/// `folder` (a run spills them there once).
#[derive(Debug)]
pub enum DerivedBytes {
    Memory(Vec<u8>),
    Spilled { folder: Folder, name: String },
}

/// A part of a mail that is read as a document of its own ([`read_derived`]).
#[derive(Debug)]
pub struct Derived {
    pub kind: DerivedKind,
    /// The name of its document: `attachment/<key>` or, for a forward, `mail/<key>`.
    pub key: String,
    /// The file name the part gives, decoded.
    pub name: Option<String>,
    /// Further names the same bytes came under in the part that holds them (two members of
    /// a ZIP with the same bytes are one part), in the order met. [`read_derived`] adds them
    /// to `attachment_names`.
    pub more_names: Vec<String>,
    /// The media type, lowercase, without parameters.
    pub mime: String,
    /// For a forward, the format its bytes are read in (`Eml` or `Emlx`); `None` for an
    /// attachment.
    pub mail_format: Option<SourceFormat>,
    /// The SHA-256 of the bytes, lowercase hex.
    pub sha256: String,
    pub size: u64,
    pub bytes: DerivedBytes,
    /// How deep the part's document lies: the depth of the mail it came in plus 1. For a
    /// forward it is the `depth` of its own [`MessageContext`]; for an attachment it is the
    /// nesting a container read from it starts at.
    pub depth: u32,
    /// For a forward (`message/rfc822`) the IMAP-style id of its part in the mail that holds
    /// it (`2`, `1.3`): the parts of a forward in a partial `.emlx` are kept outside the file
    /// under the ids of the outer mail, this id and a dot before their own. `None` for every
    /// other part (an attachment, and a mail found in an attachment's bytes, whose parts have
    /// no ids in the outer mail).
    pub part: Option<String>,
    /// The keys of the mails the part lies in, outermost first, the mail that holds it (or
    /// that holds the attachment it came from) last. A mail found here with one of these keys
    /// is not derived: its document would replace the document of a mail around it.
    pub chain: Vec<String>,
}

/// What [`read_mail`] gives: the run's result, the mail facts of the document and the parts
/// to read as documents of their own.
#[derive(Debug)]
pub struct MailDone {
    pub result: RunResult,
    pub facts: Option<MailFacts>,
    pub derived: Vec<Derived>,
}

/// What [`read_derived`] gives: the run's result and the parts found in the part that are
/// read as documents of their own (none for a plain attachment).
#[derive(Debug)]
pub struct DerivedDone {
    pub result: RunResult,
    pub derived: Vec<Derived>,
}

/// Reads one mail (`bytes`, named `name`: the detection hint, and for an `.emlx` how it is
/// framed) with the facts `ctx` gives, and writes it to `<out.root>/mail/<key>.md` when `out`
/// is given, else returns the pages inline. The key is known before the read ([`message_key`]):
/// the file at `mail/<key>.md` is this mail whatever source wrote it, so it is replaced, not
/// refused, when another source of the same mail wrote it.
///
/// The document depends on the message only, not on the file it came in: its source name is
/// the key (the title falls back to it, and the split counts it), and its source hash and size
/// are those of the message bytes (for an `.emlx` without the count line and the property list).
///
/// Bytes that hold no message have no key: they are read inline (the result says why the
/// mail could not be read) and nothing is written. A read whose key is not the key made before
/// it is a bug: it fails with an Internal loss, nothing is written and no part is derived.
pub fn read_mail(
    p: &Pipeline,
    name: &str,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
    out: Option<&MailOut<'_>>,
) -> MailDone {
    read_mail_in(p, name, bytes, ctx, req, out, &[])
}

/// [`read_mail`] for a mail that lies in the mails `chain` (their keys, outermost first; empty
/// for a mail of its own). A forward or an attached mail whose key is the mail's own or one of
/// `chain` is not derived: a Warning names it. The parts it derives carry `chain` with the
/// mail's own key added ([`Derived::chain`]).
pub fn read_mail_in(
    p: &Pipeline,
    name: &str,
    bytes: Vec<u8>,
    ctx: &MessageContext<'_>,
    req: &Request,
    out: Option<&MailOut<'_>>,
    chain: &[String],
) -> MailDone {
    // Opened first: the size limit is checked before the bytes are parsed for the key.
    let opened = match p.open_bytes(name, bytes, None) {
        Ok(opened) => opened,
        Err(e) => return mail_failed(e.to_string(), None),
    };
    // The key is made outside the read, inside the pipeline's guard: a panic gives no key,
    // and the read (in the guard too) says what went wrong.
    let src = opened.source();
    let key: Option<MessageKey> =
        rezzer_pipeline::contained(|| message_key(src.bytes(), &src.name, ctx.source_format))
            .ok()
            .flatten();
    let expected = key.as_ref().map(|k| k.key.as_str());
    let found: Mutex<Vec<Derived>> = Mutex::new(Vec::new());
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
        let above = chain_with(chain, expected);
        let derived = route_parts(p, ctx.depth, max, &above, outcome, parts);
        *found.lock().unwrap_or_else(PoisonError::into_inner) = derived;
        read.outcome
    };
    // Nothing is written when the read's key is not the key the file is named by.
    let check = |document: &Document| -> Result<(), String> {
        let got = document.facets.mail.as_ref().map(|m| m.key.as_str());
        key_mismatch(expected, got).map_or(Ok(()), Err)
    };
    let mut result = match (out, &key) {
        (Some(out), Some(key)) => match out.root.sub(MAIL_DIR, true) {
            Ok(folder) => {
                let place = place(&folder, &key.key);
                p.run_into_checked(opened, req, &folder, out.tmp, place, &read, &check)
            }
            Err(e) => {
                let message = format!(
                    "cannot open {}: {e}",
                    out.root.path().join(MAIL_DIR).display()
                );
                return mail_failed(message.clone(), Some(message));
            }
        },
        _ => p.run_with(opened, req, &read),
    };
    let facts = result.document.as_ref().and_then(|d| d.facets.mail.clone());
    let mismatch = key_mismatch(expected, facts.as_ref().map(|m| m.key.as_str()));
    if let Some(what) = &mismatch {
        result.completeness = Completeness::Failed;
        result.message.get_or_insert_with(|| what.clone());
    } else if out.is_some() && key.is_none() && result.message.is_none() {
        result.message = Some("the mail has no key, so it was not written".to_string());
    }
    let derived = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    MailDone {
        result,
        facts,
        derived,
    }
}

/// Why the key `got` that a read gives is not the key `expected` made before it, or `None`
/// when they agree. A read without a key (it failed) agrees with any expected key: its failed
/// document is written at the expected key and says why. A key the read finds where none was
/// made before it is a mismatch too.
fn key_mismatch(expected: Option<&str>, got: Option<&str>) -> Option<String> {
    match (expected, got) {
        (Some(expected), Some(got)) if expected != got => Some(format!(
            "the mail's key {got} is not the key {expected} made before the read: a fault in \
             Rezzer, so the mail is not written"
        )),
        (None, Some(got)) => Some(format!(
            "the mail's key {got} could not be made before the read: a fault in Rezzer, so \
             the mail is not written"
        )),
        _ => None,
    }
}

/// `chain` with the mail key `own` added at its end, when there is one.
fn chain_with(chain: &[String], own: Option<&str>) -> Vec<String> {
    let mut above = chain.to_vec();
    above.extend(own.map(str::to_string));
    above
}

/// The source of a mail document as the message alone gives it: named by its key, with the
/// hash and size of the message bytes (not of the file around them).
fn message_source(source: &mut SourceInfo, key: &MessageKey) {
    source.name = key.key.clone();
    source.sha256 = key.sha256.clone();
    source.size = key.size;
}

/// Reads the derived part `d` and writes it to `<out.root>/attachment/<key>.md`. `names` are
/// all names the part came under in the run; with `d.name` and `d.more_names` they are sorted
/// and deduplicated into `attachment_names`. The first of them names the source (the detection
/// hint and the title), so the bytes do not depend on which mail gave `d`; without any name the
/// key does.
///
/// Every attachment is read with the registry's reader for its format, a ZIP archive into a
/// list of its members. The parts it holds come back in [`DerivedDone::derived`], linked from
/// its document with `has_attachment`: a PDF's embedded files (the assets `attachment-<n>`,
/// which leave the PDF's assets) and a ZIP's members, each a mail (`mail/<key>`) when its
/// bytes are a mail, else an attachment. A ZIP member the archive's rules refuse (encrypted,
/// an unsafe name, a link, over a limit) is a loss in the ZIP's document. A part `d.depth + 1`
/// deep past `Limits::max_container_depth` is not derived: a Warning says so. A reader that
/// finds parts this function cannot write (a mail read as an attachment past the depth limit)
/// loses its links to them, and a Warning says they are not read.
///
/// A forward (`DerivedKind::Forward`) is read as a mail of its own ([`read_mail_in`] at
/// `d.depth`, in `d.mail_format`, in the mails `d.chain`) into `<out.root>/mail/<key>.md`; its
/// own parts come back.
///
/// A part that is not read (it is over a limit, it lies past the depth limit, its key is not the
/// key the read gives, its bytes are not the part's) still leaves a target for the link to it:
/// a failed document at its key that names the reason, unless a document is there already
/// (that one is kept). The result is failed and says why. A part read from the run's spill file
/// that fails (gone, unreadable, other bytes) is a fault of the run: no document is written,
/// and the result's `write_error` says so (see [`spill_fault`]).
pub fn read_derived(
    p: &Pipeline,
    d: Derived,
    names: &[String],
    req: &Request,
    out: &MailOut<'_>,
) -> DerivedDone {
    read_derived_in(p, d, names, req, out, None)
}

/// [`read_derived`] with the partial files of the mail that holds `d`: a forward in a partial
/// `.emlx` reads the bodies its parts keep outside the file through `partial`, which takes the
/// forward's own part ids (see [`Derived::part`]). `None` for every other part.
pub fn read_derived_in(
    p: &Pipeline,
    d: Derived,
    names: &[String],
    req: &Request,
    out: &MailOut<'_>,
    partial: Option<&(dyn PartialFiles + Sync)>,
) -> DerivedDone {
    let mut all: Vec<String> = names
        .iter()
        .chain(d.name.as_ref())
        .chain(d.more_names.iter())
        .cloned()
        .collect();
    all.sort();
    all.dedup();
    let stub = Stub {
        kind: d.kind,
        key: d.key.clone(),
        sha256: d.sha256.clone(),
        size: d.size,
        names: all.clone(),
    };
    let unread = match derived_read(p, d, all, req, out, partial) {
        Ok(done) => {
            let r = &done.result;
            let unwritten = r.main_file.is_none()
                && r.written.is_empty()
                && r.write_error.is_none()
                && !r.held
                && r.completeness == Completeness::Failed;
            if !unwritten {
                return done;
            }
            let why = r
                .document
                .as_ref()
                .and_then(|doc| doc.losses.iter().find(|l| l.severity == Severity::Error))
                .map_or(LossReason::Internal, |l| l.why);
            let message = r
                .message
                .clone()
                .unwrap_or_else(|| "the part could not be read".to_string());
            Unread { message, why }
        }
        Err(unread) => unread,
    };
    DerivedDone {
        result: write_stub(p, &stub, &unread, req, out),
        derived: Vec::new(),
    }
}

/// Why a derived part was not read before its run: the message and the reason of the loss its
/// failed document names.
struct Unread {
    message: String,
    why: LossReason,
}

/// What the failed document of a derived part that was not read is made of.
struct Stub {
    kind: DerivedKind,
    key: String,
    sha256: String,
    size: u64,
    names: Vec<String>,
}

/// Writes the failed document of the part `stub` at its key (`mail/<key>.md` or
/// `attachment/<key>.md`), so the link to it has a target: no body, one Error loss that names
/// why it was not read. Only into a free path: a document already at the key (this part read
/// by an earlier run, or another holder) is kept, and the result says so. The result is
/// failed with the reason as its message.
fn write_stub(
    p: &Pipeline,
    stub: &Stub,
    unread: &Unread,
    req: &Request,
    out: &MailOut<'_>,
) -> RunResult {
    let dir = match stub.kind {
        DerivedKind::Forward => MAIL_DIR,
        DerivedKind::Attachment => ATTACHMENT_DIR,
    };
    let folder = match out.root.sub(dir, true) {
        Ok(folder) => folder,
        Err(e) => {
            let message = format!("cannot open {}: {e}", out.root.path().join(dir).display());
            return failed(format!("{}; {message}", unread.message), Some(message));
        }
    };
    let file = format!("{}.md", stub.key);
    match folder.kind(OsStr::new(&file)) {
        Ok(None) => {}
        Ok(Some(_)) => {
            return failed(
                format!(
                    "{}; {dir}/{file} is there already and is kept",
                    unread.message
                ),
                None,
            );
        }
        Err(e) => {
            let message = format!(
                "cannot look at {}: {e}",
                folder.path().join(&file).display()
            );
            return failed(format!("{}; {message}", unread.message), Some(message));
        }
    }
    let opened = match p.open_bytes(&stub.key, Vec::new(), None) {
        Ok(opened) => opened,
        Err(e) => return failed(format!("{}; {e}", unread.message), None),
    };
    let read = |src: &Source, _: &ReadOptions, _: &Budget| -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        clear_file_facts(&mut document.source);
        document.source.name = stub.key.clone();
        document.source.sha256 = stub.sha256.clone();
        document.source.size = stub.size;
        if stub.kind == DerivedKind::Attachment {
            document.source.path = Some(format!("attachment:{}", stub.sha256));
            document.facets.attachment = Some(AttachmentFacts {
                sha256: stub.sha256.clone(),
                names: stub.names.clone(),
            });
        }
        document.losses.push(Loss {
            location: "document".to_string(),
            what: unread.message.clone(),
            why: unread.why,
            severity: Severity::Error,
        });
        ReadOutcome {
            document,
            completeness: Completeness::Failed,
            blobs: Vec::new(),
            targets: Vec::new(),
        }
    };
    let place = Place {
        main_name: stub.key.clone(),
        owned: Vec::new(),
    };
    let mut result = p.run_into_with(opened, req, &folder, out.tmp, place, &read);
    result.completeness = Completeness::Failed;
    result.message = Some(match result.message.take() {
        Some(more) if more != unread.message => format!("{}; {more}", unread.message),
        _ => unread.message.clone(),
    });
    result
}

/// The read of [`read_derived_in`] with the names `all`; `Err` for a part not read before its
/// run.
fn derived_read(
    p: &Pipeline,
    d: Derived,
    all: Vec<String>,
    req: &Request,
    out: &MailOut<'_>,
    partial: Option<&(dyn PartialFiles + Sync)>,
) -> Result<DerivedDone, Unread> {
    let max_file = p.config().limits.max_file_bytes;
    let shown = all.first().cloned().unwrap_or_else(|| d.key.clone());
    let from_spill = matches!(d.bytes, DerivedBytes::Spilled { .. });
    // A part over the file limit by its own recorded size is a fact of the part: a fresh run
    // meets it too. Its spill file is not read.
    if from_spill && d.size > max_file {
        let what = match d.kind {
            DerivedKind::Forward => "the forwarded mail",
            _ => "attachment",
        };
        return Err(Unread {
            message: format!(
                "{what} {} of {} bytes is larger than the file limit of {max_file} bytes: not \
                 read",
                d.key, d.size
            ),
            why: LossReason::Limit,
        });
    }
    let bytes = match d.bytes {
        DerivedBytes::Memory(bytes) => bytes,
        // A spill file over the limit for a part within it grew since the run wrote it: a fault
        // of the run, as a spill file that is gone or cannot be read.
        DerivedBytes::Spilled { folder, name } => match spilled(&folder, &name, max_file) {
            Ok(bytes) => bytes,
            Err(message) => return Ok(spill_fault(message)),
        },
    };
    if d.kind == DerivedKind::Forward {
        let format = d.mail_format.unwrap_or(SourceFormat::Eml);
        let at = ForwardAt {
            key: &d.key,
            sha256: &d.sha256,
            depth: d.depth,
            format,
            chain: &d.chain,
            partial,
            from_spill,
        };
        return read_forward(p, at, bytes, req, out);
    }
    let over = bytes.len() as u64 > max_file;
    let opened = match p.open_bytes(&shown, bytes, Some(&d.mime)) {
        Ok(opened) => opened,
        Err(e) => {
            let why = if over {
                LossReason::Limit
            } else {
                LossReason::Damaged
            };
            return Err(Unread {
                message: e.to_string(),
                why,
            });
        }
    };
    // The key names these bytes: other bytes (a spill file that changed) would put a wrong
    // document at this key.
    if opened.source().sha256 != d.sha256 {
        if from_spill {
            return Ok(spill_fault(format!(
                "the spill file of attachment {} does not hold its bytes",
                d.key
            )));
        }
        return Err(Unread {
            message: format!(
                "the bytes of attachment {} changed since its mail was read: not read",
                d.key
            ),
            why: LossReason::Damaged,
        });
    }
    let folder = match out.root.sub(ATTACHMENT_DIR, true) {
        Ok(folder) => folder,
        Err(e) => {
            let message = format!(
                "cannot open {}: {e}",
                out.root.path().join(ATTACHMENT_DIR).display()
            );
            return Ok(DerivedDone {
                result: failed(message.clone(), Some(message)),
                derived: Vec::new(),
            });
        }
    };
    let facet = AttachmentFacts {
        sha256: d.sha256.clone(),
        names: all,
    };
    let include_hidden = out.include_hidden;
    let found: Mutex<Vec<Derived>> = Mutex::new(Vec::new());
    let read = |src: &Source, opts: &ReadOptions, budget: &Budget| -> ReadOutcome {
        let mut parts = Vec::new();
        let mut outcome = if src.format == FormatId::Zip {
            let at = ZipAt {
                depth: d.depth,
                include_hidden,
            };
            zip_members(p, src, at, &d.chain, budget, &mut parts)
        } else {
            // A mail read as an attachment (past the depth limit) links none of its parts:
            // the registry's mail reader writes no documents for them
            // (`rezzer_read_mail::unlink_unwritten_parts`). Here the depth limit is why.
            let mut outcome = p.read_registered(src, opts, budget);
            for loss in &mut outcome.document.losses {
                if let Some(parts) = loss.what.strip_suffix(rezzer_read_mail::UNWRITTEN_PARTS) {
                    loss.what = format!(
                        "{parts}this file is read as an attachment, which writes no documents \
                         for its parts"
                    );
                    loss.why = LossReason::Limit;
                }
            }
            outcome
        };
        embedded_files(p, &mut outcome, d.depth, &d.chain, budget, &mut parts);
        let document = &mut outcome.document;
        clear_file_facts(&mut document.source);
        document.source.path = Some(format!("attachment:{}", d.sha256));
        // A mail read as an attachment (one past the depth limit) keeps the attachment's
        // resource, not its own (`mid:...`), and no id, key or thread: only the mail's own
        // document (`mail/<key>`) carries its identity, so one mail never has two documents
        // with one id.
        if let Some(mail) = &mut document.facets.mail {
            mail.resource = None;
            mail.id = None;
            mail.key.clear();
            mail.thread.clear();
            mail.id_from = None;
        }
        document.facets.attachment = Some(facet.clone());
        *found.lock().unwrap_or_else(PoisonError::into_inner) = parts;
        outcome
    };
    let place = place(&folder, &d.key);
    let result = p.run_into_with(opened, req, &folder, out.tmp, place, &read);
    Ok(DerivedDone {
        result,
        derived: found.into_inner().unwrap_or_else(PoisonError::into_inner),
    })
}

/// The relation every link to a part of a document has, as the mail reader writes it.
const HAS_ATTACHMENT: &str = "has_attachment";

/// A forward to read ([`read_forward`]): its key and the SHA-256 of its bytes, how deep it
/// lies, the format its bytes are read in, the keys of the mails it lies in and the partial
/// files of the `.emlx` it came in, by its own part ids.
struct ForwardAt<'a> {
    key: &'a str,
    sha256: &'a str,
    depth: u32,
    format: SourceFormat,
    chain: &'a [String],
    partial: Option<&'a (dyn PartialFiles + Sync)>,
    /// The bytes came from the run's spill file (see [`spill_fault`]).
    from_spill: bool,
}

/// Reads the forward `at.key` (`bytes`) as a mail `at.depth` levels deep into
/// `<out.root>/mail/<key>.md`. The holding document links `mail/<key>`, so bytes that are not
/// the part's any more, bytes over the file limit, a key the read would not give, a key of a
/// mail it lies in and a depth past `Limits::max_container_depth` (no holder derives one) are
/// not read: `Err` says why.
fn read_forward(
    p: &Pipeline,
    at: ForwardAt<'_>,
    bytes: Vec<u8>,
    req: &Request,
    out: &MailOut<'_>,
) -> Result<DerivedDone, Unread> {
    let key = at.key;
    let depth = at.depth;
    let limits = &p.config().limits;
    let max = limits.max_container_depth;
    let unread = |message: String, why: LossReason| Err(Unread { message, why });
    if depth > max {
        return unread(
            format!(
                "the forwarded mail {key} lies {depth} levels deep, past the limit of {max}: \
                 not read"
            ),
            LossReason::Limit,
        );
    }
    if at.chain.iter().any(|k| k == key) {
        return unread(
            format!(
                "the forwarded mail {key} has the key of a mail it lies in: not read, it would \
                 replace that mail's document"
            ),
            LossReason::Damaged,
        );
    }
    if bytes.len() as u64 > limits.max_file_bytes {
        return unread(
            format!(
                "the forwarded mail {key} of {} bytes is larger than the file limit of {} \
                 bytes: not read",
                bytes.len(),
                limits.max_file_bytes
            ),
            LossReason::Limit,
        );
    }
    if sha256_hex(&bytes) != at.sha256 {
        if at.from_spill {
            return Ok(spill_fault(format!(
                "the spill file of the forwarded mail {key} does not hold its bytes"
            )));
        }
        return unread(
            format!(
                "the bytes of the forwarded mail {key} changed since its mail was read: not read"
            ),
            LossReason::Damaged,
        );
    }
    // The name is only the detection hint and the frame of an `.emlx`: a mail document never
    // shows it.
    let name = format!("{key}.{}", at.format.name());
    let made = message_key(&bytes, &name, at.format).map(|k| k.key);
    if made.as_deref() != Some(key) {
        return unread(
            format!(
                "the forwarded mail {key} gives the key {} when read on its own: a fault in \
                 Rezzer, so it is not read",
                made.as_deref().unwrap_or("none")
            ),
            LossReason::Internal,
        );
    }
    let reads = reads_for(p);
    let mut ctx = MessageContext::alone(at.format);
    ctx.reads = &reads;
    ctx.depth = depth;
    ctx.partial = at.partial;
    let mail = read_mail_in(p, &name, bytes, &ctx, req, Some(out), at.chain);
    Ok(DerivedDone {
        result: mail.result,
        derived: mail.derived,
    })
}

/// A mail found where a file was expected ([`as_mail`]).
struct Routed {
    /// The format its bytes are read in.
    format: SourceFormat,
    /// The message, when it is not the part's bytes (an mbox of one message without its
    /// `From ` line).
    message: Option<Vec<u8>>,
    /// Its Message-ID and key.
    mail_ref: MailRef,
}

/// The most header bytes the mbox splitter keeps of a message: the header cap of the MIME
/// reader (`mimeparts::Caps::default().max_header_bytes`, 256 KiB), as `MboxCaps` asks. Only
/// the head of the one message is kept; its bytes are read again from the span.
const MBOX_HEAD_BYTES: usize = 256 * 1024;

/// The mail a part found where a file was expected holds: `Some` when the pipeline's detector
/// (by content, the name as a hint) calls its bytes `eml` or `emlx`, or `mbox` with exactly
/// one message, and the message has a mail header. An mbox of more than one message stays a
/// file. Bytes over the file limit are not looked at.
fn as_mail(p: &Pipeline, name: &str, bytes: &[u8]) -> Option<Routed> {
    let max = p.config().limits.max_file_bytes;
    if bytes.len() as u64 > max {
        return None;
    }
    match p.detect_bytes(name, bytes).0 {
        FormatId::Eml => Some(Routed {
            format: SourceFormat::Eml,
            message: None,
            mail_ref: forward_ref(bytes)?,
        }),
        FormatId::Emlx => {
            let name = if name.is_empty() { "part.emlx" } else { name };
            let key = message_key(bytes, name, SourceFormat::Emlx)?;
            let id = parse_emlx(bytes, name)
                .ok()
                .and_then(|e| bytes.get(e.message))
                .and_then(forward_ref)
                .map(|r| r.id)
                .unwrap_or_default();
            Some(Routed {
                format: SourceFormat::Emlx,
                message: None,
                mail_ref: MailRef { id, key: key.key },
            })
        }
        FormatId::Mbox => {
            let message = one_mbox_message(bytes, max)?;
            let mail_ref = forward_ref(&message)?;
            Some(Routed {
                format: SourceFormat::Eml,
                message: Some(message),
                mail_ref,
            })
        }
        _ => None,
    }
}

/// The message of an mbox that holds exactly one (unquoted, without its `From ` line), or
/// `None`: no message, more than one, one over `max` bytes, bytes before the first separator,
/// or a line that may be a separator (messages may be merged).
fn one_mbox_message(bytes: &[u8], max: u64) -> Option<Vec<u8>> {
    let caps = MboxCaps {
        max_message_bytes: max,
        max_head_bytes: MBOX_HEAD_BYTES,
    };
    let mut one = None;
    for event in Splitter::new(Cursor::new(bytes), caps) {
        match event.ok()? {
            MboxEvent::Message(entry) if one.is_none() => one = Some(entry),
            // A `From ` line without a date is text of the message.
            MboxEvent::UndatedFrom { .. } => {}
            _ => return None,
        }
    }
    let entry = one?;
    let start = usize::try_from(entry.offset).ok()?;
    // The empty line before the end of the file is not the message's.
    let end = start.checked_add(usize::try_from(entry.len - entry.tail).ok()?)?;
    let span = bytes.get(start..end)?;
    let body = span.iter().position(|b| *b == b'\n')? + 1;
    let message = unquote(&span[body..]);
    (sha256_hex(&message) == entry.sha256).then_some(message)
}

/// How a part of a mail is named in a loss: its part id and its file name.
fn part_shown(part: &DerivedPart) -> String {
    match &part.name {
        Some(name) => format!("part {} ({})", part.part, name.escape_debug()),
        None => format!("part {}", part.part),
    }
}

/// The parts the mail reader found in a mail `depth` deep whose key is `holder`, as derived
/// parts. An attachment whose bytes are a mail ([`as_mail`]) is routed like a forward (carry 1
/// of Task 13-1): a `Forward` keyed by its mail key, the link `has_attachment
/// [[attachment/<k>]]` becomes `[[mail/<key>]]`, the mail facts list it under `forwards`, not
/// `attachments`. Past `max` (the depth limit, as the reader applies it to forwards) it stays
/// an attachment, read as a plain attachment document without its own parts, and a Warning
/// says so. An attached mail with the key of a mail in `above` (the holder's own or one it
/// lies in) stays a plain attachment, as past the depth limit, with a Warning: as a mail its
/// document would replace that mail's. A forward (`message/rfc822`) with such a key is not
/// derived: its link goes and a Warning names it.
fn route_parts(
    p: &Pipeline,
    depth: u32,
    max: u32,
    above: &[String],
    outcome: &mut ReadOutcome,
    parts: Vec<DerivedPart>,
) -> Vec<Derived> {
    let child = depth.saturating_add(1);
    let mut kept: Vec<Derived> = Vec::with_capacity(parts.len());
    for part in parts {
        let routed = match part.kind {
            DerivedKind::Attachment => as_mail(p, part.name.as_deref().unwrap_or(""), &part.bytes),
            DerivedKind::Forward => None,
        };
        let plain = part.kind == DerivedKind::Attachment && routed.is_none();
        let key = routed
            .as_ref()
            .map_or(part.key.as_str(), |r| r.mail_ref.key.as_str());
        let document = &mut outcome.document;
        if !plain && above.iter().any(|k| k == key) {
            let whose = if above.last().map(String::as_str) == Some(key) {
                "this mail's own key"
            } else {
                "the key of a mail this mail lies in,"
            };
            let replaced = if above.last().map(String::as_str) == Some(key) {
                "this mail's"
            } else {
                "that mail's"
            };
            if part.kind == DerivedKind::Attachment {
                // An attached mail stays what it is in the holder: a plain attachment, under
                // its link and its entry in the facts.
                document.losses.push(Loss {
                    location: format!("part/{}", part.part),
                    what: format!(
                        "{} holds a mail with {whose} {key}: kept as a plain attachment, not \
                         written as a mail of its own, its document would replace {replaced}",
                        part_shown(&part)
                    ),
                    why: LossReason::Damaged,
                    severity: Severity::Warning,
                });
                partial(&mut outcome.completeness);
                push_part(&mut kept, derived_of(part, None, None, child, above));
                continue;
            }
            let old = match part.kind {
                DerivedKind::Attachment => format!("attachment/{}", part.key),
                DerivedKind::Forward => format!("mail/{}", part.key),
            };
            document
                .facets
                .links
                .retain(|l| !(l.kind == HAS_ATTACHMENT && l.target == old));
            if let Some(mail) = &mut document.facets.mail {
                match part.kind {
                    DerivedKind::Attachment => mail.attachments.retain(|a| a.key != part.key),
                    DerivedKind::Forward => mail.forwards.retain(|f| f.key != part.key),
                }
            }
            document.losses.push(Loss {
                location: format!("part/{}", part.part),
                what: format!(
                    "{} holds a mail with {whose} {key}: not read, it would replace {replaced} \
                     document",
                    part_shown(&part)
                ),
                why: LossReason::Damaged,
                severity: Severity::Warning,
            });
            partial(&mut outcome.completeness);
            continue;
        }
        let Some(routed) = routed else {
            push_part(&mut kept, derived_of(part, None, None, child, above));
            continue;
        };
        if depth >= max {
            document.losses.push(Loss {
                location: format!("part/{}", part.part),
                what: format!(
                    "{} is a mail attached {child} levels deep, past the limit of {max}: \
                     written as an attachment, its own parts are not read",
                    part_shown(&part)
                ),
                why: LossReason::Limit,
                severity: Severity::Warning,
            });
            partial(&mut outcome.completeness);
            push_part(&mut kept, derived_of(part, None, None, child, above));
            continue;
        }
        let old = format!("attachment/{}", part.key);
        let target = format!("mail/{}", routed.mail_ref.key);
        for link in &mut document.facets.links {
            if link.kind == HAS_ATTACHMENT && link.target == old {
                link.target = target.clone();
            }
        }
        dedup_links(&mut document.facets.links);
        if let Some(mail) = &mut document.facets.mail {
            mail.attachments.retain(|a| a.key != part.key);
            if !mail.forwards.iter().any(|f| f.key == routed.mail_ref.key) {
                mail.forwards.push(routed.mail_ref.clone());
            }
        }
        push_part(
            &mut kept,
            derived_of(part, Some(routed), None, child, above),
        );
    }
    kept
}

/// The derived part of the reader's `part`, `depth` deep: a forward in its format, or a mail
/// `routed` from an attachment (in its format, with its message bytes), else an attachment.
/// `more_names` start empty unless given. `chain` is [`Derived::chain`]; a forward of the
/// reader keeps its part id ([`Derived::part`]).
fn derived_of(
    part: DerivedPart,
    routed: Option<Routed>,
    more_names: Option<Vec<String>>,
    depth: u32,
    chain: &[String],
) -> Derived {
    let forward_part = (part.kind == DerivedKind::Forward && routed.is_none())
        .then(|| part.part.clone())
        .filter(|id| !id.is_empty());
    let (kind, key, mail_format, bytes, sha256) = match routed {
        Some(Routed {
            format,
            message,
            mail_ref,
        }) => {
            let (bytes, sha256) = match message {
                Some(message) => {
                    let sha256 = sha256_hex(&message);
                    (message, sha256)
                }
                None => (part.bytes, part.sha256),
            };
            (
                DerivedKind::Forward,
                mail_ref.key,
                Some(format),
                bytes,
                sha256,
            )
        }
        None => {
            let format = (part.kind == DerivedKind::Forward).then_some(SourceFormat::Eml);
            (part.kind, part.key, format, part.bytes, part.sha256)
        }
    };
    Derived {
        kind,
        key,
        name: part.name,
        more_names: more_names.unwrap_or_default(),
        mime: part.mime,
        mail_format,
        sha256,
        size: bytes.len() as u64,
        bytes: DerivedBytes::Memory(bytes),
        depth,
        part: forward_part,
        chain: chain.to_vec(),
    }
}

/// Adds `part` to `parts`, or, when a part of the same kind and key is there (the same bytes
/// under two names), its names to that part's `more_names`.
fn push_part(parts: &mut Vec<Derived>, part: Derived) {
    match parts
        .iter_mut()
        .find(|d| d.kind == part.kind && d.key == part.key)
    {
        Some(first) => {
            for name in part.name.into_iter().chain(part.more_names) {
                if first.name.as_ref() != Some(&name) && !first.more_names.contains(&name) {
                    first.more_names.push(name);
                }
            }
        }
        None => parts.push(part),
    }
}

/// Keeps the first of each (kind, target) link.
fn dedup_links(links: &mut Vec<DocLink>) {
    let mut seen: Vec<(String, String)> = Vec::new();
    links.retain(|l| {
        let pair = (l.kind.clone(), l.target.clone());
        let new = !seen.contains(&pair);
        if new {
            seen.push(pair);
        }
        new
    });
}

/// Adds the link `has_attachment [[target]]` once.
fn link(document: &mut Document, target: &str) {
    let has = document
        .facets
        .links
        .iter()
        .any(|l| l.kind == HAS_ATTACHMENT && l.target == target);
    if !has {
        document.facets.links.push(DocLink {
            kind: HAS_ATTACHMENT.to_string(),
            target: target.to_string(),
        });
    }
}

/// A complete read with a loss that cuts it is partial.
fn partial(completeness: &mut Completeness) {
    if *completeness == Completeness::Complete {
        *completeness = Completeness::Partial;
    }
}

/// A part found inside the part being read, `depth` deep: a forward keyed by its mail key when
/// its bytes are a mail ([`as_mail`]), else an attachment keyed by its hash, as the mail
/// reader keys the parts of a mail (so the same bytes are one document at any depth). Gives
/// the part and the target its holder links. `chain` is [`Derived::chain`] of the part. A mail
/// with the key of a mail in `chain` stays a plain attachment (as a mail past the depth limit
/// does): its document as a mail would replace that mail's. Its key is the third value then,
/// for the holder's Warning ([`in_chain_loss`]).
fn found_part(
    p: &Pipeline,
    name: Option<String>,
    mime: String,
    bytes: Vec<u8>,
    depth: u32,
    chain: &[String],
) -> (Derived, String, Option<String>) {
    let mut routed = as_mail(p, name.as_deref().unwrap_or(""), &bytes);
    let refused = routed
        .as_ref()
        .map(|r| r.mail_ref.key.clone())
        .filter(|key| chain.contains(key));
    if refused.is_some() {
        routed = None;
    }
    let sha256 = sha256_hex(&bytes);
    let part = DerivedPart {
        kind: DerivedKind::Attachment,
        part: String::new(),
        name,
        mime,
        key: attachment_key(&sha256),
        sha256,
        bytes,
    };
    let part = derived_of(part, routed, None, depth, chain);
    let target = match part.kind {
        DerivedKind::Forward => format!("mail/{}", part.key),
        DerivedKind::Attachment => format!("attachment/{}", part.key),
    };
    (part, target, refused)
}

/// The Warning for the part `shown` that [`found_part`] keeps as a plain attachment.
fn in_chain_loss(location: String, shown: &str, key: &str) -> Loss {
    Loss {
        location,
        what: format!(
            "{shown} is a mail with the key {key} of a mail this file lies in: kept as a plain \
             attachment, not written as a mail of its own, its document would replace that \
             mail's"
        ),
        why: LossReason::Damaged,
        severity: Severity::Warning,
    }
}

/// Whether `id` is an embedded file's asset id by the model's convention: `attachment-<n>`,
/// `n` decimal digits (see `rezzer_model::Asset::id`).
fn is_file_id(id: &str) -> bool {
    id.strip_prefix("attachment-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Moves the embedded files of a document `depth` deep (assets `attachment-<n>` with their
/// bytes, no `shows`) out of its assets into `parts`, each linked with `has_attachment` and
/// named in the target of its `Embedded` entry. Past the depth limit they stay files of the
/// document and a Warning says they are not read as documents of their own. An embedded
/// mail with the key of a mail in `chain` (the mails the document lies in) is kept as a plain
/// attachment, not as a mail: a Warning names it.
fn embedded_files(
    p: &Pipeline,
    outcome: &mut ReadOutcome,
    depth: u32,
    chain: &[String],
    budget: &Budget,
    parts: &mut Vec<Derived>,
) {
    let ids: Vec<String> = outcome
        .document
        .assets
        .iter()
        .filter(|a| a.shows.is_none() && is_file_id(&a.id))
        .filter(|a| outcome.blobs.iter().any(|b| b.asset == a.id))
        .map(|a| a.id.clone())
        .collect();
    if ids.is_empty() {
        return;
    }
    let max = budget.limits().max_container_depth;
    let child = depth.saturating_add(1);
    if child > max {
        let n = ids.len();
        let files = if n == 1 {
            "1 embedded file lies".to_string()
        } else {
            format!("{n} embedded files lie")
        };
        outcome.document.losses.push(Loss {
            location: "embedded".to_string(),
            what: format!(
                "{files} {child} levels deep, past the limit of {max}: not read as documents \
                 of their own, kept as files of this document"
            ),
            why: LossReason::Limit,
            severity: Severity::Warning,
        });
        partial(&mut outcome.completeness);
        return;
    }
    for id in ids {
        let document = &mut outcome.document;
        let Some(at) = document.assets.iter().position(|a| a.id == id) else {
            continue;
        };
        let Some(blob_at) = outcome.blobs.iter().position(|b| b.asset == id) else {
            continue;
        };
        let asset = document.assets.remove(at);
        let bytes = outcome.blobs.remove(blob_at).bytes;
        let (part, target, refused) =
            found_part(p, asset.caption.clone(), asset.mime, bytes, child, chain);
        if let Some(key) = refused {
            let shown = match &asset.caption {
                Some(name) => format!("embedded file {name}"),
                None => format!("embedded file {id}"),
            };
            let loss = in_chain_loss("embedded".to_string(), &shown, &key);
            document.losses.push(loss);
            partial(&mut outcome.completeness);
        }
        link(document, &target);
        // The k-th attachment entry is asset `attachment-<k>` (as the renderer pairs them),
        // under the same name.
        let k: usize = id["attachment-".len()..].parse().unwrap_or(0);
        if let Some(entry) = document
            .facets
            .embedded
            .iter_mut()
            .filter(|e| e.kind == "attachment")
            .nth(k.saturating_sub(1))
            .filter(|e| k > 0 && Some(e.name.as_str()) == asset.caption.as_deref())
            && entry.target.is_none()
        {
            entry.target = Some(target);
        }
        push_part(parts, part);
    }
}

/// Model elements one row of a member list costs: the row, its two cells and the one inline
/// of each cell.
const MEMBER_ROW_ELEMENTS: u64 = 5;

/// Where a ZIP is read: how deep its document lies, and whether hidden members are read.
#[derive(Clone, Copy)]
struct ZipAt {
    depth: u32,
    include_hidden: bool,
}

/// The document of a ZIP archive `at.depth` deep: a table of its members (path, declared size)
/// and its members as parts one level deeper in `parts`, each linked with `has_attachment`.
///
/// Which members are unpacked is zipguard's rule ([`listable_members`], with the file limit
/// per member and, for all members together, the smaller of `max_nested_container_bytes` and
/// what is left of the read's unpacked budget: the members are held in memory until the
/// caller reads them). Each member is unpacked within the file limit, its declared size and
/// `max_ratio`, and counts against the unpacked budget. A refused member, one that fails to
/// unpack, every member after a time stop or a cancel, and a member that is a mail with the
/// key of a mail in `chain` (the mails the archive lies in; it is kept as a plain attachment)
/// are Warnings; a hidden member (a path part that starts with a dot) is an Info loss unless
/// `at.include_hidden`. Past the depth limit the members are listed, not read, and a Warning says so. An archive that
/// cannot be listed is a failed read.
fn zip_members(
    p: &Pipeline,
    src: &Source,
    at: ZipAt,
    chain: &[String],
    budget: &Budget,
    parts: &mut Vec<Derived>,
) -> ReadOutcome {
    let limits = budget.limits();
    let mut document = Document::new(source_info(src));
    let max_entries = usize::try_from(limits.max_container_entries).unwrap_or(usize::MAX);
    let mut archive = match SeekArchive::open(Cursor::new(src.bytes()), max_entries) {
        Ok(archive) => archive,
        Err(e) => {
            document.losses.push(Loss {
                location: "document".to_string(),
                what: format!("the ZIP archive cannot be listed: {e}"),
                why: zip_reason(&e),
                severity: Severity::Error,
            });
            return ReadOutcome {
                document,
                completeness: Completeness::Failed,
                blobs: Vec::new(),
                targets: Vec::new(),
            };
        }
    };
    let max_ratio = u64::from(limits.max_ratio);
    // The bytes the members held in memory may declare in all. The lister gets no total: it
    // would spend it on every entry, also on hidden members that are skipped and on the
    // members of a ZIP past the depth limit, which are only listed. The total is spent here,
    // in archive order, on the members that are really unpacked; once one passes it every
    // later one is cut too, as zipguard's total is.
    let held = limits
        .max_nested_container_bytes
        .min(budget.unpacked_left());
    let mut left = held;
    let mut over = false;
    let caps = Caps {
        max_entry_bytes: limits.max_file_bytes,
        max_ratio,
        remaining_total: u64::MAX,
    };
    // The verdicts as owned reasons, so the archive can be unpacked while they are walked.
    let verdicts: Vec<Option<String>> = listable_members(archive.entries(), &caps)
        .into_iter()
        .map(|listed| match listed {
            Listed::Member(_) => None,
            Listed::Refused { why, .. } => Some(why),
        })
        .collect();
    let child = at.depth.saturating_add(1);
    let deep = child > limits.max_container_depth;
    let mut rows: Vec<Vec<Cell>> = vec![member_row("Path", "Size")];
    let (mut unlisted, mut not_derived) = (0u64, 0u64);
    let mut stopped: Option<(String, u64)> = None;
    let mut losses: Vec<Loss> = Vec::new();
    let warning = |what: String, why: LossReason, location: String| Loss {
        location,
        what,
        why,
        severity: Severity::Warning,
    };
    for (index, verdict) in verdicts.into_iter().enumerate() {
        let entry = archive.entries()[index].clone();
        if entry.is_dir && verdict.is_none() {
            continue;
        }
        if let Some((_, left)) = &mut stopped {
            *left += 1;
            continue;
        }
        let path = entry
            .parts
            .as_ref()
            .map_or_else(|_| entry.name.clone(), |parts| parts.join("/"));
        let shown = if entry.name_cp437 {
            format!("{path} (name read as CP437)")
        } else {
            path.clone()
        };
        let location = format!("member {}", path.escape_debug());
        if let Some(why) = verdict {
            losses.push(warning(
                format!("member {} is not read: {why}", entry.name.escape_debug()),
                refused_reason(&entry),
                location,
            ));
            continue;
        }
        let hidden = entry
            .parts
            .as_ref()
            .is_ok_and(|parts| parts.iter().any(|p| p.starts_with('.')));
        if hidden && !at.include_hidden {
            losses.push(Loss {
                location,
                what: format!(
                    "member {} is hidden (a part of its path starts with a dot): not read; \
                     a run with hidden files on reads it",
                    shown.escape_debug()
                ),
                why: LossReason::Unsupported,
                severity: Severity::Info,
            });
            continue;
        }
        if unlisted > 0 || budget.add_elements(MEMBER_ROW_ELEMENTS).is_err() {
            unlisted += 1;
            continue;
        }
        rows.push(member_row(&shown, &entry.size.to_string()));
        if deep {
            not_derived += 1;
            continue;
        }
        // Per member: the detector and the unpacking of many members may pass the time limit.
        if budget.is_cancelled() {
            stopped = Some(("the read was cancelled".to_string(), 1));
            continue;
        }
        if let Err(hit) = budget.check_time() {
            stopped = Some((hit.to_string(), 1));
            continue;
        }
        if over || entry.size > left {
            over = true;
            losses.push(warning(
                format!(
                    "member {} is not read: with it the members declare more than the {held} \
                     bytes allowed in all (the smaller of max_nested_container_bytes and the \
                     unpacked budget left)",
                    shown.escape_debug()
                ),
                LossReason::Limit,
                location,
            ));
            continue;
        }
        left -= entry.size;
        let caps = Caps {
            max_entry_bytes: entry.size.min(limits.max_file_bytes),
            max_ratio,
            // The total was spent above, from the declared sizes; each member is held to its
            // own.
            remaining_total: u64::MAX,
        };
        let mut bytes = Vec::new();
        let copied = archive
            .copy_to(index, &mut bytes, caps)
            .map_err(|e| (e.to_string(), zip_reason(&e)))
            .and_then(|n| {
                // A guard: the total above is at most what the budget had left, and each
                // member is held to its declared size, so this fails only when another read
                // spends the same budget meanwhile.
                budget
                    .add_unpacked(n)
                    .map_err(|hit| (hit.to_string(), LossReason::Limit))
            });
        match copied {
            Ok(_) => {
                let name = entry.parts.as_ref().ok().and_then(|p| p.last().cloned());
                let mime = "application/octet-stream".to_string();
                let (part, target, refused) = found_part(p, name, mime, bytes, child, chain);
                if let Some(key) = refused {
                    let shown = format!("member {}", shown.escape_debug());
                    losses.push(in_chain_loss(location, &shown, &key));
                }
                link(&mut document, &target);
                push_part(parts, part);
            }
            Err((what, why)) => losses.push(warning(
                format!("member {} is not read: {what}", shown.escape_debug()),
                why,
                location,
            )),
        }
    }
    if let Some((why, left)) = stopped {
        losses.push(warning(
            format!("{} not read: {why}", members_are(left)),
            LossReason::Limit,
            "members".to_string(),
        ));
    }
    if unlisted > 0 {
        losses.push(warning(
            format!(
                "the member list is cut by the element limit: {unlisted} members are not \
                 listed and not read"
            ),
            LossReason::Limit,
            "members".to_string(),
        ));
    }
    if not_derived > 0 {
        losses.push(warning(
            format!(
                "{} {child} levels deep, past the limit of {}: listed, not read",
                if not_derived == 1 {
                    "1 member lies".to_string()
                } else {
                    format!("{not_derived} members lie")
                },
                limits.max_container_depth
            ),
            LossReason::Limit,
            "members".to_string(),
        ));
    }
    let completeness = if losses.iter().any(|l| l.severity >= Severity::Warning) {
        Completeness::Partial
    } else {
        Completeness::Complete
    };
    document.losses.extend(losses);
    if rows.len() > 1 {
        document.body.push(Block::Table {
            caption: None,
            header_rows: 1,
            role: Some("members".to_string()),
            rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        });
    }
    ReadOutcome {
        document,
        completeness,
        blobs: Vec::new(),
        targets: Vec::new(),
    }
}

/// "1 member is" or "n members are".
fn members_are(n: u64) -> String {
    if n == 1 {
        "1 member is".to_string()
    } else {
        format!("{n} members are")
    }
}

fn member_row(path: &str, size: &str) -> Vec<Cell> {
    vec![
        Cell::new(vec![Inline::plain(path)]),
        Cell::new(vec![Inline::plain(size)]),
    ]
}

/// The reason of a member that [`listable_members`] refused, from its facts.
fn refused_reason(entry: &EntryInfo) -> LossReason {
    if entry.parts.is_err() {
        LossReason::Damaged
    } else if entry.is_symlink {
        LossReason::Unsupported
    } else if entry.encrypted {
        LossReason::Encrypted
    } else {
        LossReason::Limit
    }
}

fn zip_reason(e: &ZipError) -> LossReason {
    match e {
        ZipError::Encrypted(_) => LossReason::Encrypted,
        ZipError::Limit { .. } => LossReason::Limit,
        _ => LossReason::Damaged,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    rezzer_model::text::hex(&Sha256::digest(bytes))
}

/// `MessageContext::reads` for every caller: whether the registry has a reader for the format
/// `bytes` are detected as, by content, with the media type as a hint, by the pipeline's own
/// detector (as for any file). An empty part and an unknown format give false. Bytes over the
/// file limit give false without a copy: they could not be read.
///
/// Cost: one copy and one hash of the part's bytes per call (the pipeline detects an opened
/// source); it is asked only for parts that are neither body text nor attachments.
pub fn reads_for(p: &Pipeline) -> impl Fn(&[u8], &str) -> bool + Sync + '_ {
    move |bytes: &[u8], mime: &str| {
        if bytes.len() as u64 > p.config().limits.max_file_bytes {
            return false;
        }
        match p.open_bytes("", bytes.to_vec(), Some(mime)) {
            Ok(opened) => {
                let format = opened.source().format;
                format != FormatId::Empty && p.registry().for_format(format).is_some()
            }
            Err(_) => false,
        }
    }
}

/// Where a document named by `key` is written into `folder`: `<key>.md`, and the paths of
/// that name it owns whatever source wrote them: the main file, its JSON and the part files
/// already in its parts folder (`<stem>.parts/`, the stem of [`folder_stem`]). A document
/// at a key is this mail or attachment, so Rezzer's output there for another source of it
/// (another file of the same mail) is replaced, not refused. A file Rezzer did not write stays
/// refused, owned or not. Only plain `.md` names are listed (a name `run_into_with` would
/// refuse would stop the whole read); a parts folder that cannot be listed owns nothing, and
/// the read then says which path is in the way.
fn place(folder: &Folder, key: &str) -> Place {
    let mut owned = vec![format!("{key}.md"), format!("{key}.json")];
    let parts = parts_folder(&folder_stem(key));
    if let Ok(sub) = folder.sub(&parts, false)
        && let Ok(entries) = sub.entries()
    {
        let mut found: Vec<String> = entries
            .into_iter()
            .filter(|(_, kind)| *kind == EntryKind::File)
            .filter_map(|(name, _)| name.to_str().map(str::to_string))
            .filter(|name| name.ends_with(".md") && main_name(name) == *name)
            .map(|name| format!("{parts}/{name}"))
            .collect();
        found.sort();
        owned.extend(found);
    }
    Place {
        main_name: key.to_string(),
        owned,
    }
}

/// Removes the facts of the file a document was read from: they change without a change in
/// the mail or the attachment.
fn clear_file_facts(source: &mut SourceInfo) {
    source.path = None;
    source.modified = None;
    source.created = None;
    source.downloaded_from = None;
    source.file_tags = Vec::new();
}

/// The bytes of the spill file `name` in `folder`, at most `max` of them. Every error is a
/// fault of the run (see [`spill_fault`]): the file is gone, cannot be read, or holds more than
/// `max` bytes (the caller asks only for a part within the limit).
fn spilled(folder: &Folder, name: &str, max: u64) -> Result<Vec<u8>, String> {
    let shown = || folder.path().join(name).display().to_string();
    let file = match folder.open_file(OsStr::new(name)) {
        Ok(Some(file)) => file,
        Ok(None) => return Err(format!("cannot read {}: it is gone", shown())),
        Err(e) => return Err(format!("cannot read {}: {e}", shown())),
    };
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", shown()))?;
    if bytes.len() as u64 > max {
        return Err(format!(
            "{} holds more than the file limit of {max} bytes",
            shown()
        ));
    }
    Ok(bytes)
}

/// The result of a part whose spill file failed: the run wrote that file itself, so a file
/// that is gone, cannot be read or holds other bytes than the part's is a fault of the run, not
/// a fact of the mail. No stub is written; the result names the fault as its `write_error`, so
/// the caller stops the run as for a failed write, the mail's line is not committed, and the
/// next run reads the mail again.
fn spill_fault(message: String) -> DerivedDone {
    let message = format!("{message}: a fault of the run, the mail is read again next run");
    DerivedDone {
        result: failed(message.clone(), Some(message)),
        derived: Vec::new(),
    }
}

/// A mail result that failed before the read.
fn mail_failed(message: String, write_error: Option<String>) -> MailDone {
    MailDone {
        result: failed(message, write_error),
        facts: None,
        derived: Vec::new(),
    }
}

/// A failed result without a document; `write_error` when an error of the operating system
/// stopped it before anything was written.
fn failed(message: String, write_error: Option<String>) -> RunResult {
    RunResult {
        completeness: Completeness::Failed,
        document: None,
        markdown_pages: Vec::new(),
        json: None,
        message: Some(message),
        parts: Vec::new(),
        main_file: None,
        written: Vec::new(),
        time_cut: false,
        write_error,
        held: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rezzer_model::{Confidence, Detection};

    /// A read gets a source with every file fact set (as a file on disk gives it): the mail
    /// document keeps none of them, nor the file's name, hash or size.
    #[test]
    fn file_facts_are_cleared() {
        let mut source = SourceInfo {
            path: Some("/mail/INBOX/cur/123456.eml".into()),
            name: "123456.eml".into(),
            sha256: "f".repeat(64),
            size: 999,
            format: FormatId::Eml,
            detection: Detection {
                confidence: Confidence::Certain,
                evidence: "test".into(),
            },
            modified: Some("2026-12-01T10:00:00Z".into()),
            created: Some("2026-12-01T09:00:00Z".into()),
            downloaded_from: Some("https://example.org/a.eml".into()),
            file_tags: vec!["Red".into()],
            encoding: None,
            reader: None,
        };
        clear_file_facts(&mut source);
        let key = MessageKey {
            key: "0123456789abcdef01234567".into(),
            sha256: "a".repeat(64),
            size: 42,
        };
        message_source(&mut source, &key);
        assert_eq!(source.path, None);
        assert_eq!(source.modified, None);
        assert_eq!(source.created, None);
        assert_eq!(source.downloaded_from, None);
        assert!(source.file_tags.is_empty());
        assert_eq!(source.name, key.key);
        assert_eq!(
            (source.sha256.as_str(), source.size),
            (key.sha256.as_str(), 42)
        );
    }

    #[test]
    fn a_key_mismatch_is_named() {
        assert_eq!(key_mismatch(Some("a"), Some("a")), None);
        assert_eq!(key_mismatch(Some("a"), None), None);
        assert_eq!(key_mismatch(None, None), None);
        let other = key_mismatch(Some("a"), Some("b")).unwrap();
        assert!(
            other.contains("b") && other.contains("not written"),
            "{other}"
        );
        let late = key_mismatch(None, Some("b")).unwrap();
        assert!(late.contains("could not be made before the read"), "{late}");
    }

    fn bare_pipeline() -> Pipeline {
        let config = rezzer_pipeline::Config {
            cache: false,
            ..rezzer_pipeline::Config::default()
        };
        Pipeline::new(config, rezzer_model::Registry::new())
    }

    fn file_asset(id: &str, name: &str, bytes: &[u8]) -> rezzer_model::Asset {
        rezzer_model::Asset {
            id: id.to_string(),
            path: None,
            sha256: sha256_hex(bytes),
            mime: "application/octet-stream".to_string(),
            caption: Some(name.to_string()),
            alt: None,
            needs_vision: false,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        }
    }

    fn entry(name: &str) -> rezzer_model::Embedded {
        rezzer_model::Embedded {
            kind: "attachment".to_string(),
            name: name.to_string(),
            detail: None,
            target: None,
            text: None,
        }
    }

    /// Two embedded files: each leaves the assets and is linked; the target is set on the
    /// k-th attachment entry only when its name is the asset's name.
    #[test]
    fn embedded_files_pair_with_their_entries() {
        let p = bare_pipeline();
        let opened = p.open_bytes("doc.txt", b"text".to_vec(), None).unwrap();
        let mut document = Document::new(source_info(opened.source()));
        document
            .assets
            .push(file_asset("attachment-1", "a.txt", b"first file"));
        document
            .assets
            .push(file_asset("attachment-2", "b.txt", b"second file"));
        // A picture with a look-alike id stays.
        document
            .assets
            .push(file_asset("attachment-1-png", "pic", b"picture"));
        document.facets.embedded.push(entry("a.txt"));
        document.facets.embedded.push(entry("not-b.txt"));
        let mut outcome = ReadOutcome {
            document,
            completeness: Completeness::Complete,
            blobs: ["attachment-1", "attachment-2", "attachment-1-png"]
                .iter()
                .zip([&b"first file"[..], b"second file", b"picture"])
                .map(|(id, bytes)| rezzer_model::Blob {
                    asset: id.to_string(),
                    bytes: bytes.to_vec(),
                })
                .collect(),
            targets: Vec::new(),
        };
        let budget = Budget::new(p.config().limits.clone());
        let mut parts = Vec::new();
        embedded_files(&p, &mut outcome, 1, &[], &budget, &mut parts);
        let names: Vec<Option<&str>> = parts.iter().map(|d| d.name.as_deref()).collect();
        assert_eq!(names, vec![Some("a.txt"), Some("b.txt")]);
        assert!(parts.iter().all(|d| d.depth == 2));
        let ids: Vec<&str> = outcome
            .document
            .assets
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, vec!["attachment-1-png"]);
        assert_eq!(outcome.blobs.len(), 1);
        let first = format!("attachment/{}", parts[0].key);
        assert_eq!(
            outcome.document.facets.embedded[0].target.as_deref(),
            Some(first.as_str())
        );
        assert_eq!(outcome.document.facets.embedded[1].target, None);
        let links: Vec<&str> = outcome
            .document
            .facets
            .links
            .iter()
            .map(|l| l.target.as_str())
            .collect();
        assert_eq!(links.len(), 2);
        assert!(links.contains(&first.as_str()));
    }

    /// Review finding 4 (and M5): an embedded mail with the key of a mail the document lies in
    /// is kept as a plain attachment, with a Warning, never derived as that mail.
    #[test]
    fn a_chain_refused_embedded_mail_stays_an_attachment() {
        let p = bare_pipeline();
        let copy: &[u8] = b"From: anne@example.org\r\nTo: bert@example.org\r\n\
            Subject: Copy\r\nMessage-ID: <outer@example.org>\r\n\r\nAn older copy.\r\n";
        let key = forward_ref(copy).unwrap().key;
        let opened = p.open_bytes("doc.txt", b"text".to_vec(), None).unwrap();
        let mut document = Document::new(source_info(opened.source()));
        document
            .assets
            .push(file_asset("attachment-1", "copy.eml", copy));
        document.facets.embedded.push(entry("copy.eml"));
        let mut outcome = ReadOutcome {
            document,
            completeness: Completeness::Complete,
            blobs: vec![rezzer_model::Blob {
                asset: "attachment-1".to_string(),
                bytes: copy.to_vec(),
            }],
            targets: Vec::new(),
        };
        let budget = Budget::new(p.config().limits.clone());
        let mut parts = Vec::new();
        embedded_files(
            &p,
            &mut outcome,
            1,
            std::slice::from_ref(&key),
            &budget,
            &mut parts,
        );
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].kind, DerivedKind::Attachment);
        assert_eq!(parts[0].mail_format, None);
        assert!(matches!(&parts[0].bytes, DerivedBytes::Memory(b) if b == copy));
        let target = format!("attachment/{}", parts[0].key);
        assert!(
            outcome
                .document
                .facets
                .links
                .iter()
                .any(|l| l.target == target)
        );
        let loss = outcome
            .document
            .losses
            .iter()
            .find(|l| l.what.contains(&key))
            .unwrap_or_else(|| panic!("{:#?}", outcome.document.losses));
        assert_eq!(loss.severity, Severity::Warning);
        assert_eq!(outcome.completeness, Completeness::Partial);
        // Without the key in the chain it is a mail of its own.
        let mut again = ReadOutcome {
            document: Document::new(source_info(opened.source())),
            completeness: Completeness::Complete,
            blobs: vec![rezzer_model::Blob {
                asset: "attachment-1".to_string(),
                bytes: copy.to_vec(),
            }],
            targets: Vec::new(),
        };
        again
            .document
            .assets
            .push(file_asset("attachment-1", "copy.eml", copy));
        let mut parts = Vec::new();
        embedded_files(&p, &mut again, 1, &[], &budget, &mut parts);
        assert_eq!(parts[0].kind, DerivedKind::Forward);
    }

    fn stored_zip(members: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in members {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn read_zip(bytes: Vec<u8>, budget: &Budget) -> (ReadOutcome, Vec<Derived>) {
        let p = bare_pipeline();
        let opened = p.open_bytes("pack.zip", bytes, None).unwrap();
        let mut parts = Vec::new();
        let at = ZipAt {
            depth: 1,
            include_hidden: false,
        };
        let outcome = zip_members(&p, opened.source(), at, &[], budget, &mut parts);
        (outcome, parts)
    }

    fn three() -> Vec<u8> {
        stored_zip(&[("a.txt", b"A."), ("b.txt", b"B."), ("c.txt", b"C.")])
    }

    #[test]
    fn the_element_limit_cuts_the_member_list() {
        // One row of members fits, the second does not.
        let limits = rezzer_limits::Limits {
            max_elements: MEMBER_ROW_ELEMENTS,
            ..rezzer_limits::Limits::default()
        };
        let (outcome, parts) = read_zip(three(), &Budget::new(limits));
        assert_eq!(parts.len(), 1);
        let loss = outcome
            .document
            .losses
            .iter()
            .find(|l| l.what.contains("element limit"))
            .unwrap();
        assert!(loss.what.contains("2 members"), "{}", loss.what);
        assert_eq!(outcome.completeness, Completeness::Partial);
    }

    #[test]
    fn a_cancel_stops_the_members() {
        let budget = Budget::new(rezzer_limits::Limits::default());
        budget.cancel();
        let (outcome, parts) = read_zip(three(), &budget);
        assert!(parts.is_empty());
        let loss = outcome
            .document
            .losses
            .iter()
            .find(|l| l.what.contains("cancelled"))
            .unwrap();
        assert!(loss.what.starts_with("3 members"), "{}", loss.what);
    }

    #[test]
    fn members_count_against_the_unpacked_budget() {
        let limits = rezzer_limits::Limits {
            max_unpacked_bytes: 4,
            ..rezzer_limits::Limits::default()
        };
        let budget = Budget::new(limits);
        let (outcome, parts) = read_zip(three(), &budget);
        // The in-memory total is the 4 bytes the budget has left: two members of 2 bytes
        // each. c.txt is cut by that total ("allowed in all"), not by a failed charge.
        assert_eq!(parts.len(), 2);
        let loss = outcome
            .document
            .losses
            .iter()
            .find(|l| l.what.contains("c.txt"))
            .unwrap_or_else(|| panic!("{:#?}", outcome.document.losses));
        assert!(
            loss.what.contains("4 bytes allowed in all"),
            "{}",
            loss.what
        );
        // The copied members are charged to the budget.
        assert_eq!(budget.unpacked_left(), 0);
    }

    #[test]
    fn an_archive_that_cannot_be_listed_is_a_failed_read() {
        let budget = Budget::new(rezzer_limits::Limits::default());
        let (outcome, parts) = read_zip(b"PK\x03\x04 not really a zip".to_vec(), &budget);
        assert!(parts.is_empty());
        assert_eq!(outcome.completeness, Completeness::Failed);
        assert!(outcome.document.losses[0].what.contains("cannot be listed"));
    }

    /// The attached mail of an in-chain loss was read (its fields are shown in the holder);
    /// only no document of its own is written, and the text says that.
    #[test]
    fn in_chain_loss_says_no_document_is_written() {
        let loss = in_chain_loss("embedded".into(), "Attachment a.eml", "k");
        assert!(
            loss.what.contains("not written as a mail of its own"),
            "{}",
            loss.what
        );
        assert!(!loss.what.contains("not read as a mail"), "{}", loss.what);
    }
}
