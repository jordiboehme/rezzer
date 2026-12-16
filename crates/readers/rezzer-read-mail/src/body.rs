// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of a mail: the header table, the copies note, the choice of the body parts, their
//! charsets and `format=flowed` (RFC 3676), the HTML parts read by the HTML reader, the quoted
//! history, the inline pictures, the title of a mail without a subject, and the losses of
//! header fields with bytes that are not text.
//!
//! The body is chosen among the parts of the mail itself (`in_message == None`): the parts
//! [`Shown`] says are shown, in part order. Which parts those are is decided there only. A
//! `multipart/alternative` shows its HTML part (spec section 5: it keeps tables and lists) and
//! the parts table lists its text version; an HTML-only mail shows its HTML.
//!
//! Each shown HTML part is read by [`rezzer_html::read_body`] under the mail's budget, before
//! the parts table and the text, with one [`BodyState`] for the mail (so heading slugs and
//! picture numbers stay unique), the chrome left in place, anchors and asset ids prefixed
//! `p<part id with dots as dashes>-` and losses located at `body/<part id>`. Its `cid:` and
//! `Content-Location` references find only the mail's own parts ([`OwnParts`]): never a part of
//! a forward. The pictures it places are assets in place; the parts it used are not listed
//! again and are no attachments.
//!
//! The text of each shown text part is split by [`mailstore::segments`] and mapped in place:
//! text to paragraphs, a run of quoted lines to one [`Block::Quote`] (nested by depth), a reply
//! header to a paragraph before its quote. A line `segments` does not mark as quoted stays
//! text: a block that only might be a quote is never made one. Every outermost quote names the
//! mail In-Reply-To gives (`cite: mail/<key>`), unless a forward marker line stands before it
//! (the text under it is the forwarded mail, not the parent). An outermost HTML quote that
//! the mail program marked as quoted mail (`blockquote type="cite"`) names the parent by the
//! same rule; any other `blockquote` is a quotation and keeps only the `cite` the HTML gives.
//!
//! An HTML part gets the Outlook rule of the text ([`mailstore::outlook_block`]) on the
//! paragraphs at its top level ([`outlook_header`]): an Outlook header block whose `From:`
//! line starts a paragraph and whose last line ends one makes every later block of the part
//! one quote, which names the parent as a text quote does. Weaker evidence (the header inside
//! a table or a quote, or text after it in its own paragraph) leaves the part as read.
//!
//! A picture shown in the body that the HTML did not place (`MediaBody`, an image part of the
//! mail itself, or a picture sent as an attachment) is an asset that needs vision, with a
//! [`Block::Media`] at its place in the part order; the parts table lists it too. A picture of
//! an HTML version that is not shown (its HTML part has no bytes) is placed by part order,
//! after the text.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mailstore::Segment;
use mimeparts::{Mailbox, Message, Part, PartRole, Problem};
use rezzer_html::{
    BodyInput, BodyState, Chrome, MimeResolver, PartCut, PartMiss, PartRef, PartResolver,
};
use rezzer_limits::{Budget, DepthGuard};
use rezzer_model::{
    Asset, Blob, Block, Cell, Embedded, FormField, Graph, Inline, Loss, LossReason, MailAddress,
    MailFacts, Page, PageCounts, QuoteKind, Severity,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::MessageContext;
use crate::envelope::loss;
use crate::parts::{
    Shown, contradicted_by, declared_as, is_attached_picture, is_body_part, is_html,
    is_related_picture, picture_type, sha256_hex,
};

/// The fields of the header table, in table order. Sender (RFC 5322 section 3.6.2: the
/// mailbox that sent the mail for the author) has a row only when it names a mailbox From
/// does not ([`sender_shown`]).
const TABLE_FIELDS: [&str; 6] = ["From", "Sender", "To", "Cc", "Date", "Subject"];

/// The header fields whose raw values reach the mail facts as written (ids and the date).
const RAW_FACT_FIELDS: [&str; 4] = ["Date", "Message-ID", "In-Reply-To", "References"];

/// The labels of US-ASCII (the IANA name and its aliases). A part that names one of them is
/// read as a part that names no charset: senders write it as a default over 8-bit text, and
/// WHATWG maps it to Windows-1252, which would hide UTF-8 text as mojibake.
const ASCII_LABELS: [&str; 11] = [
    "us-ascii",
    "ascii",
    "us",
    "ansi_x3.4-1968",
    "ansi_x3.4-1986",
    "iso-ir-6",
    "iso_646.irv:1991",
    "iso646-us",
    "ibm367",
    "cp367",
    "csascii",
];

/// The most characters of a charset label a loss shows. 64: the longest IANA charset name
/// has 45 characters, so a longer label is crafted, and the loss that names it stays short.
const MAX_LABEL_CHARS: usize = 64;

/// Model elements a line costs: the paragraph (first line) or a line break (further lines),
/// and its text. The same count as the text reader.
const LINE_ELEMENTS: u64 = 2;

/// Model elements a row of the header table costs: the row and its two cells.
const ROW_ELEMENTS: u64 = 3;

/// Lines read between two time checks: a check is one clock read, and 1000 short lines are
/// read in far less time than the limit's resolution, while one paragraph of millions of lines
/// is still checked as it is read.
const CHECK_LINES: usize = 1000;

/// The most characters of a title made from the body start. 80: the line length RFC 5322
/// section 2.1.1 recommends (78) plus slack, the length a subject line is written to, so a
/// title from the body is as long as a typical subject.
pub(crate) const TITLE_CHARS: usize = 80;

/// Model elements a picture costs: its [`Block::Media`] and its [`Asset`].
const PICTURE_ELEMENTS: u64 = 2;

/// Model elements a quote level costs: its [`Block::Quote`].
const QUOTE_ELEMENTS: u64 = 1;

/// Forward marker lines, lowercase, without their fence: the line the clients write above a
/// mail forwarded inline. Gmail and Thunderbird fence the words with dashes
/// (`---------- Forwarded message ---------`), Apple Mail ends them with a colon (`Begin
/// forwarded message:`); the German, French, Spanish, Italian and Dutch forms are listed, the
/// languages of the reply headers. Only a whole line matches ([`is_forward_marker`]): the same
/// words inside a sentence ("Thanks for the forwarded messages") are prose, and a match there
/// would take the cite from every later quote with no loss to say so.
///
/// `-----Original Message-----` is no marker: Outlook writes it above a reply. An Outlook
/// forward has no marker line either (only its From/Sent block), so its quote keeps the
/// cite: when a client writes In-Reply-To on a forward, it usually names the forwarded mail,
/// which is the quoted text.
const FORWARD_MARKERS: [&str; 12] = [
    "forwarded message",
    "begin forwarded message",
    "weitergeleitete nachricht",
    "anfang der weitergeleiteten nachricht",
    "message transféré",
    "début du message réexpédié",
    "mensaje reenviado",
    "inicio del mensaje reenviado",
    "messaggio inoltrato",
    "inizio messaggio inoltrato",
    "doorgestuurd bericht",
    "begin doorgestuurd bericht",
];

/// The header table (role `headers`) and the copies note: the blocks that open the body. A
/// row the element budget refuses ends the table: one Warning loss at `headers` names the
/// fields not written. `sender` is the Sender field, read by the address rules of From.
pub(crate) fn head(
    mail: &MailFacts,
    sender: &[MailAddress],
    ctx: &MessageContext<'_>,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let values = [
        addresses(&mail.from),
        if sender_shown(&mail.from, sender) {
            addresses(sender)
        } else {
            String::new()
        },
        addresses(&mail.to),
        addresses(&mail.cc),
        mail.date
            .clone()
            .or_else(|| mail.date_written.clone())
            .unwrap_or_default(),
        mail.subject.clone().unwrap_or_default(),
    ];
    let mut rows = vec![row("Field", "Value")];
    let mut refused: Vec<&str> = Vec::new();
    for (field, value) in TABLE_FIELDS.iter().zip(values) {
        if value.is_empty() {
            continue;
        }
        if refused.is_empty() && budget.add_elements(ROW_ELEMENTS).is_ok() {
            rows.push(row(field, &value));
        } else {
            refused.push(field);
        }
    }
    if !refused.is_empty() {
        losses.push(loss(
            "headers",
            format!(
                "the header table is cut by the element limit: the rows {} are not written",
                refused.join(", ")
            ),
            LossReason::Limit,
            Severity::Warning,
        ));
    }
    if rows.len() > 1 {
        blocks.push(Block::Table {
            caption: None,
            header_rows: 1,
            role: Some("headers".to_string()),
            rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        });
    }
    if let Some(copies) = ctx.copies.as_ref().filter(|c| c.count >= 2) {
        let how = if copies.differ {
            "the copies differ"
        } else {
            "the copies are the same"
        };
        blocks.push(Block::paragraph(vec![Inline::plain(format!(
            "This mail was met {} times in this run; {how}.",
            copies.count
        ))]));
    }
    blocks
}

fn row(field: &str, value: &str) -> Vec<Cell> {
    vec![
        Cell::new(vec![Inline::plain(field)]),
        Cell::new(vec![Inline::plain(value)]),
    ]
}

/// An address list as one line: `Name <address>` (the name quoted when it holds a character
/// that separates addresses), a bare address, an item that is not an address as written, and
/// a group as `Name: members;`.
fn addresses(list: &[MailAddress]) -> String {
    let mut pieces: Vec<String> = Vec::new();
    let mut i = 0;
    while let Some(item) = list.get(i) {
        match &item.group {
            Some(group) => {
                let mut members = Vec::new();
                while let Some(m) = list.get(i).filter(|m| m.group.as_ref() == Some(group)) {
                    members.extend(address(m));
                    i += 1;
                }
                pieces.push(format!("{group}: {};", members.join(", ")));
            }
            None => {
                pieces.extend(address(item));
                i += 1;
            }
        }
    }
    let mut out = String::new();
    for piece in pieces {
        if !out.is_empty() {
            // A group already ends in `;`.
            out.push_str(if out.ends_with(';') { " " } else { ", " });
        }
        out.push_str(&piece);
    }
    out
}

/// One item; `None` for the entry of an empty group.
fn address(item: &MailAddress) -> Option<String> {
    match (&item.name, &item.address) {
        (Some(name), Some(address)) => Some(format!("{} <{address}>", display_name(name))),
        (None, Some(address)) => Some(address.clone()),
        // Not an address: the item as written, never shaped as a name.
        (Some(text), None) => Some(text.clone()),
        (None, None) => None,
    }
}

/// Whether the Sender field says more than From: it holds an item that is no From address
/// (compared without regard to case; display names do not count). A Sender equal to the author
/// is what RFC 5322 section 3.6.2 says not to write, and a row would repeat From.
fn sender_shown(from: &[MailAddress], sender: &[MailAddress]) -> bool {
    sender.iter().any(|s| match &s.address {
        Some(address) => !from.iter().any(|f| {
            f.address
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(address))
        }),
        None => s.name.is_some() || s.group.is_some(),
    })
}

/// A display name, quoted (RFC 5322 quoted-string) when it holds a special character.
fn display_name(name: &str) -> String {
    if !name.contains(|c| ",;:<>\"()@[]\\".contains(c)) {
        return name.to_string();
    }
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// One Damaged Info loss per header field whose value, as it reaches the header table or the
/// mail facts, holds U+FFFD: bytes that are not text, read as replacement characters by
/// `mimeparts` (raw 8-bit bytes that are not UTF-8, RFC 6532, or bytes of an encoded word that
/// its charset does not allow). The decoded values are checked (the subject, every display
/// name and address), and the raw value of the ids and the date, which are kept as written. A
/// field whose charset is named as one that cannot be decoded has its loss already
/// ([`Problem::UnknownCharset`]).
pub(crate) fn header_losses(message: &Message, losses: &mut Vec<Loss>) {
    let env = &message.envelope;
    let bad = |text: &str| text.contains(char::REPLACEMENT_CHARACTER);
    let bad_list = |list: &[Mailbox]| {
        list.iter().any(|m| {
            [&m.name, &m.address, &m.group]
                .into_iter()
                .flatten()
                .any(|t| bad(t))
        })
    };
    let mut fields: Vec<&str> = Vec::new();
    for (field, list) in [
        ("From", &env.from),
        ("Sender", &env.sender),
        ("To", &env.to),
        ("Cc", &env.cc),
        ("Bcc", &env.bcc),
        ("Reply-To", &env.reply_to),
    ] {
        if bad_list(list) {
            fields.push(field);
        }
    }
    if env.subject.as_deref().is_some_and(bad) {
        fields.push("Subject");
    }
    for field in RAW_FACT_FIELDS {
        if message.header(field).is_some_and(bad) {
            fields.push(field);
        }
    }
    for field in fields {
        let named = message.problems.iter().any(|p| {
            matches!(p, Problem::UnknownCharset { part, field: f, .. }
                if part == "0" && f.eq_ignore_ascii_case(field))
        });
        if !named {
            losses.push(loss(
                &format!("header/{field}"),
                format!(
                    "{field} holds bytes that are not text in its charset (or UTF-8 when none \
                     is named): they are read as replacement characters"
                ),
                LossReason::Damaged,
                Severity::Info,
            ));
        }
    }
}

/// What the body gives the document.
pub(crate) struct BodyRead {
    /// The body blocks, after the header table and the copies note.
    pub blocks: Vec<Block>,
    /// The pictures, in body order.
    pub assets: Vec<Asset>,
    /// Their bytes, when the read extracts assets.
    pub blobs: Vec<Blob>,
    /// The title from the body start ([`title`]); the subject wins over it.
    pub title: Option<String>,
    /// An HTML part was cut by a cap or a stop: the read is partial.
    pub cut: bool,
    /// What the HTML parts list as embedded (scripts, frames, plug-ins), in body order.
    pub embedded: Vec<Embedded>,
    /// The form fields of the HTML parts.
    pub fields: Vec<FormField>,
    /// The graphs of the HTML parts (structured data, forms).
    pub graphs: Vec<Graph>,
    /// The page facts of the first HTML part read.
    pub page: Option<Page>,
    /// The language the first HTML part read gives ([`page_language`]).
    pub language: Option<String>,
}

/// Whether `part` is a picture shown in the body: an image part of the mail itself that
/// `mimeparts` puts in a body list (`MediaBody`), with its bytes that do not contradict its
/// type ([`contradicted_by`]). One without bytes, or with bytes of another kind (text, a PDF),
/// stays in the parts table with its loss.
fn is_inline_picture(part: &Part) -> bool {
    part.in_message.is_none()
        && part.role == PartRole::MediaBody
        && part.multipart.as_deref() != Some("multipart/encrypted")
        && part.media_type.starts_with("image/")
        && part.bytes().is_some()
        && contradicted_by(part).is_none()
}

/// The shown HTML parts, read before the parts table (which leaves out the parts they used)
/// and kept until the body reaches them in part order.
pub(crate) struct HtmlRead {
    /// The read of each shown HTML part, by part id.
    bodies: BTreeMap<String, rezzer_html::Body>,
    /// The parts the HTML parts used, each once.
    pub used: BTreeSet<String>,
}

/// Shows the complete text version in place of each shown HTML version a cap cut
/// ([`Shown::fall_back`]): the read of the HTML part is dropped (its blocks, pictures and
/// losses), and one Warning names it, the text parts shown instead and the HTML reader's first
/// word on the cut. The parts it used are used no more: the table lists them and the body
/// places its pictures as any others. A cut HTML part without a text version stays as read.
pub(crate) fn fall_back_cut_html(
    message: &Message,
    shown: &mut Shown,
    html: &mut HtmlRead,
    losses: &mut Vec<Loss>,
) {
    let cut: Vec<String> = html
        .bodies
        .iter()
        .filter(|(_, body)| body.cut)
        .map(|(id, _)| id.clone())
        .collect();
    let mut changed = false;
    for id in cut {
        if !html.bodies.contains_key(&id) {
            continue;
        }
        let Some((text, hidden)) = shown.fall_back(message, &id) else {
            continue;
        };
        changed = true;
        let mut why = None;
        for gone in &hidden {
            if let Some(body) = html.bodies.remove(gone)
                && why.is_none()
            {
                why = body
                    .losses
                    .iter()
                    .find(|l| l.why == LossReason::Limit)
                    .map(|l| l.what.clone());
            }
        }
        let why = why.map_or_else(String::new, |w| format!(" (the HTML reader: {w})"));
        losses.push(loss(
            &format!("body/{id}"),
            format!(
                "the HTML version in part {id} was cut by a limit{why}: the complete text \
                 version in part {} is shown instead, and the HTML version is not read",
                text.join(", ")
            ),
            LossReason::Limit,
            Severity::Warning,
        ));
    }
    if changed {
        html.used = html
            .bodies
            .values()
            .flat_map(|b| b.used_parts.iter().cloned())
            .collect();
    }
}

/// Reads every HTML part [`Shown`] shows through the HTML reader, under the mail's budget.
pub(crate) fn read_html(
    message: &Message,
    shown: &Shown,
    extract: bool,
    budget: &Budget,
) -> HtmlRead {
    let mut out = HtmlRead {
        bodies: BTreeMap::new(),
        used: BTreeSet::new(),
    };
    let html: Vec<&Part> = message
        .parts
        .iter()
        .filter(|p| is_html(p) && shown.shows(p))
        .collect();
    if html.is_empty() {
        return out;
    }
    let resolver = OwnParts::new(message);
    let caps = htmlparts::Caps::default();
    let mut state = BodyState::default();
    for part in html {
        let Some(bytes) = part.bytes() else {
            continue;
        };
        // A part id holds digits and dots only; with the dots as dashes the prefix is
        // `[a-z0-9-]+` ending in `-`, one to one: part 2.1 is `p2-1-`.
        let prefix = format!("p{}-", part.id.replace('.', "-"));
        let loss_prefix = format!("body/{}", part.id);
        // Only a web address is a base. Any other (a `file:` path on the sender's machine)
        // only finds parts: the page reads as if it had no address, so no link and no page
        // fact holds it.
        let location = part.content_location.as_deref();
        let web_base = location.filter(|l| rezzer_model::is_web_address(l.trim()));
        let resolver = PrivateBase {
            inner: &resolver,
            private_base: location.filter(|_| web_base.is_none()),
        };
        let input = BodyInput {
            bytes,
            // The name only breaks a tie towards XHTML by a `.xhtml` file name: a part's file
            // name is the sender's, so none is given.
            name: "",
            transport_charset: transport_charset(part),
            declared_mime: Some(&part.media_type),
            base: web_base,
            resolver: Some(&resolver),
            container: "mail",
            anchor_prefix: &prefix,
            asset_prefix: &prefix,
            loss_prefix: &loss_prefix,
            chrome: Chrome::Off,
            extract_assets: extract,
            caps: &caps,
        };
        let mut body = rezzer_html::read_body(&input, &mut state, budget);
        if web_base.is_none() && !page_has_base(&body.page) {
            let unlinked = unlink_relative(&mut body.blocks);
            if unlinked > 0 {
                body.losses.push(loss(
                    &loss_prefix,
                    format!(
                        "{unlinked} links in HTML part {} are relative, and the mail gives no web \
                         address they are relative to: their text is kept, without the link",
                        part.id
                    ),
                    LossReason::Unsupported,
                    Severity::Info,
                ));
            }
        }
        // A US-ASCII label is not applied, but it is what the transport declared.
        if body.page.declared_encoding.is_none() && input.transport_charset.is_none() {
            body.page.declared_encoding = part
                .charset
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string);
        }
        out.used.extend(body.used_parts.iter().cloned());
        out.bodies.insert(part.id.clone(), body);
    }
    out
}

/// Whether the HTML reader found a base for the page (its own `base href`): relative links
/// are resolved against it.
fn page_has_base(page: &Page) -> bool {
    page.base.as_deref().is_some_and(|b| !b.is_empty())
}

/// Turns every link of `blocks` whose target is relative (no scheme, not `#...` and not an
/// in-page link) into its text, and returns how many it turned (whole-branch review M-8).
/// Without a web address to resolve it, such a target names nothing: under `mail/<key>.md` it
/// would point to a file that is not there. A scheme-relative `//host/...` target names its
/// host and stays. The nesting is bounded by the HTML reader's own nesting cap.
fn unlink_relative(blocks: &mut [Block]) -> u64 {
    let mut n = 0;
    for block in blocks {
        n += match block {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => unlink_relative(blocks),
            Block::Heading { inlines, .. }
            | Block::Paragraph { inlines, .. }
            | Block::Task { inlines, .. } => unlink_inlines(inlines),
            Block::List { items, .. } => items.iter_mut().map(|i| unlink_relative(i)).sum(),
            Block::Table { rows, .. } => rows
                .iter_mut()
                .flatten()
                .map(|c| unlink_inlines(&mut c.inlines))
                .sum(),
            _ => 0,
        };
    }
    n
}

/// [`unlink_relative`] on a list of inlines.
fn unlink_inlines(list: &mut Vec<Inline>) -> u64 {
    if !list.iter().any(|i| matches!(i, Inline::Link { .. })) {
        return 0;
    }
    let mut n = 0;
    for inline in std::mem::take(list) {
        match inline {
            Inline::Link {
                target,
                title,
                internal,
                wiki,
                mut inlines,
            } => {
                n += unlink_inlines(&mut inlines);
                let relative = !internal
                    && !target.starts_with('#')
                    && !target.starts_with("//")
                    && htmlparts::scheme(&target).is_none();
                if relative {
                    n += 1;
                    list.extend(inlines);
                } else {
                    list.push(Inline::Link {
                        target,
                        title,
                        internal,
                        wiki,
                        inlines,
                    });
                }
            }
            other => list.push(other),
        }
    }
    n
}

/// The mail's own parts for an HTML part whose Content-Location is no web address: a relative
/// reference that finds no part as written is looked up once more, resolved against that
/// location (as the MHTML reader does). The resolved form is used for the lookup only, so it
/// reaches no output.
struct PrivateBase<'a> {
    inner: &'a OwnParts<'a>,
    private_base: Option<&'a str>,
}

impl PartResolver for PrivateBase<'_> {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        match (self.inner.resolve(written, resolved), self.private_base) {
            (Err(PartMiss::NotFound), Some(base)) if htmlparts::scheme(written).is_none() => {
                let full = htmlparts::resolve(Some(base), written);
                let full = full.split('#').next().unwrap_or(&full);
                self.inner.resolve(written, full)
            }
            (found, _) => found,
        }
    }
}

/// The `charset` of an HTML part as its transport charset. A US-ASCII label is read as no
/// label, as for a text part ([`ASCII_LABELS`]): senders write it as a default over 8-bit
/// text, so the page's own declaration and the HTML reader's rules decide.
fn transport_charset(part: &Part) -> Option<&str> {
    part.charset
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !ASCII_LABELS.iter().any(|a| a.eq_ignore_ascii_case(l)))
}

/// The parts of the mail itself, for the `cid:` and `Content-Location` references of its HTML:
/// [`MimeResolver`] over the message, limited to the parts with `in_message == None`, so a
/// reference never resolves into a forward's parts. A lookup that finds a forward's part
/// first (the forward comes earlier and holds the same Content-ID or Content-Location) finds
/// the mail's own part with that name when there is one, else nothing.
struct OwnParts<'a> {
    inner: MimeResolver<'a>,
    message: &'a Message,
    /// The forward's part a Content-ID lookup finds first, by its id, to the mail's own part
    /// with that Content-ID.
    by_cid: HashMap<&'a str, &'a Part>,
    /// The same for a Content-Location lookup.
    by_location: HashMap<&'a str, &'a Part>,
}

impl<'a> OwnParts<'a> {
    /// One lookup per Content-ID and Content-Location of the mail's own parts, only when the
    /// mail has a forward: bounded by the parts.
    fn new(message: &'a Message) -> OwnParts<'a> {
        let mut by_cid = HashMap::new();
        let mut by_location = HashMap::new();
        if message.parts.iter().any(|p| p.in_message.is_some()) {
            for part in message.parts.iter().filter(|p| p.in_message.is_none()) {
                let first = part
                    .content_id
                    .as_deref()
                    .and_then(|c| message.by_content_id(c));
                if let Some(found) = first.filter(|f| f.in_message.is_some()) {
                    by_cid.entry(found.id.as_str()).or_insert(part);
                }
                let first = part
                    .content_location
                    .as_deref()
                    .and_then(|l| message.by_location(l));
                if let Some(found) = first.filter(|f| f.in_message.is_some()) {
                    by_location.entry(found.id.as_str()).or_insert(part);
                }
            }
        }
        OwnParts {
            inner: MimeResolver { message },
            message,
            by_cid,
            by_location,
        }
    }
}

impl PartResolver for OwnParts<'_> {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        let found = self
            .message
            .lookup(written, resolved)
            .ok_or(PartMiss::NotFound)?;
        if found.in_message.is_none() {
            return self.inner.resolve(written, resolved);
        }
        // The same test `Message::lookup` makes.
        let cid = written
            .trim()
            .get(..4)
            .is_some_and(|s| s.eq_ignore_ascii_case("cid:"));
        let shadows = if cid { &self.by_cid } else { &self.by_location };
        match shadows.get(found.id.as_str()) {
            Some(own) => part_ref(own),
            None => Err(PartMiss::NotFound),
        }
    }
}

/// A part of the mail itself as [`MimeResolver`] gives it: its bytes, or why it has none.
fn part_ref(part: &Part) -> Result<PartRef<'_>, PartMiss> {
    let Some(bytes) = part.bytes() else {
        let why = match part.cut {
            Some(mimeparts::Cut::Undecodable) => PartCut::Undecodable,
            Some(mimeparts::Cut::NotOpened) => PartCut::NotOpened,
            Some(mimeparts::Cut::HeaderOver) => PartCut::HeaderOver,
            Some(mimeparts::Cut::TooDeep) => PartCut::TooDeep { levels: part.depth },
            Some(mimeparts::Cut::TooLarge) | None => {
                return Err(PartMiss::Cut {
                    size: part.decoded_len,
                    part: part.id.clone(),
                });
            }
        };
        return Err(PartMiss::Unread {
            why,
            part: part.id.clone(),
        });
    };
    Ok(PartRef {
        id: part.id.clone(),
        media_type: part.media_type.clone(),
        charset: part.charset.clone(),
        bytes,
        location: part.content_location.as_deref(),
    })
}

/// The body of the mail: the shown text parts, the HTML parts read by [`read_html`], the
/// inline pictures and the pictures sent as attachments ([`is_attached_picture`]) that the HTML
/// did not place, in part order, with the losses of the body choice, the charsets and the
/// limits. `cite` is the target every outermost quote of a text part names (`mail/<key>` of
/// In-Reply-To), `extract` whether picture bytes go to the blobs. A limit that stops the read
/// stops it for the rest of the body: an HTML part after the stop is not shown, nor are its
/// pictures and losses.
pub(crate) fn read(
    message: &Message,
    shown: &Shown,
    mut html: HtmlRead,
    cite: Option<&str>,
    extract: bool,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) -> BodyRead {
    let mut placed: Vec<&Part> = Vec::new();
    let mut missing: Vec<&Part> = Vec::new();
    for part in &message.parts {
        if shown.shows(part) {
            placed.push(part);
        } else if is_body_part(part) {
            if part.bytes().is_none() {
                missing.push(part);
            }
        } else if (is_inline_picture(part) || is_attached_picture(part) || is_related_picture(part))
            && !html.used.contains(&part.id)
        {
            placed.push(part);
        }
    }
    let mut w = Writer {
        budget,
        cite,
        extract,
        lines_read: 0,
        cid_refs: body_cid_refs(message, shown, losses),
        forwarded: false,
        flattened: false,
        out: BodyRead {
            blocks: Vec::new(),
            assets: Vec::new(),
            blobs: Vec::new(),
            title: None,
            cut: false,
            embedded: Vec::new(),
            fields: Vec::new(),
            graphs: Vec::new(),
            page: None,
            language: None,
        },
        losses,
    };
    for part in placed {
        let Some(bytes) = part.bytes() else {
            continue;
        };
        let read_on = if is_html(part) {
            match html.bodies.remove(&part.id) {
                Some(body) => w.html(&part.id, body),
                None => true,
            }
        } else if shown.shows(part) {
            w.text(part, bytes)
        } else {
            w.picture(part, bytes)
        };
        if !read_on {
            break;
        }
    }
    if shown.is_empty() && !missing.is_empty() {
        w.losses.push(no_readable_body(&missing));
    }
    w.out
}

/// Writes the body: the state that lasts across the parts.
struct Writer<'a, 'b> {
    budget: &'b Budget,
    cite: Option<&'a str>,
    extract: bool,
    /// The lines read so far in the whole body ([`push_paragraphs`]).
    lines_read: usize,
    /// The `[cid:...]` references of the body's text parts, shown or not, at most
    /// [`MAX_CID_REFS`] ([`body_cid_refs`]).
    cid_refs: Vec<String>,
    /// A forward marker line stood in the writer's text: later quotes name no parent.
    forwarded: bool,
    /// The depth limit flattened a deeper quote of the part being read (one loss per part).
    flattened: bool,
    out: BodyRead,
    losses: &'a mut Vec<Loss>,
}

/// The open quote of a run of quoted segments: one block list per level, the outermost first,
/// each level holding its depth guard.
struct OpenQuote<'b> {
    levels: Vec<(Vec<Block>, DepthGuard<'b>)>,
}

impl<'a, 'b> Writer<'a, 'b> {
    /// Reads one text part in place. Returns false when a limit stopped the read.
    fn text(&mut self, part: &Part, bytes: &[u8]) -> bool {
        let text = part_text(part, bytes, self.losses);
        // `segments` is one linear pass over the text, not checked inside: the time is checked
        // before it, and every line again as its paragraphs are built.
        if self.budget.check_time().is_err() {
            self.losses.push(cut_loss("time", &part.id));
            return false;
        }
        self.flattened = false;
        let mut open: Option<OpenQuote<'b>> = None;
        for segment in mailstore::segments(&text) {
            let read_on = match segment {
                // A blank line between quoted lines keeps the quote open: it only parts its
                // paragraphs.
                Segment::Text(t) if open.is_some() && t.trim().is_empty() => true,
                Segment::Text(t) => {
                    self.close(&mut open);
                    let first = self.out.blocks.len();
                    let read_on = self.paragraphs(&t, &part.id, None);
                    if self.out.title.is_none() {
                        self.out.title = self.out.blocks[first..].iter().find_map(title);
                    }
                    if !self.forwarded {
                        self.forwarded = t.lines().any(is_forward_marker);
                    }
                    read_on
                }
                Segment::ReplyHeader(h) => {
                    self.close(&mut open);
                    self.paragraphs(&h, &part.id, None)
                }
                Segment::Quoted { depth, text } => self.quoted(&mut open, depth, &text, &part.id),
            };
            if !read_on {
                self.close(&mut open);
                return false;
            }
        }
        self.close(&mut open);
        true
    }

    /// The paragraphs of `text` added to the innermost level of `open`, or to the body.
    fn paragraphs(&mut self, text: &str, part: &str, open: Option<&mut OpenQuote<'b>>) -> bool {
        let blocks = match open.and_then(|q| q.levels.last_mut()) {
            Some((level, _)) => level,
            None => &mut self.out.blocks,
        };
        push_paragraphs(
            text,
            part,
            self.budget,
            &mut self.lines_read,
            blocks,
            self.losses,
        )
    }

    /// Quoted lines of `depth` into the open quote: the levels deeper than `depth` are closed,
    /// the missing ones opened (a jump from 1 to 3 opens two). A level the depth limit refuses
    /// is not opened: the lines stay at the deepest level open, with one loss per part.
    fn quoted(
        &mut self,
        open: &mut Option<OpenQuote<'b>>,
        depth: u32,
        text: &str,
        part: &str,
    ) -> bool {
        let depth = usize::try_from(depth).unwrap_or(usize::MAX);
        let quote = open.get_or_insert_with(|| OpenQuote { levels: Vec::new() });
        while quote.levels.len() > depth {
            close_level(quote);
        }
        while quote.levels.len() < depth {
            let guard = match self.budget.enter() {
                Ok(guard) => guard,
                Err(_) => {
                    if !self.flattened {
                        self.flattened = true;
                        let kept = match quote.levels.len() {
                            0 => "as plain text with their quote markers removed".to_string(),
                            n => format!("at quote level {n}"),
                        };
                        self.losses.push(loss(
                            &format!("body/{part}"),
                            format!(
                                "quotes in part {part} are nested deeper than the depth limit \
                                 allows: the deeper quoted lines are kept {kept}"
                            ),
                            LossReason::Limit,
                            Severity::Info,
                        ));
                    }
                    break;
                }
            };
            if self.budget.add_elements(QUOTE_ELEMENTS).is_err() {
                self.losses.push(cut_loss("element", part));
                return false;
            }
            quote.levels.push((Vec::new(), guard));
        }
        if quote.levels.is_empty() {
            // Not even the first level is allowed: the lines stay text of the body.
            *open = None;
            return self.paragraphs(text, part, None);
        }
        self.paragraphs(text, part, open.as_mut())
    }

    /// Closes the open quote: its outermost level becomes one quote block of the body, which
    /// names the parent unless a forward marker stood before it.
    fn close(&mut self, open: &mut Option<OpenQuote<'b>>) {
        let Some(mut quote) = open.take() else {
            return;
        };
        while quote.levels.len() > 1 {
            close_level(&mut quote);
        }
        // A quote whose lines a limit refused is not written empty.
        if let Some((blocks, _guard)) = quote.levels.pop().filter(|(b, _)| !b.is_empty()) {
            self.out.blocks.push(Block::Quote {
                blocks,
                cite: self.cite.filter(|_| !self.forwarded).map(str::to_string),
                kind: None,
                anchor: None,
            });
        }
    }

    /// One HTML part, read by [`read_html`], in place: its blocks, pictures, losses and
    /// facts. Its elements were charged when it was read. The page facts of the first HTML
    /// part are the document's, with the counts of every HTML part added. A later part's other
    /// page facts are not kept; one Info loss names what it had. Its structured data goes
    /// with its entities graph: a graph is never kept without the entities it indexes.
    fn html(&mut self, part: &str, mut body: rezzer_html::Body) -> bool {
        let header = outlook_header(&body.blocks);
        // The header block and the history after it are not the writer's words.
        let own = header.map_or(body.blocks.len(), |(start, _)| start);
        if self.out.title.is_none() {
            self.out.title = body.blocks[..own].iter().find_map(title);
        }
        if let Some((_, end)) = header {
            self.quote_history(part, &mut body.blocks, own, end);
        }
        self.cite_html_quotes(&mut body.blocks);
        self.out.blocks.extend(body.blocks);
        self.out.assets.extend(body.assets);
        self.out.blobs.extend(body.blobs);
        self.losses.extend(body.losses);
        self.out.embedded.extend(body.embedded);
        self.out.fields.extend(body.fields);
        self.out.cut |= body.cut;
        let Some(first) = self.out.page.as_mut() else {
            self.out.language = page_language(&body.props, &body.page.parser);
            self.out.page = Some(body.page);
            self.out.graphs.extend(body.graphs);
            return true;
        };
        let page = body.page;
        add_counts(&mut first.counts, &page.counts);
        let mut dropped = dropped_page_facts(&page);
        for graph in body.graphs {
            if graph.id == ENTITY_GRAPH {
                // Dropped with the page's entities, which `dropped_page_facts` names.
                continue;
            }
            if self.out.graphs.iter().any(|g| g.id == graph.id) {
                if !dropped.contains(&"graphs") {
                    dropped.push("graphs");
                }
            } else {
                self.out.graphs.push(graph);
            }
        }
        if !dropped.is_empty() {
            self.losses.push(loss(
                &format!("body/{part}"),
                format!(
                    "the page facts of HTML part {part} ({}) are not kept: the document keeps \
                     those of the first HTML part, with the counts of every part added",
                    dropped.join(", ")
                ),
                LossReason::Unsupported,
                Severity::Info,
            ));
        }
        true
    }

    /// Names the parent on every outermost quote of an HTML part that mail programs mark as
    /// quoted mail (`blockquote type="cite"`, [`QuoteKind::Cite`]), as a text quote names it.
    /// A quote inside it quotes a mail further back and names nothing. A quote whose HTML
    /// already names a source keeps it. After a paragraph with a forward marker line, a quote
    /// is the forwarded mail: it names nothing, nor does any later quote of the body. The
    /// nesting is bounded by the HTML reader's own nesting cap.
    fn cite_html_quotes(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            match block {
                Block::Paragraph { inlines, .. } if !self.forwarded => {
                    self.forwarded = paragraph_lines(inlines, usize::MAX, FORWARD_LINE_CHARS)
                        .iter()
                        .any(|(line, _)| is_forward_marker(line));
                }
                Block::Section { blocks, .. } => self.cite_html_quotes(blocks),
                Block::Quote {
                    kind: Some(QuoteKind::Cite),
                    cite: cite @ None,
                    ..
                } => *cite = self.cite.filter(|_| !self.forwarded).map(str::to_string),
                _ => {}
            }
        }
    }

    /// The blocks after the Outlook header block `blocks[start..=end]` of HTML part `part`
    /// become one quote, as the text rule quotes the lines after the block. The quote names
    /// the parent unless a forward marker line stood before it, in the text so far or in the
    /// paragraphs before the header. A quote the limits do not allow leaves the blocks as they
    /// are, with an Info loss.
    fn quote_history(&mut self, part: &str, blocks: &mut Vec<Block>, start: usize, end: usize) {
        if end + 1 >= blocks.len() {
            return;
        }
        let marker = blocks[..start].iter().any(|b| match b {
            Block::Paragraph { inlines, .. } => {
                paragraph_lines(inlines, usize::MAX, FORWARD_LINE_CHARS)
                    .iter()
                    .any(|(line, _)| is_forward_marker(line))
            }
            _ => false,
        });
        if marker {
            self.forwarded = true;
        }
        let allowed = match self.budget.enter() {
            Ok(guard) => self
                .budget
                .add_elements(QUOTE_ELEMENTS)
                .is_ok()
                .then_some(guard),
            Err(_) => None,
        };
        let Some(_guard) = allowed else {
            self.losses.push(loss(
                &format!("body/{part}"),
                format!(
                    "the quoted history after the Outlook header in part {part} is not marked                      as a quote: the limits allow no more quote levels or elements"
                ),
                LossReason::Limit,
                Severity::Info,
            ));
            return;
        };
        let history: Vec<Block> = blocks.drain(end + 1..).collect();
        blocks.push(Block::Quote {
            blocks: history,
            cite: self.cite.filter(|_| !self.forwarded).map(str::to_string),
            kind: None,
            anchor: None,
        });
    }

    /// One inline picture in place: an asset that needs vision and its media block. Returns
    /// false when the element limit stopped the read.
    fn picture(&mut self, part: &Part, bytes: &[u8]) -> bool {
        if self.budget.add_elements(PICTURE_ELEMENTS).is_err() {
            let id = &part.id;
            self.losses.push(loss(
                &format!("body/{id}"),
                format!(
                    "the body is cut by the element limit at the picture in part {id}: the \
                     picture and the rest of the body are not read"
                ),
                LossReason::Limit,
                Severity::Warning,
            ));
            return false;
        }
        // A part id holds digits and dots only; with the dots as dashes the id is a safe file
        // name stem (`[a-z0-9-]`), one to one: part 2.2 is `mail-2-2`.
        let id = format!("mail-{}", part.id.replace('.', "-"));
        // The picture type of the bytes, found once, by the pipeline's rule. Bytes of another
        // picture type than the declared one take their own type, with a note. Bytes Rezzer
        // cannot confirm keep the declared type, with a note (the write names them `.bin`).
        let found = picture_type(part);
        let note = match found {
            Some(found) if !declared_as(&part.media_type, found) => Some((
                format!(
                    "part {} is declared {}, but its bytes are {found}: it is shown as {found}",
                    part.id, part.media_type
                ),
                LossReason::Damaged,
            )),
            Some(_) => None,
            None => Some((
                format!(
                    "part {} is declared {}, but Rezzer cannot confirm the type from its bytes: \
                     it is listed for vision as declared",
                    part.id, part.media_type
                ),
                LossReason::Uncertain,
            )),
        };
        if let Some((what, why)) = note {
            self.losses.push(loss(
                &format!("part/{}", part.id),
                what,
                why,
                Severity::Info,
            ));
        }
        // A text part names it by `[cid:...]`: the picture goes after the text, not at the
        // reference, and a note says so.
        if is_related_picture(part)
            && let Some(cid) = part.content_id.as_deref()
            && let Some(named) = self
                .cid_refs
                .iter()
                .find(|r| mimeparts::cid_matches(r, cid))
        {
            self.losses.push(loss(
                &format!("part/{}", part.id),
                format!(
                    "the text names part {} by [{named}]: its picture is placed after the \
                     text, not at the reference",
                    part.id
                ),
                LossReason::Unsupported,
                Severity::Info,
            ));
        }
        self.out.assets.push(Asset {
            id: id.clone(),
            path: None,
            sha256: sha256_hex(bytes),
            mime: found.unwrap_or(&part.media_type).to_string(),
            caption: part.filename.clone(),
            alt: None,
            needs_vision: true,
            codes: Vec::new(),
            code_unread: false,
            shows: None,
            vision_note: None,
        });
        self.out.blocks.push(Block::Media {
            asset: id.clone(),
            alt: None,
            anchor: None,
        });
        if self.extract {
            self.out.blobs.push(Blob {
                asset: id,
                bytes: bytes.to_vec(),
            });
        }
        true
    }
}

/// The language an HTML part gives, by the HTML reader's rule for a page: `xml:lang` when the
/// page was parsed as XML, else `lang` on the root element, else the first tag of
/// `meta http-equiv=Content-Language` (whole-branch review M-6).
fn page_language(props: &rezzer_html::PageProps, parser: &str) -> Option<String> {
    props
        .xml_lang
        .clone()
        .filter(|_| parser == "xml")
        .or_else(|| props.lang.clone())
        .or_else(|| props.content_language.clone())
}

/// The most characters of a paragraph line [`outlook_header`] looks at. A label and its colon
/// are at most 12 characters (`Enviado el :`), and the label rule looks only at the start of
/// a line; a line is also blank or not by its first characters in any real header. 256 keeps
/// the work on a long paragraph small while every label fits many times over.
const OUTLOOK_LINE_CHARS: usize = 256;

/// The most characters of a line a forward marker is looked for in. The longest marker with
/// its fences is under 100 characters; a longer line is prose, never a marker.
const FORWARD_LINE_CHARS: usize = 256;

/// The lines of a paragraph: its text split at its line breaks, at most `max_lines` lines of
/// at most `max_chars` characters each, each with whether it ends the paragraph (only blank
/// lines after it, as a trailing `<br>` gives). Text, code and link texts count; pictures and
/// marks do not.
fn paragraph_lines(inlines: &[Inline], max_lines: usize, max_chars: usize) -> Vec<(String, bool)> {
    let mut lines: Vec<(String, usize)> = vec![(String::new(), 0)];
    let mut stack: Vec<std::slice::Iter<'_, Inline>> = vec![inlines.iter()];
    // A line break past the last line looked at: what follows is not known, so no line
    // looked at ends the paragraph.
    let mut cut = false;
    while let Some(top) = stack.last_mut() {
        let Some(inline) = top.next() else {
            stack.pop();
            continue;
        };
        let text = match inline {
            Inline::LineBreak => {
                if lines.len() >= max_lines {
                    cut = true;
                    break;
                }
                lines.push((String::new(), 0));
                continue;
            }
            Inline::Link { inlines, .. } => {
                stack.push(inlines.iter());
                continue;
            }
            Inline::Text { text, .. } | Inline::Code { text } => text.as_str(),
            _ => continue,
        };
        let (line, chars) = lines.last_mut().expect("a line");
        for c in text.chars() {
            if *chars >= max_chars {
                break;
            }
            line.push(c);
            *chars += 1;
        }
    }
    let last = lines
        .iter()
        .rposition(|(line, _)| !line.trim().is_empty())
        .unwrap_or(0);
    lines
        .into_iter()
        .enumerate()
        .map(|(i, (line, _))| (line, !cut && i >= last))
        .collect()
}

/// The Outlook header block among the top-level paragraphs of an HTML body, as block indexes
/// `(first, last)`: a paragraph whose first line starts with a `From:` label, and the lines of
/// it and of the paragraphs right after it make an Outlook block by the text rule
/// ([`mailstore::outlook_block`]) that ends at the end of a paragraph. A paragraph boundary
/// counts as a line break, not as a blank line (Outlook writes each label in a paragraph of
/// its own, or all in one with line breaks). The first block found is the one; none when the
/// evidence ends inside a paragraph or no paragraph qualifies. Each paragraph's first line is
/// looked at once, and at most [`mailstore::OUTLOOK_LABEL_WINDOW`] more lines after a `From:`
/// line, each cut at [`OUTLOOK_LINE_CHARS`]: the work is linear in the blocks.
fn outlook_header(blocks: &[Block]) -> Option<(usize, usize)> {
    let window = mailstore::OUTLOOK_LABEL_WINDOW + 1;
    fn paragraph(b: &Block) -> Option<&[Inline]> {
        match b {
            Block::Paragraph { inlines, .. } => Some(inlines.as_slice()),
            _ => None,
        }
    }
    for (start, block) in blocks.iter().enumerate() {
        let Some(inlines) = paragraph(block) else {
            continue;
        };
        let first = paragraph_lines(inlines, 1, OUTLOOK_LINE_CHARS);
        if !first
            .first()
            .is_some_and(|(line, _)| mailstore::opens_outlook_block(line))
        {
            continue;
        }
        // The lines of this paragraph and the ones right after it, each with its block and
        // whether it ends that block.
        let mut lines: Vec<(String, usize, bool)> = Vec::new();
        for (at, b) in blocks.iter().enumerate().skip(start) {
            let Some(inlines) = paragraph(b) else {
                break;
            };
            let room = window - lines.len();
            for (line, last) in paragraph_lines(inlines, room, OUTLOOK_LINE_CHARS) {
                lines.push((line, at, last));
            }
            if lines.len() >= window {
                break;
            }
        }
        let texts: Vec<&str> = lines.iter().map(|(l, _, _)| l.as_str()).collect();
        let Some(end) = mailstore::outlook_block(&texts) else {
            continue;
        };
        let (_, block_end, ends_block) = &lines[end];
        return ends_block.then_some((start, *block_end));
    }
    None
}

/// Closes the innermost level of `quote` into a quote block of the level around it. The
/// callers keep the outermost level ([`Writer::close`] closes it). A level whose lines a limit
/// refused is not written empty.
fn close_level(quote: &mut OpenQuote<'_>) {
    debug_assert!(
        quote.levels.len() >= 2,
        "the outermost level is closed by `close`"
    );
    if let Some((blocks, _guard)) = quote.levels.pop()
        && !blocks.is_empty()
        && let Some((outer, _)) = quote.levels.last_mut()
    {
        outer.push(Block::Quote {
            blocks,
            cite: None,
            kind: None,
            anchor: None,
        });
    }
}

/// The id of the HTML reader's graph of the entities of a page's structured data (spec
/// 19.3; `rezzer-html` keeps the constant private). It indexes the page's `entities`.
const ENTITY_GRAPH: &str = "entities";

/// Adds the counts of a later HTML part to the document's: every number, and each custom
/// element name (a name met again adds to its count).
fn add_counts(to: &mut PageCounts, from: &PageCounts) {
    to.scripts += from.scripts;
    to.data_blocks += from.data_blocks;
    to.handlers += from.handlers;
    to.comments += from.comments;
    to.templates += from.templates;
    to.frames += from.frames;
    to.tracking_pixels += from.tracking_pixels;
    to.spacers += from.spacers;
    to.withheld += from.withheld;
    for (name, n) in &from.custom_elements {
        match to.custom_elements.iter_mut().find(|(m, _)| m == name) {
            Some((_, count)) => *count += n,
            None => to.custom_elements.push((name.clone(), *n)),
        }
    }
}

/// The page facts of a later HTML part that the document does not keep, by kind, in a fixed
/// order. The counts are not among them: they are added.
fn dropped_page_facts(page: &Page) -> Vec<&'static str> {
    [
        ("title", page.title.is_some()),
        ("meta", !page.meta.is_empty()),
        ("open graph", !page.open_graph.is_empty()),
        ("twitter card", !page.twitter.is_empty()),
        ("canonical address", page.canonical.is_some()),
        ("refresh", page.refresh.is_some()),
        ("head links", !page.links.is_empty()),
        ("dates", !page.dates.is_empty()),
        (
            "structured data",
            !page.entities.is_empty() || !page.json_ld_raw.is_empty(),
        ),
        ("regions", !page.landmarks.is_empty()),
        (
            "link list",
            !page.link_list.is_empty() || page.more_links > 0,
        ),
        ("table notes", !page.tables.is_empty()),
        ("picture notes", !page.pictures.is_empty()),
    ]
    .into_iter()
    .filter_map(|(kind, has)| has.then_some(kind))
    .collect()
}

/// The most `[cid:...]` references of the text parts kept for the notes of the pictures they
/// name. 256: a mail names a few pictures in its text; the cap keeps the comparison of each
/// picture against the references bounded. Past it one Info loss says so, and a picture
/// named only past it is still placed, without its note.
const MAX_CID_REFS: usize = 256;

/// The `[cid:...]` references in the transfer-decoded bytes `text` (the form mail programs
/// write for an inline picture in the text version), each as `cid:...`, added to `refs` up to
/// [`MAX_CID_REFS`]. One pass. The bytes are searched as they are, without the charset: the
/// form is ASCII, which every charset a mail's text uses keeps (a UTF-16 text gives no
/// reference, so its pictures get no note). Returns false when a reference past the cap was
/// left out.
fn cid_refs(text: &[u8], refs: &mut Vec<String>) -> bool {
    let mut rest = text;
    loop {
        let Some(at) = find(rest, b"[cid:") else {
            return true;
        };
        rest = &rest[at + 1..];
        // A reference has no white space and ends at the first `]`.
        match rest
            .iter()
            .position(|&c| c == b']' || c.is_ascii_whitespace())
        {
            Some(end) if rest[end] == b']' => {
                if refs.len() == MAX_CID_REFS {
                    return false;
                }
                refs.push(String::from_utf8_lossy(&rest[..end]).into_owned());
                rest = &rest[end..];
            }
            Some(end) => rest = &rest[end..],
            None => return true,
        }
    }
}

/// The start of the first `needle` in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The `[cid:...]` references of every text part of the mail's body, shown or a version not
/// shown (a picture a hidden text version names still gets its note), with one Info loss when
/// the cap left some out.
fn body_cid_refs(message: &Message, shown: &Shown, losses: &mut Vec<Loss>) -> Vec<String> {
    let mut refs = Vec::new();
    for part in message
        .parts
        .iter()
        .filter(|p| !is_html(p) && (shown.shows(p) || shown.is_version(p)))
    {
        let Some(bytes) = part.bytes() else {
            continue;
        };
        if !cid_refs(bytes, &mut refs) {
            losses.push(loss(
                "body",
                format!(
                    "the text names more than {MAX_CID_REFS} parts by [cid:...]: a picture \
                     named only past them is placed after the text without a note"
                ),
                LossReason::Limit,
                Severity::Info,
            ));
            break;
        }
    }
    refs
}

/// `line` is a forward marker line: one of [`FORWARD_MARKERS`] as the whole line, case
/// folded, with white space around it, the client's dashes on either side and a trailing colon
/// (Apple Mail in French writes a no-break space before it) allowed.
fn is_forward_marker(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_suffix(':').map_or(line, str::trim_end);
    let core = line.trim_matches('-').trim();
    // No marker is longer: a long line is prose, and is not lowercased.
    let longest = FORWARD_MARKERS.iter().map(|m| m.len()).max().unwrap_or(0);
    core.len() <= longest && FORWARD_MARKERS.contains(&core.to_lowercase().as_str())
}

/// `end` moved back to the start of the extended grapheme cluster (UAX #29) it falls in, so
/// `text[..end]` never ends inside one (an emoji sequence, a flag, a tag sequence, Hangul jamo,
/// an Indic conjunct). `text` holds the character at `end`, which decides the boundary there.
fn cluster_end(text: &str, end: usize) -> usize {
    text.grapheme_indices(true)
        .map(|(at, _)| at)
        .take_while(|&at| at <= end)
        .last()
        .unwrap_or(0)
}

/// The title a paragraph gives: its lines joined, runs of white space as one space, cut to
/// [`TITLE_CHARS`] characters at the last word boundary (a first word longer than that is cut
/// inside it, never inside a grapheme cluster). Forward marker lines and lines without a
/// letter (rules, `----------`) are left out. `None` for a block that is not a paragraph or
/// gives no text. At most `TITLE_CHARS + 1` characters are collected, so a long paragraph is
/// not copied.
fn title(block: &Block) -> Option<String> {
    let Block::Paragraph { inlines, .. } = block else {
        return None;
    };
    let mut text = String::new();
    let mut chars = 0usize;
    'lines: for inline in inlines {
        let Inline::Text { text: line, .. } = inline else {
            continue;
        };
        if is_forward_marker(line) || !line.chars().any(char::is_alphabetic) {
            continue;
        }
        for word in line.split_whitespace() {
            if chars > 0 {
                text.push(' ');
                chars += 1;
            }
            for c in word.chars() {
                if chars > TITLE_CHARS {
                    break 'lines;
                }
                text.push(c);
                chars += 1;
            }
            if chars > TITLE_CHARS {
                break 'lines;
            }
        }
    }
    let cut = match text.char_indices().nth(TITLE_CHARS) {
        None => text.as_str(),
        // The next character starts a new word: the first TITLE_CHARS end at a boundary.
        Some((end, ' ')) => &text[..end],
        Some((end, _)) => {
            let head = &text[..end];
            match head.rfind(' ') {
                Some(at) => &head[..at],
                None => &text[..cluster_end(&text, end)],
            }
        }
    };
    (!cut.is_empty()).then(|| cut.to_string())
}

/// The loss of a body read stopped by `limit` in `part`.
fn cut_loss(limit: &str, part: &str) -> Loss {
    loss(
        &format!("body/{part}"),
        format!(
            "the body text is cut by the {limit} limit in part {part}: the rest of the body is \
             not read"
        ),
        LossReason::Limit,
        Severity::Warning,
    )
}

/// The loss of a mail whose body parts all have no bytes.
fn no_readable_body(missing: &[&Part]) -> Loss {
    let ids: Vec<&str> = missing.iter().map(|p| p.id.as_str()).collect();
    let named = match ids.as_slice() {
        [one] => format!("part {one} has"),
        many => format!("parts {} have", many.join(", ")),
    };
    loss(
        "body",
        format!(
            "no readable body: {named} no bytes (cut by a limit, or in a transfer encoding \
             that is not known)"
        ),
        LossReason::Damaged,
        Severity::Warning,
    )
}

/// The text of a body part: decoded by its charset, line ends as LF, `format=flowed` lines
/// joined.
fn part_text(part: &Part, bytes: &[u8], losses: &mut Vec<Loss>) -> String {
    let text = decode(part, bytes, losses);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let param = |name: &str| {
        part.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.trim())
    };
    if param("format").is_some_and(|v| v.eq_ignore_ascii_case("flowed")) {
        let delsp = param("delsp").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        unflow(&text, delsp)
    } else {
        text
    }
}

/// The bytes of a body part as text, by its `charset`. No charset (or US-ASCII): UTF-8 when
/// the bytes are valid UTF-8, else Windows-1252 with an Info loss (the usual 8-bit charset of
/// mails without a label; the read is a guess). A label mail-parser knows (its full set:
/// the WHATWG encodings, UTF-7 and the others, through [`mimeparts::decode_charset`]):
/// decoded by it, a Damaged loss when bytes were not valid there, a byte order mark dropped. A
/// label it does not know (or one WHATWG maps to the replacement encoding): read as UTF-8 with
/// replacement characters and a Damaged loss naming the part and the label.
fn decode(part: &Part, bytes: &[u8], losses: &mut Vec<Loss>) -> String {
    let at = format!("part/{}", part.id);
    let id = &part.id;
    let label = part
        .charset
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty());
    let ascii = label.is_none_or(|l| ASCII_LABELS.iter().any(|a| a.eq_ignore_ascii_case(l)));
    if ascii {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_string();
        }
        let named = match label {
            Some(l) => format!("names the charset {} but", shown_label(l)),
            None => "names no charset and".to_string(),
        };
        losses.push(loss(
            &at,
            format!("part {id} {named} is not UTF-8: read as Windows-1252"),
            LossReason::Uncertain,
            Severity::Info,
        ));
        return mimeparts::decode_charset("windows-1252", bytes)
            .map(|(text, _)| text)
            .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned());
    }
    let label = label.unwrap_or_default();
    match mimeparts::decode_charset(label, bytes) {
        Some((text, malformed)) => {
            if malformed {
                losses.push(loss(
                    &at,
                    format!(
                        "part {id} holds bytes that are not valid in its charset {}: they are \
                         read as replacement characters",
                        shown_label(label)
                    ),
                    LossReason::Damaged,
                    Severity::Info,
                ));
            }
            match text.strip_prefix('\u{FEFF}') {
                Some(rest) => rest.to_string(),
                None => text,
            }
        }
        None => {
            losses.push(loss(
                &at,
                format!(
                    "part {id} names the charset {}, which is not known: read as UTF-8 with \
                     replacement characters",
                    shown_label(label)
                ),
                LossReason::Damaged,
                Severity::Info,
            ));
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

/// `label` cut to [`MAX_LABEL_CHARS`] characters, with `...` when cut.
fn shown_label(label: &str) -> String {
    match label.char_indices().nth(MAX_LABEL_CHARS) {
        Some((end, _)) => format!("{}...", &label[..end]),
        None => label.to_string(),
    }
}

/// Joins the lines of `format=flowed` text (RFC 3676 section 4): a line that ends in a space
/// is soft broken and joins the next line of the same quote depth; one leading space (space
/// stuffing) is removed; with `delsp` the space of a soft break is deleted. A flowed line
/// followed by a line of another quote depth ends there (section 4.5), and the signature
/// separator `-- ` is never flowed (section 4.3). Quoted lines are written back with their
/// depth as `>` marks and one space.
fn unflow(text: &str, delsp: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    // The quote depth and the text of a paragraph whose last line was flowed.
    let mut open: Option<(usize, String)> = None;
    let line_of = |depth: usize, content: &str| {
        if depth == 0 {
            content.to_string()
        } else if content.is_empty() {
            ">".repeat(depth)
        } else {
            format!("{} {content}", ">".repeat(depth))
        }
    };
    for raw in text.split('\n') {
        let depth = raw.bytes().take_while(|&b| b == b'>').count();
        let rest = &raw[depth..];
        let content = rest.strip_prefix(' ').unwrap_or(rest);
        let signature = content == "-- ";
        if signature {
            // Neither fixed nor flowed (section 4.3): it ends an open paragraph of any depth
            // and is never joined to it.
            if let Some((d, acc)) = open.take() {
                out.push(line_of(d, &acc));
            }
            out.push(line_of(depth, content));
            continue;
        }
        let flowed = content.ends_with(' ');
        if let Some((d, acc)) = open.take_if(|(d, _)| *d != depth) {
            out.push(line_of(d, &acc));
        }
        let piece = if flowed && delsp {
            &content[..content.len() - 1]
        } else {
            content
        };
        let mut acc = open.take().map(|(_, acc)| acc).unwrap_or_default();
        acc.push_str(piece);
        if flowed {
            open = Some((depth, acc));
        } else {
            out.push(line_of(depth, &acc));
        }
    }
    if let Some((d, acc)) = open {
        out.push(line_of(d, &acc));
    }
    out.join("\n")
}

/// Adds the paragraphs of `text` (split at blank lines, lines kept apart by hard line breaks)
/// within the element and text limits and the time. Each line is charged as it is read (its
/// elements, and the paragraph's text up to it), so a refused line ends the read at once and
/// the lines before it are kept; the time is checked every [`CHECK_LINES`] lines, blank ones
/// included (`count` counts the lines of the whole body). Returns false when a limit stopped the read, with a
/// Warning loss at `body/<part id>`.
fn push_paragraphs(
    text: &str,
    part: &str,
    budget: &Budget,
    count: &mut usize,
    blocks: &mut Vec<Block>,
    losses: &mut Vec<Loss>,
) -> bool {
    let flush = |lines: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if lines.is_empty() {
            return;
        }
        let mut inlines = Vec::with_capacity(lines.len() * 2);
        for (i, line) in lines.drain(..).enumerate() {
            if i > 0 {
                inlines.push(Inline::LineBreak);
            }
            inlines.push(Inline::plain(line));
        }
        blocks.push(Block::paragraph(inlines));
    };
    let mut lines: Vec<&str> = Vec::new();
    // The text bytes of the paragraph in `lines`, line breaks included.
    let mut paragraph_bytes = 0usize;
    let mut stop: Option<&str> = None;
    for line in text.split('\n') {
        // Every line is a work step, a blank one too, so a part of only blank lines reaches
        // the time check.
        *count += 1;
        if count.is_multiple_of(CHECK_LINES) && budget.check_time().is_err() {
            stop = Some("time");
            break;
        }
        if line.trim().is_empty() {
            flush(&mut lines, blocks);
            paragraph_bytes = 0;
            continue;
        }
        if budget.add_elements(LINE_ELEMENTS).is_err() {
            stop = Some("element");
            break;
        }
        let bytes = paragraph_bytes + usize::from(!lines.is_empty()) + line.len();
        if budget.charge_text(bytes).is_err() {
            stop = Some("text");
            break;
        }
        paragraph_bytes = bytes;
        lines.push(line);
    }
    flush(&mut lines, blocks);
    match stop {
        None => true,
        Some(limit) => {
            losses.push(cut_loss(limit, part));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unflow_keeps_fixed_lines() {
        assert_eq!(unflow("a\nb", false), "a\nb");
        assert_eq!(unflow("a \nb", false), "a b");
        assert_eq!(unflow("a \nb", true), "ab");
        assert_eq!(unflow("> a \n>> b", false), "> a \n>> b");
        assert_eq!(unflow("-- \nAnn", false), "-- \nAnn");
        assert_eq!(unflow("end ", false), "end ");
        assert_eq!(unflow("regards \n-- \nAnn", false), "regards \n-- \nAnn");
        assert_eq!(unflow("> soft \n> -- \n> Bo", true), "> soft\n> -- \n> Bo");
    }

    #[test]
    fn addresses_write_groups_and_unread_items() {
        let item = |name: Option<&str>, address: Option<&str>, group: Option<&str>| MailAddress {
            name: name.map(str::to_string),
            address: address.map(str::to_string),
            group: group.map(str::to_string),
        };
        assert_eq!(
            addresses(&[
                item(Some("A, B"), Some("a@example.com"), None),
                item(None, Some("b@example.com"), Some("Team")),
                item(Some("C"), Some("c@example.com"), Some("Team")),
                item(Some("just words"), None, None),
                item(None, None, Some("Empty")),
            ]),
            "\"A, B\" <a@example.com>, Team: b@example.com, C <c@example.com>; just words, \
             Empty: ;"
        );
    }

    /// Marker lines as the clients write them, and prose that holds the same words. Only the
    /// Apple Mail lines in German, French, Spanish and Dutch were checked against real mails
    /// (task 10b-2 review); the others are the client forms as known, with no sample yet.
    #[test]
    fn forward_markers_are_whole_lines() {
        for line in [
            "---------- Forwarded message ---------",
            "-------- Forwarded Message --------",
            "Begin forwarded message:",
            "  Begin forwarded message:  ",
            "---------- Weitergeleitete Nachricht ---------",
            "Anfang der weitergeleiteten Nachricht:",
            "-------- Message transféré --------",
            "Début du message réexpédié :",
            "Début du message réexpédié\u{a0}:",
            "---------- Mensaje reenviado ---------",
            "Inicio del mensaje reenviado:",
            "---------- Messaggio inoltrato ---------",
            "Inizio messaggio inoltrato:",
            "---------- Doorgestuurd bericht ---------",
            "Begin doorgestuurd bericht:",
        ] {
            assert!(is_forward_marker(line), "{line:?}");
        }
        for line in [
            "Thanks for the forwarded messages yesterday.",
            "Danke für die weitergeleitete Nachricht.",
            "I read the forwarded message: fine.",
            "Here is the forwarded message:",
            "-----Original Message-----",
            "-------- Original Message --------",
            "----------",
            "",
        ] {
            assert!(!is_forward_marker(line), "{line:?}");
        }
    }

    #[test]
    fn cid_refs_are_bracketed_and_capped() {
        let mut refs = Vec::new();
        assert!(cid_refs(
            b"a [cid:x@y] b [cid:no end [cid:z@w]] [cid:sp ace] [cid:open",
            &mut refs
        ));
        assert_eq!(refs, vec!["cid:x@y".to_string(), "cid:z@w".to_string()]);
        // Exactly at the cap: nothing left out.
        let mut refs = Vec::new();
        assert!(cid_refs(
            "[cid:a@b] ".repeat(MAX_CID_REFS).as_bytes(),
            &mut refs
        ));
        assert_eq!(refs.len(), MAX_CID_REFS);
        // One more: cut, and said.
        let mut refs = Vec::new();
        assert!(!cid_refs(
            "[cid:a@b] ".repeat(MAX_CID_REFS + 1).as_bytes(),
            &mut refs
        ));
        assert_eq!(refs.len(), MAX_CID_REFS);
    }

    #[test]
    fn long_labels_are_cut() {
        let label = "x".repeat(100);
        assert_eq!(shown_label(&label), format!("{}...", "x".repeat(64)));
        assert_eq!(shown_label("utf-8"), "utf-8");
    }
}
