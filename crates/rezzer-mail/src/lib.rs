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

use std::ffi::OsStr;
use std::io::{Cursor, Read};
use std::sync::{Mutex, PoisonError};

use mailstore::attachment_key;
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
    DerivedKind, DerivedPart, MessageContext, MessageKey, SourceFormat, forward_ref, message_key,
    read_message,
};
use sha2::{Digest, Sha256};
use zipguard::{Caps, EntryInfo, Listed, SeekArchive, ZipError, listable_members};

/// The folder under the output root that holds one document per mail, `mail/<key>.md`.
pub const MAIL_DIR: &str = "mail";
/// The folder under the output root that holds one document per attachment,
/// `attachment/<key>.md`.
pub const ATTACHMENT_DIR: &str = "attachment";
/// Output folder names that are refused: the import of an output folder strips a leading
/// permalink segment equal to the folder's name, so an output folder named like one of the
/// folders inside it would lose that segment.
pub const REFUSED_OUTPUT_NAMES: [&str; 2] = [MAIL_DIR, ATTACHMENT_DIR];

/// The one message that refuses the output folder `name` (as the caller shows it, a path or
/// a name) because it is named `mail` or `attachment`. One line: control characters in `name`
/// become spaces.
pub fn refused_output_message(name: &str) -> String {
    let shown: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!(
        "the output folder {shown} cannot be named mail or attachment: those names are kept \
         for the mails and attachments inside it; give another output folder"
    )
}

/// Where a mail and its derived parts are written: `root` holds `mail/` and `attachment/`;
/// a temporary file is made in `tmp` when given, else in the folder it writes.
pub struct MailOut<'a> {
    pub root: &'a Folder,
    pub tmp: Option<&'a Folder>,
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
    /// The media type, lowercase, without parameters.
    pub mime: String,
    /// The SHA-256 of the bytes, lowercase hex.
    pub sha256: String,
    pub size: u64,
    pub bytes: DerivedBytes,
    /// How deep the part's document lies: the depth of the mail it came in plus 1. For a
    /// forward it is the `depth` of its own [`MessageContext`]; for an attachment it is the
    /// nesting a container read from it starts at.
    pub depth: u32,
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
    let found: Mutex<Vec<DerivedPart>> = Mutex::new(Vec::new());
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
        route_attached_mails(p, ctx.depth, max, outcome, &mut read.derived);
        *found.lock().unwrap_or_else(PoisonError::into_inner) = read.derived;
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
    let depth = ctx.depth.saturating_add(1);
    let derived = found
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|part| Derived {
            kind: part.kind,
            key: part.key,
            name: part.name,
            mime: part.mime,
            sha256: part.sha256,
            size: part.bytes.len() as u64,
            bytes: DerivedBytes::Memory(part.bytes),
            depth,
        })
        .collect();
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

/// The source of a mail document as the message alone gives it: named by its key, with the
/// hash and size of the message bytes (not of the file around them).
fn message_source(source: &mut SourceInfo, key: &MessageKey) {
    source.name = key.key.clone();
    source.sha256 = key.sha256.clone();
    source.size = key.size;
}

/// Reads the derived part `d` and writes it to `<out.root>/attachment/<key>.md`. `names` are
/// all names the part came under in the run; with `d.name` they are sorted and deduplicated
/// into `attachment_names`. The first of them names the source (the detection hint and the
/// title), so the bytes do not depend on which mail gave `d`; without any name the key does.
///
/// Every attachment is read with the registry's reader for its format, a ZIP archive into a
/// list of its members. The parts it holds come back in [`DerivedDone::derived`], linked from
/// its document with `has_attachment`: a PDF's embedded files (the assets `attachment-<n>`,
/// which leave the PDF's assets) and a ZIP's members, each a mail (`mail/<key>`) when its
/// bytes are a mail, else an attachment. A ZIP member the archive's rules refuse (encrypted,
/// an unsafe name, a link, over a limit) is a loss in the ZIP's document. A part `d.depth + 1`
/// deep past `Limits::max_container_depth` is not derived: a Warning says so.
///
/// A forward (`DerivedKind::Forward`) is read as a mail of its own ([`read_mail`] at
/// `d.depth`, format `eml`) into `<out.root>/mail/<key>.md`; its own parts come back.
pub fn read_derived(
    p: &Pipeline,
    d: Derived,
    names: &[String],
    req: &Request,
    out: &MailOut<'_>,
) -> DerivedDone {
    let done = |result: RunResult| DerivedDone {
        result,
        derived: Vec::new(),
    };
    let mut all: Vec<String> = names.iter().chain(d.name.as_ref()).cloned().collect();
    all.sort();
    all.dedup();
    let shown = all.first().cloned().unwrap_or_else(|| d.key.clone());
    let bytes = match d.bytes {
        DerivedBytes::Memory(bytes) => bytes,
        DerivedBytes::Spilled { folder, name } => {
            match spilled(&folder, &name, p.config().limits.max_file_bytes) {
                Ok(bytes) => bytes,
                Err(message) => return done(failed(message, None)),
            }
        }
    };
    if d.kind == DerivedKind::Forward {
        return read_forward(p, &d.key, &d.sha256, d.depth, bytes, req, out);
    }
    let opened = match p.open_bytes(&shown, bytes, Some(&d.mime)) {
        Ok(opened) => opened,
        Err(e) => return done(failed(e.to_string(), None)),
    };
    // The key names these bytes: other bytes (a spill file that changed) would put a wrong
    // document at this key.
    if opened.source().sha256 != d.sha256 {
        let message = format!(
            "the bytes of attachment {} changed since its mail was read: not written",
            d.key
        );
        return done(failed(message, None));
    }
    let folder = match out.root.sub(ATTACHMENT_DIR, true) {
        Ok(folder) => folder,
        Err(e) => {
            let message = format!(
                "cannot open {}: {e}",
                out.root.path().join(ATTACHMENT_DIR).display()
            );
            return done(failed(message.clone(), Some(message)));
        }
    };
    let facet = AttachmentFacts {
        sha256: d.sha256.clone(),
        names: all,
    };
    let found: Mutex<Vec<Derived>> = Mutex::new(Vec::new());
    let read = |src: &Source, opts: &ReadOptions, budget: &Budget| -> ReadOutcome {
        let mut parts = Vec::new();
        let mut outcome = if src.format == FormatId::Zip {
            zip_members(p, src, d.depth, budget, &mut parts)
        } else {
            p.read_registered(src, opts, budget)
        };
        embedded_files(p, &mut outcome, d.depth, budget, &mut parts);
        let document = &mut outcome.document;
        clear_file_facts(&mut document.source);
        document.source.path = Some(format!("attachment:{}", d.sha256));
        // An attached mail read by the mail reader names its own resource (`mid:...`); the
        // attachment's document keeps the attachment's.
        if let Some(mail) = &mut document.facets.mail {
            mail.resource = None;
        }
        document.facets.attachment = Some(facet.clone());
        *found.lock().unwrap_or_else(PoisonError::into_inner) = parts;
        outcome
    };
    let place = place(&folder, &d.key);
    let result = p.run_into_with(opened, req, &folder, out.tmp, place, &read);
    DerivedDone {
        result,
        derived: found.into_inner().unwrap_or_else(PoisonError::into_inner),
    }
}

/// The relation every link to a part of a document has, as the mail reader writes it.
const HAS_ATTACHMENT: &str = "has_attachment";

/// Reads the forward `key` (`bytes`, SHA-256 `sha256`) as a mail `depth` levels deep into
/// `<out.root>/mail/<key>.md`. The holding document links `mail/<key>`, so bytes that are not
/// the part's any more, or a key the read would not give, write nothing. A depth past
/// `Limits::max_container_depth` (the reader of the holding mail does not derive one) writes
/// nothing either.
fn read_forward(
    p: &Pipeline,
    key: &str,
    sha256: &str,
    depth: u32,
    bytes: Vec<u8>,
    req: &Request,
    out: &MailOut<'_>,
) -> DerivedDone {
    let done = |message: String| DerivedDone {
        result: failed(message, None),
        derived: Vec::new(),
    };
    let max = p.config().limits.max_container_depth;
    if depth > max {
        return done(format!(
            "the forwarded mail {key} lies {depth} levels deep, past the limit of {max}: not read"
        ));
    }
    if sha256_hex(&bytes) != sha256 {
        return done(format!(
            "the bytes of the forwarded mail {key} changed since its mail was read: not written"
        ));
    }
    // The name is only the detection hint: a mail document never shows it.
    let name = format!("{key}.eml");
    let made = message_key(&bytes, &name, SourceFormat::Eml).map(|k| k.key);
    if made.as_deref() != Some(key) {
        return done(format!(
            "the forwarded mail {key} gives the key {} when read on its own: a fault in \
             Rezzer, so it is not written",
            made.as_deref().unwrap_or("none")
        ));
    }
    let reads = reads_for(p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    ctx.depth = depth;
    let mail = read_mail(p, &name, bytes, &ctx, req, Some(out));
    DerivedDone {
        result: mail.result,
        derived: mail.derived,
    }
}

/// The forward a part found where a file was expected stands for: `Some` when its bytes are
/// detected as a mail (`eml`) by the pipeline's detector (by content, with the name and the
/// media type as hints) and hold a mail header. Bytes over the file limit are not detected.
/// An mbox stays a file: it holds many mails.
fn as_mail(p: &Pipeline, name: &str, bytes: &[u8], mime: &str) -> Option<MailRef> {
    if bytes.len() as u64 > p.config().limits.max_file_bytes {
        return None;
    }
    let opened = p.open_bytes(name, bytes.to_vec(), Some(mime)).ok()?;
    if opened.source().format != FormatId::Eml {
        return None;
    }
    forward_ref(bytes)
}

/// Routes every attachment of a mail `depth` deep whose bytes are a mail ([`as_mail`]) like a
/// forward (carry 1 of Task 13-1): the part becomes a `Forward` keyed by its mail key, the link
/// `has_attachment [[attachment/<k>]]` becomes `[[mail/<key>]]`, the mail facts list it under
/// `forwards`, not `attachments` (so no attachment link is left without its document). Past
/// `max` (the depth limit, as the reader applies it to forwards) it is not derived: its link
/// and its attachment entry go, and a Warning names it.
fn route_attached_mails(
    p: &Pipeline,
    depth: u32,
    max: u32,
    outcome: &mut ReadOutcome,
    derived: &mut Vec<DerivedPart>,
) {
    let mut kept: Vec<DerivedPart> = Vec::with_capacity(derived.len());
    for mut part in std::mem::take(derived) {
        let found = match part.kind {
            DerivedKind::Attachment => as_mail(
                p,
                part.name.as_deref().unwrap_or(""),
                &part.bytes,
                &part.mime,
            ),
            DerivedKind::Forward => None,
        };
        let Some(mail_ref) = found else {
            kept.push(part);
            continue;
        };
        let document = &mut outcome.document;
        let old = format!("attachment/{}", part.key);
        if let Some(mail) = &mut document.facets.mail {
            mail.attachments.retain(|a| a.key != part.key);
        }
        if depth >= max {
            document
                .facets
                .links
                .retain(|l| !(l.kind == HAS_ATTACHMENT && l.target == old));
            let shown = match &part.name {
                Some(name) => format!("part {} ({})", part.part, name.escape_debug()),
                None => format!("part {}", part.part),
            };
            document.losses.push(Loss {
                location: format!("part/{}", part.part),
                what: format!(
                    "{shown} is a mail attached {} levels deep, past the limit of {max}: not \
                     read",
                    depth.saturating_add(1)
                ),
                why: LossReason::Limit,
                severity: Severity::Warning,
            });
            partial(&mut outcome.completeness);
            continue;
        }
        let target = format!("mail/{}", mail_ref.key);
        for link in &mut document.facets.links {
            if link.kind == HAS_ATTACHMENT && link.target == old {
                link.target = target.clone();
            }
        }
        dedup_links(&mut document.facets.links);
        if let Some(mail) = &mut document.facets.mail
            && !mail.forwards.iter().any(|f| f.key == mail_ref.key)
        {
            mail.forwards.push(mail_ref.clone());
        }
        part.kind = DerivedKind::Forward;
        part.key = mail_ref.key;
        if !kept
            .iter()
            .any(|k| k.kind == DerivedKind::Forward && k.key == part.key)
        {
            kept.push(part);
        }
    }
    *derived = kept;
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
/// the part and the target its holder links.
fn found_part(
    p: &Pipeline,
    name: Option<String>,
    mime: String,
    bytes: Vec<u8>,
    depth: u32,
) -> (Derived, String) {
    let sha256 = sha256_hex(&bytes);
    let (kind, key, target) = match as_mail(p, name.as_deref().unwrap_or(""), &bytes, &mime) {
        Some(mail) => {
            let target = format!("mail/{}", mail.key);
            (DerivedKind::Forward, mail.key, target)
        }
        None => {
            let key = attachment_key(&sha256);
            let target = format!("attachment/{key}");
            (DerivedKind::Attachment, key, target)
        }
    };
    let part = Derived {
        kind,
        key,
        name,
        mime,
        sha256,
        size: bytes.len() as u64,
        bytes: DerivedBytes::Memory(bytes),
        depth,
    };
    (part, target)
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
/// document and a Warning says they are not read as documents of their own.
fn embedded_files(
    p: &Pipeline,
    outcome: &mut ReadOutcome,
    depth: u32,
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
        let (part, target) = found_part(p, asset.caption.clone(), asset.mime, bytes, child);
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
        parts.push(part);
    }
}

/// Model elements one row of a member list costs: the row and its two cells.
const MEMBER_ROW_ELEMENTS: u64 = 3;

/// The document of a ZIP archive `depth` deep: a table of its members (path, declared size)
/// and its members as parts `depth + 1` deep in `parts`, each linked with `has_attachment`.
/// Which members are unpacked is zipguard's rule ([`listable_members`], with the file limit
/// per member and `max_container_bytes` for all); each member is unpacked within the file
/// limit, its declared size and `max_ratio`. A refused member, or one that fails to unpack,
/// is a loss. Past the depth limit the members are listed, not read, and a Warning says so.
fn zip_members(
    p: &Pipeline,
    src: &Source,
    depth: u32,
    budget: &Budget,
    parts: &mut Vec<Derived>,
) -> ReadOutcome {
    let limits = budget.limits();
    let mut document = Document::new(source_info(src));
    let mut completeness = Completeness::Complete;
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
                completeness: Completeness::Partial,
                blobs: Vec::new(),
            };
        }
    };
    let max_ratio = u64::from(limits.max_ratio);
    let caps = Caps {
        max_entry_bytes: limits.max_file_bytes,
        max_ratio,
        remaining_total: limits.max_container_bytes,
    };
    let entries: Vec<EntryInfo> = archive.entries().to_vec();
    let listed = listable_members(&entries, &caps);
    let child = depth.saturating_add(1);
    let deep = child > limits.max_container_depth;
    let mut rows: Vec<Vec<Cell>> = vec![member_row("Path", "Size")];
    let (mut unlisted, mut not_derived) = (0u64, 0u64);
    let mut losses: Vec<Loss> = Vec::new();
    let mut loss = |what: String, why: LossReason, location: String| {
        losses.push(Loss {
            location,
            what,
            why,
            severity: Severity::Warning,
        });
    };
    for (index, (entry, listed)) in entries.iter().zip(listed).enumerate() {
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
        match listed {
            Listed::Refused { name, why } => loss(
                format!("member {} is not read: {why}", name.escape_debug()),
                refused_reason(entry),
                location,
            ),
            Listed::Member(info) if info.is_dir => {}
            Listed::Member(info) => {
                if unlisted > 0 || budget.add_elements(MEMBER_ROW_ELEMENTS).is_err() {
                    unlisted += 1;
                    continue;
                }
                rows.push(member_row(&shown, &info.size.to_string()));
                if deep {
                    not_derived += 1;
                    continue;
                }
                let caps = Caps {
                    max_entry_bytes: info.size.min(limits.max_file_bytes),
                    max_ratio,
                    // The total was spent by the list, from the declared sizes; each member is
                    // held to its own.
                    remaining_total: u64::MAX,
                };
                let mut bytes = Vec::new();
                match archive.copy_to(index, &mut bytes, caps) {
                    Ok(_) => {
                        let name = info.parts.as_ref().ok().and_then(|p| p.last().cloned());
                        let mime = "application/octet-stream".to_string();
                        let (part, target) = found_part(p, name, mime, bytes, child);
                        link(&mut document, &target);
                        parts.push(part);
                    }
                    Err(e) => loss(
                        format!("member {} is not read: {e}", shown.escape_debug()),
                        zip_reason(&e),
                        location,
                    ),
                }
            }
        }
    }
    if unlisted > 0 {
        loss(
            format!(
                "the member list is cut by the element limit: {unlisted} members are not \
                 listed and not read"
            ),
            LossReason::Limit,
            "members".to_string(),
        );
    }
    if not_derived > 0 {
        loss(
            format!(
                "{not_derived} members lie {child} levels deep, past the limit of {}: listed, \
                 not read",
                limits.max_container_depth
            ),
            LossReason::Limit,
            "members".to_string(),
        );
    }
    if !losses.is_empty() {
        partial(&mut completeness);
    }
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

/// The bytes of the spill file `name` in `folder`, at most `max` of them.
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
            "{} is larger than the file limit of {max} bytes: not read",
            shown()
        ));
    }
    Ok(bytes)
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
}
