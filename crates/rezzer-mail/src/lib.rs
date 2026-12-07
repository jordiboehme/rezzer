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
//! The engine (folder runs) and `convert_file` both drive these functions; the refusal of an
//! output folder named `mail` or `attachment` is worded here once.

#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io::Read;
use std::sync::{Mutex, PoisonError};

use rezzer_limits::Budget;
use rezzer_model::{
    AttachmentFacts, Completeness, Document, FormatId, Loss, LossReason, MailFacts, ReadOptions,
    ReadOutcome, Severity, Source, SourceInfo,
};
use rezzer_pipeline::{
    EntryKind, Folder, Pipeline, Place, Request, RunResult, folder_stem, main_name, parts_folder,
};
use rezzer_read_mail::{
    DerivedKind, DerivedPart, MessageContext, MessageKey, message_key, read_message,
};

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
/// Every attachment is read with the registry's reader for its format. A forwarded mail is
/// not read here: the result says so.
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
    if d.kind == DerivedKind::Forward {
        let message = format!("the forwarded mail {} is not read as an attachment", d.key);
        return done(failed(message, None));
    }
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
    let read = |src: &Source, opts: &ReadOptions, budget: &Budget| -> ReadOutcome {
        let mut outcome = p.read_registered(src, opts, budget);
        let document = &mut outcome.document;
        clear_file_facts(&mut document.source);
        document.source.path = Some(format!("attachment:{}", d.sha256));
        // An attached mail read by the mail reader names its own resource (`mid:...`); the
        // attachment's document keeps the attachment's.
        if let Some(mail) = &mut document.facets.mail {
            mail.resource = None;
        }
        document.facets.attachment = Some(facet.clone());
        outcome
    };
    let place = place(&folder, &d.key);
    done(p.run_into_with(opened, req, &folder, out.tmp, place, &read))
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
