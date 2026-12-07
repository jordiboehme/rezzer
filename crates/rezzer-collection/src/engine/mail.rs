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

use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};

use rezzer_mail::{MailOut, MailWritten, reads_for, write_mail};
use rezzer_model::{Completeness, FormatId, MailAddress, MailFacts, Registry};
use rezzer_pipeline::{
    ATTACHMENT_DIR, EntryKind, Folder, MAIL_DIR, Opened, Written, WrittenFile, folder_stem,
    parts_folder,
};
use rezzer_read_mail::{MessageContext, SourceFormat, message_key};

use super::{Ctx, Done, ReadUnit, completeness_name, failed, folders_of, reader_of};
use crate::journal::{Entry, LineAttachment, MailLine, unit_outputs};
use crate::walk::UnitItem;

/// Whether a unit of `format` is read as a mail unit: an `.eml` the registry has a reader for.
pub(super) fn is_mail_unit(registry: &Registry, format: FormatId) -> bool {
    format == FormatId::Eml && registry.for_format(format).is_some()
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
        direction: f.direction.clone(),
        replies_to: keys(&f.in_reply_to).into_iter().next(),
        attachments,
        forwards: keys(&f.forwards),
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
    pub(super) fn mail_unit<'w>(
        &self,
        item: &'w UnitItem,
        mut e: Entry,
        opened: &Opened,
    ) -> Done<'w> {
        let source = opened.source();
        let p = self.pipeline;
        e.sha256 = Some(source.sha256.clone());
        // A mailbox's message reads with its mailbox: its format, name and role.
        let mailbox = item.mail.as_deref();
        // A mailbox's message is one message by its place, whatever its bytes detect as (one
        // that starts with a `From ` line detects as an mbox): its line says what reads it.
        let detected = if mailbox.is_some() {
            FormatId::Eml
        } else {
            source.format
        };
        e.format = Some(detected);
        e.reader = reader_of(p.registry(), detected);
        let format = mailbox.map_or(SourceFormat::Eml, |m| m.source_format);
        let key = message_key(source.bytes(), &source.name, format).map(|k| k.key);
        let main_existed = key.as_ref().is_some_and(|k| {
            self.out_root
                .sub(MAIL_DIR, false)
                .ok()
                .and_then(|f| f.kind(OsStr::new(&format!("{k}.md"))).ok().flatten())
                .is_some()
        });
        let reads = reads_for(p);
        let addresses = p.account_addresses(&self.request);
        let mut ctx = MessageContext::alone(format);
        if let Some(m) = mailbox {
            if !m.folder.0.is_empty() {
                ctx.folders = vec![m.folder.clone()];
            }
            ctx.role = m.role;
        }
        ctx.reads = &reads;
        ctx.account_addresses = &addresses;
        let out = MailOut {
            root: &self.out_root,
            tmp: Some(&self.tmp),
            include_hidden: self.opts.include_hidden,
        };
        let after = self.opts.hooks.after_run_into.clone();
        let mut slot: Option<MailWritten> = None;
        let guarded = catch_unwind(AssertUnwindSafe(|| {
            slot = Some(write_mail(
                p,
                &source.name,
                source.bytes().to_vec(),
                &ctx,
                &self.request,
                &out,
            ));
            if let Some(hook) = &after {
                hook(&item.address);
            }
        }));
        let key = key.as_deref();
        let done = match (guarded, slot) {
            (Ok(()), Some(done)) => done,
            (_, slot) => {
                // The read stopped with a panic: its own new files go, the line says why.
                let (made, left) = match &slot {
                    Some(done) => (
                        own_created(key, &done.report.written),
                        left_created(key, &done.report.written),
                    ),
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
        let mut report = done.report;
        if let Some(hook) = &self.opts.hooks.mail_written {
            hook(&item.address, self.out_root.path(), &mut report.written);
        }
        // Read right when the read ended: a unit that finished before a cancel is kept.
        let cut = self.request.cancel.is_cancelled();
        let own = own_created(key, &report.written);
        let left = left_created(key, &report.written);
        let address = item.address.clone();
        if let Some(error) = done.write_error {
            return unclaimed(address, own, left, self.stop(error));
        }
        if let Some(why) = done.held {
            return unclaimed(address, own, left, Done::NotRead(item, why));
        }
        if cut {
            return unclaimed(address, own, left, Done::Cut);
        }
        let written: Vec<(String, String)> = report
            .written
            .iter()
            .map(|w| (w.path.clone(), w.sha256.clone()))
            .collect();
        let (mut outputs, refused) = unit_outputs(&item.parent, true, &written);
        let mut completeness = report.completeness;
        if !refused.is_empty() {
            completeness = Completeness::Failed;
            e.why = Some(format!(
                "an output path of the mail {} is not inside {MAIL_DIR}/ or {ATTACHMENT_DIR}/",
                item.address
            ));
        }
        // A refused file is in no line: it goes again (never a path outside the root).
        let refused_files: Vec<WrittenFile> = report
            .written
            .iter()
            .filter(|w| w.written == Written::Created && refused.contains(&w.path))
            .cloned()
            .collect();
        let facts = done.document.as_ref().and_then(|d| d.facets.mail.as_ref());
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
        if let Some(document) = &done.document {
            e.title = document.properties.title.clone();
            e.date = rezzer_render::source_date(document).map(|(d, _)| d.to_string());
        }
        e.mail = facts.map(mail_line);
        e.losses = report.losses;
        if completeness == Completeness::Failed && e.why.is_none() {
            e.why = report.message.clone();
        }
        e.time_cut = done.time_cut;
        e.outputs = outputs;
        e.completeness = Some(completeness_name(completeness).to_string());
        let read = Done::Read(Box::new(ReadUnit {
            entry: e,
            completeness,
            out: None,
            at_root: true,
            created: own,
        }));
        // The line names every other file the read made: nothing is left.
        if refused_files.is_empty() {
            read
        } else {
            unclaimed(address, refused_files, Vec::new(), read)
        }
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
    use rezzer_model::{MailAttachment, MailRef};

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
                })
                .collect(),
            what: None,
            why: None,
            time_cut: false,
            encrypted: false,
            settled: false,
            pending: Vec::new(),
            mail: None,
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
