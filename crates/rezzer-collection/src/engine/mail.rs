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
//! A mail line never sets `Entry::encrypted`: an S/MIME or PGP body is never opened with a
//! password, so a run with `--password` has no reason to read the mail again.

use rezzer_mail::{MAIL_DIR, MailOut, reads_for, write_mail};
use rezzer_model::{Completeness, FormatId, MailAddress, MailFacts, Registry};
use rezzer_pipeline::{Opened, Written};
use rezzer_read_mail::{MessageContext, SourceFormat};

use super::{Ctx, Done, ReadUnit, completeness_name, folders_of, reader_of, remove_created};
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

impl Ctx<'_> {
    /// Reads the mail unit `item` (opened as `opened`, its line begun in `e`) into the mail
    /// layout under the output root and makes its files durable; the calling thread journals
    /// it. As for any unit: a write error stops the run, a held path is a not-read line, a cut
    /// read is read again on resume.
    pub(super) fn mail_unit<'w>(
        &self,
        item: &'w UnitItem,
        mut e: Entry,
        opened: &Opened,
    ) -> Done<'w> {
        let source = opened.source();
        let p = self.pipeline;
        e.sha256 = Some(source.sha256.clone());
        e.format = Some(source.format);
        e.reader = reader_of(p.registry(), source.format);
        let reads = reads_for(p);
        let addresses = p.account_addresses(&self.request);
        let mut ctx = MessageContext::alone(SourceFormat::Eml);
        ctx.reads = &reads;
        ctx.account_addresses = &addresses;
        let out = MailOut {
            root: &self.out_root,
            tmp: Some(&self.tmp),
            include_hidden: self.opts.include_hidden,
        };
        let done = write_mail(
            p,
            &source.name,
            source.bytes().to_vec(),
            &ctx,
            &self.request,
            &out,
        );
        if let Some(hook) = &self.opts.hooks.after_run_into {
            hook(&item.address);
        }
        // Read right when the read ended: a unit that finished before a cancel is kept.
        let cut = self.request.cancel.is_cancelled();
        let report = done.report;
        if let Some(error) = done.write_error {
            remove_created(&self.out_root, &report.written);
            return self.stop(error);
        }
        if let Some(why) = done.held {
            remove_created(&self.out_root, &report.written);
            return Done::NotRead(item, why);
        }
        if cut {
            remove_created(&self.out_root, &report.written);
            return Done::Cut;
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
                "an output path of the mail {} is not inside {MAIL_DIR}/ or {}/",
                item.address,
                rezzer_mail::ATTACHMENT_DIR
            ));
        }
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
            remove_created(&self.out_root, &report.written);
            return self.stop(error);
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
        let created = report
            .written
            .into_iter()
            .filter(|w| w.written == Written::Created)
            .collect();
        Done::Read(Box::new(ReadUnit {
            entry: e,
            completeness,
            out: None,
            at_root: true,
            created,
        }))
    }
}
