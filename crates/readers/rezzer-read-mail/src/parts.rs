// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parts of a mail: the caps of its MIME parse, the parts table, the parts read as
//! documents of their own (attachments and forwards), and the losses of every problem the
//! parse names.
//!
//! Scope: the read of a mail lists and derives only the parts of the mail itself
//! (`in_message == None`), a forwarded mail (`message/rfc822`) included as one part. The parts
//! inside a forward belong to the forward's own read, and so do the problems the parse names
//! for them: the outer read never shows a part of a forward, and never reports its damage
//! twice. This is the only place that derives parts.

use std::collections::{BTreeMap, BTreeSet};

use mailstore::{attachment_key, is_key_safe};
use mimeparts::{Caps, Message, Part, PartRole, Problem};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Cell, DocLink, Inline, Loss, LossReason, MailAttachment, MailRef, Severity,
};
use sha2::{Digest, Sha256};

use crate::envelope::{forward_key, header_loss, loss};
use crate::{DerivedKind, DerivedPart, MAIL_MIME_DEPTH, MessageContext, PartialError};

/// The loss of text a multipart holds outside its parts (RFC 2046 section 5.1.1) that may be
/// damage, named by `mimeparts`: an epilogue that is more than white space, or a preamble
/// that looks like structure.
pub(crate) const OUTSIDE: &str = "text outside the parts was not read";

/// The loss of the note in a multipart's preamble (the usual note for readers without MIME),
/// named by `mimeparts` as a [`Problem::PreambleNote`]: no damage, but not read.
pub(crate) const PREAMBLE_NOTE: &str =
    "the note before the first part (for mail programs without MIME) was not read";

/// The type cell of a part with a `Content-*` field past the cut of its header block
/// (`Part::content_cut`): the `Content-Type` may lie past the cut, so the type `mimeparts`
/// gives (the RFC 2045 default for an absent field) says nothing.
const UNKNOWN_TYPE: &str = "unknown (header cut)";

/// The loss of an encrypted part or body.
pub(crate) const ENCRYPTED: &str = "encrypted body (S/MIME or PGP), not decrypted";

/// The caps of the MIME parse of one mail: the largest part is the per-unit limit
/// (`Limits::max_file_bytes`), the nesting is [`MAIL_MIME_DEPTH`], every other cap is the
/// `mimeparts` default (their reasons are on [`Caps`]).
pub(crate) fn caps(limits: &Limits) -> Caps {
    Caps {
        max_part_bytes: limits.max_file_bytes,
        max_depth: MAIL_MIME_DEPTH,
        ..Caps::default()
    }
}

/// What the parts of a mail give its read.
#[derive(Debug, Default)]
pub(crate) struct PartsRead {
    /// The parts table (role `parts`), when a part is listed.
    pub table: Option<Block>,
    pub attachments: Vec<MailAttachment>,
    pub forwards: Vec<MailRef>,
    /// `has_attachment` links, each target once, in part order.
    pub links: Vec<DocLink>,
    /// The parts read as documents of their own, each key once, in part order.
    pub derived: Vec<DerivedPart>,
}

/// Whether `part` is in the read's scope: a part of the mail itself, not of a forward.
fn in_scope(part: &Part) -> bool {
    part.in_message.is_none()
}

/// Whether `part` is a forwarded mail.
fn is_forward(part: &Part) -> bool {
    matches!(
        part.media_type.as_str(),
        "message/rfc822" | "message/global"
    )
}

/// Whether `part` is a body part: a text or HTML part in the body lists of its message
/// (RFC 8621 section 4.1.4, as `mimeparts` gives them) of the mail itself, with or without
/// bytes. A part of a `multipart/encrypted` is ciphertext, never a body part, whatever its
/// type: it is listed as encrypted, and the encrypted loss stands for it.
pub(crate) fn is_body_part(part: &Part) -> bool {
    in_scope(part)
        && !is_forward(part)
        && part.multipart.as_deref() != Some("multipart/encrypted")
        && matches!(
            part.role,
            PartRole::TextBody | PartRole::HtmlBody | PartRole::Copied
        )
}

/// Whether `part` is a picture sent as an attachment: an image part of the mail itself, with
/// its bytes, outside any `multipart/encrypted`, that is not shown in the body
/// (`MediaBody`) and that has a file name or the disposition `attachment`. It is shown in the
/// body in part order as an asset that needs vision, as an inline picture is (`crate::body`),
/// so the calling agent can look at it on every path (a read writes no attachment documents);
/// it is no document of its own. The pipeline types the written file by its bytes.
pub(crate) fn is_attached_picture(part: &Part) -> bool {
    in_scope(part)
        && part.role != PartRole::MediaBody
        && part.multipart.as_deref() != Some("multipart/encrypted")
        && is_picture(part)
        && (part.filename.is_some() || part.disposition.as_deref() == Some("attachment"))
}

/// Whether `part` is a picture of a `multipart/related` of the mail itself that has a
/// Content-ID (a page or a text names it by `cid:`), with its bytes, outside any
/// `multipart/encrypted`, that is neither shown in the body by `mimeparts` (`MediaBody`) nor
/// sent as an attachment ([`is_attached_picture`]). The body places it as an asset that needs
/// vision unless an HTML part used it in place (ruling 127(b)); it is `inline` in the parts
/// table and no document of its own.
pub(crate) fn is_related_picture(part: &Part) -> bool {
    in_scope(part)
        && part.role != PartRole::MediaBody
        && part.multipart.as_deref() == Some("multipart/related")
        && part.content_id.is_some()
        && !is_attached_picture(part)
        && is_picture(part)
}

/// Whether `part`, which has its bytes, is a picture: its bytes confirm a picture type
/// ([`picture_type`]), or it is declared `image/*` and its bytes do not contradict that
/// ([`contradicted_by`]). A picture type Rezzer can't confirm (BMP, TIFF, HEIC) is still a
/// picture for vision, with a note (`crate::body`); a part declared [`UNTYPED`] is one only
/// when its bytes confirm it.
pub(crate) fn is_picture(part: &Part) -> bool {
    picture_type(part).is_some()
        || (part.media_type.starts_with("image/")
            && part.bytes().is_some()
            && contradicted_by(part).is_none())
}

/// The type the bytes of `part`, declared `image/*` without a picture signature, show instead
/// of a picture: plain text, JSON or a document type (`rezzer_detect::confirmed_media_type`).
/// `None` when the bytes confirm nothing, so they may well be the declared picture, or when
/// they are a picture. Runs the full detection, so only for a declared picture whose
/// signature Rezzer does not know.
pub(crate) fn contradicted_by(part: &Part) -> Option<&'static str> {
    let bytes = part.bytes()?;
    if !part.media_type.starts_with("image/") || picture_type(part).is_some() {
        return None;
    }
    rezzer_detect::confirmed_media_type(bytes)
        .filter(|t| !t.starts_with("image/"))
        .filter(|t| *t != "text/plain" || !is_text_picture_type(&part.media_type))
}

/// Picture types whose files are text by design, so plain text does not contradict them (JSON
/// or a document type still does): SVG and any other `+xml` picture (RFC 7303), XBM and XPM
/// (C source), and EPS (PostScript). Such a picture is written as a file for vision and never
/// rendered or run.
const TEXT_PICTURE_TYPES: [&str; 5] = [
    "image/x-xbitmap",
    "image/x-xpixmap",
    "image/x-eps",
    "image/eps",
    "image/x-epsf",
];

/// Whether `declared` is a picture type that is text by design ([`TEXT_PICTURE_TYPES`]).
fn is_text_picture_type(declared: &str) -> bool {
    declared.ends_with("+xml") || TEXT_PICTURE_TYPES.contains(&declared)
}

/// The type a part declares when it says nothing about its content. Older mail programs and
/// phones send pictures so.
const UNTYPED: &str = "application/octet-stream";

/// The picture type of `part`, which has its bytes, from its bytes, by the rules that also
/// name the written file: a picture signature (`rezzer_detect::confirmed_picture_type`), else
/// a declared picture type whose signature the bytes carry, such as SVG, BMP or AVIF
/// (`rezzer_detect::confirmed_declared_type`). Only for a part declared `image/*` or
/// [`UNTYPED`]: other parts say what they are. `None` for bytes without a picture signature
/// Rezzer knows ([`is_picture`] decides whether such a declared picture is still one).
/// Signatures first: cheap for any part; the full detection runs only for a declared type
/// with a signature of its own.
pub(crate) fn picture_type(part: &Part) -> Option<&'static str> {
    let bytes = part.bytes()?;
    if !part.media_type.starts_with("image/") && part.media_type != UNTYPED {
        return None;
    }
    rezzer_detect::confirmed_picture_type(bytes).or_else(|| {
        rezzer_detect::confirmed_declared_type(&part.media_type, bytes)
            .filter(|t| t.starts_with("image/"))
    })
}

/// The names writers give JPEG besides `image/jpeg`: `image/jpg` (no registered type, but
/// common in mail) and `image/pjpeg` (progressive JPEG, from old Internet Explorer).
const JPEG_ALIASES: [&str; 2] = ["image/jpg", "image/pjpeg"];

/// Whether a part declared `declared` whose bytes are the picture type `found` says the truth.
/// [`UNTYPED`] says nothing, so it never disagrees.
pub(crate) fn declared_as(declared: &str, found: &str) -> bool {
    declared == UNTYPED
        || declared == found
        || (found == "image/jpeg" && JPEG_ALIASES.contains(&declared))
}

/// Whether `part` is HTML.
pub(crate) fn is_html(part: &Part) -> bool {
    part.media_type == "text/html"
}

/// Whether `part` is a text body part that can be shown: a body part ([`is_body_part`]) that
/// is not HTML and has its bytes. Whether it is shown is [`Shown`]'s choice.
pub(crate) fn is_body_text(part: &Part) -> bool {
    is_body_part(part) && !is_html(part) && part.bytes().is_some()
}

/// The body choice: the one rule of which body parts are shown. The body (`crate::body`) shows
/// exactly these parts, and the parts table lists every other part of the scope, so no part is
/// both or neither.
///
/// - A body part with its bytes, text ([`is_body_text`]) or HTML, is shown, unless it is a
///   version of a `multipart/alternative` that is not chosen.
/// - A `multipart/alternative` that holds a shown HTML part, in a branch at any depth, shows
///   one branch: the last that holds one (RFC 2046 section 5.1.4: the last version is the
///   preferred one; spec section 5: the HTML part, since it keeps tables and lists). Every
///   body part of its other branches is a version, at any depth: a `text version` or an `html
///   version`, listed and never derived. Inside the shown branch, its text and HTML parts are
///   shown (Apple Mail's `alternative(text, mixed(html, picture, html))`).
/// - A `multipart/alternative` without a shown HTML part chooses nothing here: its text parts
///   are shown as `mimeparts` puts them in the body lists.
/// - A body part without bytes (cut by a cap, a transfer encoding that is not known, or a
///   header block cut so that its type is not known) shows nothing: it is listed with its
///   loss. An HTML version without bytes leaves its text version shown.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    /// The ids of the shown parts, text and HTML.
    ids: BTreeSet<String>,
    /// The ids of the versions that are not shown.
    versions: BTreeSet<String>,
    /// The ids of the parts in a body format Rezzer does not show ([`BODY_FORMATS`]) that are
    /// versions of a shown body: listed as versions, never derived. Kept apart from
    /// `versions`, so [`Shown::fall_back`] never shows one in place of a cut HTML part.
    format_versions: BTreeSet<String>,
}

/// Text formats a mail client writes as one more version of the body in a
/// `multipart/alternative`: `text/enriched` (RFC 1896) and its older form `text/richtext` (RFC
/// 1341), and Apple's `text/watch-html` for the watch. Such a part beside a shown body is the
/// same text again, so it is a version, not an attachment. A part of any other type in an
/// alternative (an Outlook invite's `text/calendar`) is no version of the body and stays as it
/// is.
const BODY_FORMATS: [&str; 3] = ["text/enriched", "text/richtext", "text/watch-html"];

/// The id of the branch of the multipart `container` (`""` for the mail's own) that holds part
/// `id`: the container's id with one more segment of `id`.
fn branch<'a>(container: &str, id: &'a str) -> &'a str {
    let start = if container.is_empty() {
        0
    } else {
        container.len() + 1
    };
    let end = id
        .get(start..)
        .and_then(|rest| rest.find('.'))
        .map_or(id.len(), |dot| start + dot);
    &id[..end]
}

impl Shown {
    pub(crate) fn of(message: &Message) -> Shown {
        let candidate =
            |p: &Part| is_body_part(p) && p.bytes().is_some() && (is_html(p) || is_body_text(p));
        fn alternatives(p: &Part) -> impl Iterator<Item = &str> {
            p.containers
                .iter()
                .filter(|(_, t)| t == "multipart/alternative")
                .map(|(id, _)| id.as_str())
        }
        // Per alternative (by id), the branch it shows: the last that holds an HTML part.
        // Parts come in document order, so the last one met wins.
        let mut chosen: BTreeMap<&str, &str> = BTreeMap::new();
        for part in message.parts.iter().filter(|p| candidate(p) && is_html(p)) {
            for alternative in alternatives(part) {
                chosen.insert(alternative, branch(alternative, &part.id));
            }
        }
        let mut shown = Shown::default();
        for part in message.parts.iter().filter(|p| candidate(p)) {
            let version = alternatives(part).any(|alternative| {
                chosen
                    .get(alternative)
                    .is_some_and(|b| *b != branch(alternative, &part.id))
            });
            if version {
                shown.versions.insert(part.id.clone());
            } else {
                shown.ids.insert(part.id.clone());
            }
        }
        // A part in a body format of its own is a version when an alternative around it holds
        // a shown part in another branch (whole-branch review I-3).
        let shown_parts: Vec<&Part> = message
            .parts
            .iter()
            .filter(|p| shown.ids.contains(&p.id))
            .collect();
        for part in message
            .parts
            .iter()
            .filter(|p| in_scope(p) && BODY_FORMATS.contains(&p.media_type.as_str()))
        {
            let version = alternatives(part).any(|alternative| {
                let own = branch(alternative, &part.id);
                shown_parts.iter().any(|s| {
                    alternatives(s).any(|a| a == alternative) && branch(alternative, &s.id) != own
                })
            });
            if version {
                shown.format_versions.insert(part.id.clone());
            }
        }
        shown
    }

    /// Shows the complete text version in place of the shown HTML part `html`, which a cap
    /// cut (ruling M-7: the body reads more, never less). The innermost `multipart/alternative`
    /// around `html` that has a text branch wins: its last branch whose versions are all text
    /// (none of them HTML) and that has one at least. The parts of the branch of `html` in
    /// that alternative become versions, the text branch's versions are shown. Returns the
    /// text ids now shown and the ids now hidden, or `None` (nothing changed) when no
    /// alternative around `html` has such a branch.
    pub(crate) fn fall_back(
        &mut self,
        message: &Message,
        html: &str,
    ) -> Option<(Vec<String>, Vec<String>)> {
        let part = message.parts.iter().find(|p| p.id == html)?;
        let alternatives: Vec<&str> = part
            .containers
            .iter()
            .filter(|(_, t)| t == "multipart/alternative")
            .map(|(id, _)| id.as_str())
            .collect();
        for alternative in alternatives.into_iter().rev() {
            let inside = |id: &str| {
                alternative.is_empty()
                    || id
                        .strip_prefix(alternative)
                        .is_some_and(|rest| rest.starts_with('.'))
            };
            let html_branch = branch(alternative, html);
            // Per other branch, in part order: its versions and whether all are text.
            let mut branches: Vec<(&str, Vec<&Part>, bool)> = Vec::new();
            for p in message
                .parts
                .iter()
                .filter(|p| self.versions.contains(&p.id) && inside(&p.id))
            {
                let b = branch(alternative, &p.id);
                if b == html_branch {
                    continue;
                }
                match branches.iter_mut().find(|(id, _, _)| *id == b) {
                    Some((_, parts, text)) => {
                        parts.push(p);
                        *text &= !is_html(p);
                    }
                    None => branches.push((b, vec![p], !is_html(p))),
                }
            }
            let Some((_, text, _)) = branches.into_iter().rev().find(|(_, _, text)| *text) else {
                continue;
            };
            let hidden: Vec<String> = self
                .ids
                .iter()
                .filter(|id| inside(id) && branch(alternative, id) == html_branch)
                .cloned()
                .collect();
            for id in &hidden {
                self.ids.remove(id);
                self.versions.insert(id.clone());
            }
            let shown: Vec<String> = text.iter().map(|p| p.id.clone()).collect();
            for id in &shown {
                self.versions.remove(id);
                self.ids.insert(id.clone());
            }
            return Some((shown, hidden));
        }
        None
    }

    /// Whether `part` is a version the body does not show: text or HTML, or a body format of
    /// its own ([`BODY_FORMATS`]).
    pub(crate) fn is_version(&self, part: &Part) -> bool {
        self.versions.contains(&part.id) || self.format_versions.contains(&part.id)
    }

    /// Whether the body shows `part`.
    pub(crate) fn shows(&self, part: &Part) -> bool {
        self.ids.contains(&part.id)
    }

    /// Whether the body shows a part at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// The ids of the forwards of the mail itself.
fn forward_ids(message: &Message) -> Vec<&str> {
    message
        .parts
        .iter()
        .filter(|p| in_scope(p) && is_forward(p))
        .map(|p| p.id.as_str())
        .collect()
}

/// Whether part id `id` is inside one of the forwards `forwards`.
fn inside_forward(id: &str, forwards: &[&str]) -> bool {
    forwards
        .iter()
        .any(|f| id.strip_prefix(f).is_some_and(|rest| rest.starts_with('.')))
}

/// The losses of the problems the parse names, one per problem, in problem order: the
/// problems of the mail's own header block through [`header_loss`], those of its parts here.
///
/// Per-part problems name one part and say nothing about any other: `DepthCut`,
/// `PartTooLarge`, `BadTransferEncoding`, `HeaderTooLarge`, `SearchCut` (each multipart the
/// spent budget leaves closed has its own), `Malformed`, `UnknownCharset`, `TextOutside` and
/// `PreambleNote`
/// (it names the multipart whose preamble or epilogue holds the text: the multipart of a
/// forward is named by the forward's own id, so text a garbled delimiter leaves after a
/// forward is reported here, while text in a multipart deeper inside a forward is the
/// forward's own read's). One of a part inside a forward is the forward's own read's (none
/// here): the forward is read again from its bytes, which that problem does not touch.
/// Whole-parse problems are always reported: `PartsCut`, `Unterminated`, `ListCut`,
/// `InnerNamesCut`, `InnerBoundariesCut`, and `HeadersTotalCut`, whose `part` names only the
/// first block of a cut that runs on in document order, past the end of a forward into the
/// mail's own parts.
///
/// A mail whose body is one part (no multipart) has that part as `1` at depth 0, and its
/// header block is the mail's own: `mimeparts` names damage found there (`no_blank_line`)
/// and charsets of its `Content-Type` under part `1`. Those are header losses.
pub(crate) fn problem_losses(message: &Message, caps: &Caps) -> Vec<Loss> {
    let forwards = forward_ids(message);
    let single = message
        .parts
        .first()
        .is_some_and(|p| p.id == "1" && p.depth == 0 && in_scope(p));
    message
        .problems
        .iter()
        .filter_map(|problem| {
            let per_part = !matches!(problem, Problem::HeadersTotalCut { .. });
            if per_part && problem_part(problem).is_some_and(|id| inside_forward(id, &forwards)) {
                return None;
            }
            let top = single.then(|| as_top_block(problem)).flatten();
            let problem = top.as_ref().unwrap_or(problem);
            Some(header_loss(problem, caps).unwrap_or_else(|| part_loss(problem, caps, &forwards)))
        })
        .collect()
}

/// The part a problem names; `None` for a problem of the whole mail.
fn problem_part(problem: &Problem) -> Option<&str> {
    match problem {
        Problem::DepthCut { part }
        | Problem::PartTooLarge { part, .. }
        | Problem::BadTransferEncoding { part }
        | Problem::HeaderTooLarge { part, .. }
        | Problem::SearchCut { part, .. }
        | Problem::HeadersTotalCut { part, .. }
        | Problem::Malformed { part, .. }
        | Problem::UnknownCharset { part, .. } => Some(part),
        Problem::TextOutside { part, .. } | Problem::PreambleNote { part, .. } => part.as_deref(),
        Problem::PartsCut { .. }
        | Problem::Unterminated
        | Problem::ListCut { .. }
        | Problem::InnerNamesCut { .. }
        | Problem::InnerBoundariesCut { .. } => None,
    }
}

/// A problem `mimeparts` names under part `1` of a single-part mail that is about the
/// mail's own header block, named as part `0`.
fn as_top_block(problem: &Problem) -> Option<Problem> {
    match problem {
        Problem::Malformed {
            part,
            what: what @ "no_blank_line",
        } if part == "1" => Some(Problem::Malformed {
            part: "0".to_string(),
            what,
        }),
        Problem::UnknownCharset { part, field, label } if part == "1" => {
            Some(Problem::UnknownCharset {
                part: "0".to_string(),
                field: field.clone(),
                label: label.clone(),
            })
        }
        _ => None,
    }
}

/// The loss of a problem that is not one of the mail's own header block. Cuts and damage
/// are Info; a part over the size limit, a header block over its cap and a multipart without
/// its end are Warnings (a whole part, or the fields that say what it is, are missing).
fn part_loss(problem: &Problem, caps: &Caps, forwards: &[&str]) -> Loss {
    let at = |part: &str| format!("part/{part}");
    match problem {
        Problem::DepthCut { part } => loss(
            &at(part),
            format!(
                "part {part} is nested deeper than the limit of {} containers: not read",
                caps.max_depth
            ),
            LossReason::Limit,
            Severity::Info,
        ),
        Problem::PartsCut { more } => loss(
            "parts",
            format!(
                "the mail has more than {} parts: at least {more} more are not read",
                caps.max_parts
            ),
            LossReason::Limit,
            Severity::Info,
        ),
        Problem::PartTooLarge { part, size } => loss(
            &at(part),
            format!(
                "part {part} of {size} bytes is over the limit of {} bytes: listed, not read",
                caps.max_part_bytes
            ),
            LossReason::Limit,
            Severity::Warning,
        ),
        Problem::BadTransferEncoding { part } => loss(
            &at(part),
            format!(
                "part {part} has an unknown or damaged transfer encoding: an unknown one is \
                 not read, a damaged one is read by the lenient rules of RFC 2045"
            ),
            LossReason::Damaged,
            Severity::Info,
        ),
        Problem::Unterminated => loss(
            "parts",
            "a multipart of the mail has no end delimiter: its last part runs to the end of \
             the mail"
                .to_string(),
            LossReason::Damaged,
            Severity::Warning,
        ),
        Problem::HeaderTooLarge { part, size } => loss(
            &at(part),
            format!(
                "the header block of part {part} ({size} bytes) is over the limit of {} \
                 bytes: the fields past the limit are not read, and the part is not read",
                caps.max_header_bytes
            ),
            LossReason::Limit,
            Severity::Warning,
        ),
        Problem::SearchCut { part, .. } => loss(
            &at(part),
            format!("part {part} is not opened: the search budget of the mail is spent"),
            LossReason::Limit,
            Severity::Info,
        ),
        Problem::HeadersTotalCut {
            part, parts, ids, ..
        } => loss(
            // The first cut block of the mail itself; `ids` lists only the first
            // `MAX_LISTED_CUTS`, so without one there the cut is named for the parts.
            &ids.iter()
                .find(|id| !inside_forward(id, forwards))
                .map_or_else(|| "parts".to_string(), |id| at(id)),
            format!(
                "the header bytes of the mail are over the limit of {} bytes: from part \
                 {part} on, {parts} header blocks are not read whole and their parts are not \
                 read",
                caps.max_total_header_bytes
            ),
            LossReason::Limit,
            Severity::Info,
        ),
        Problem::Malformed { part, what } => loss(
            &at(part),
            format!("part {part} is damaged ({what}) and was read leniently"),
            LossReason::Damaged,
            Severity::Info,
        ),
        Problem::UnknownCharset { part, field, label } => loss(
            &at(part),
            format!(
                "part {part}: {field} names the charset {label}, which cannot be decoded: its \
                 text is read with replacement characters or kept as written"
            ),
            LossReason::Damaged,
            Severity::Info,
        ),
        Problem::TextOutside { part, .. } => loss(
            &part.as_deref().map_or_else(|| "body".to_string(), at),
            OUTSIDE.to_string(),
            LossReason::Damaged,
            Severity::Info,
        ),
        // Every note is named, the fixed ones too: in a mail the note is the sender's text
        // in no part, and the mail's table of parts says where it is.
        Problem::PreambleNote { part, .. } => loss(
            &part.as_deref().map_or_else(|| "body".to_string(), at),
            PREAMBLE_NOTE.to_string(),
            LossReason::Unsupported,
            Severity::Info,
        ),
        Problem::InnerNamesCut { kept, more } => loss(
            "parts",
            format!(
                "the parts that were not opened name more than {kept} parts by Content-ID or \
                 Content-Location: {more} more names were not kept, and a reference of the \
                 HTML body to one of them reads as a missing part"
            ),
            LossReason::Limit,
            Severity::Info,
        ),
        Problem::InnerBoundariesCut { kept, more } => loss(
            "parts",
            format!(
                "the parts that were not opened declare more than {kept} boundaries: {more} \
                 more {} not learned and the part names under {} were not looked for, so a \
                 cid: reference of the HTML body to one of those parts reads as a missing part \
                 and an address reference as a remote address",
                if *more == 1 { "was" } else { "were" },
                if *more == 1 { "it" } else { "them" },
            ),
            LossReason::Limit,
            Severity::Info,
        ),
        // Always a header loss; kept here so the match is whole.
        Problem::ListCut { field, more } => loss(
            &format!("header/{field}"),
            format!(
                "{field} cut at {} items, {more} more not written",
                caps.max_list_items
            ),
            LossReason::Limit,
            Severity::Info,
        ),
    }
}

/// What a listed part is to the mail, the `Role` column of the parts table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Forward,
    Encrypted,
    MaybeEncrypted,
    HtmlBody,
    TextVersion,
    HtmlVersion,
    Signature,
    Inline,
    Attachment,
    NotShown,
    Other,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Forward => "forward",
            Kind::Encrypted => "encrypted",
            Kind::MaybeEncrypted => "may be encrypted",
            Kind::HtmlBody => "html body",
            Kind::TextVersion => "text version",
            Kind::HtmlVersion => "html version",
            Kind::Signature => "signature",
            Kind::Inline => "inline",
            Kind::Attachment => "attachment",
            Kind::NotShown => "not shown",
            Kind::Other => "other",
        }
    }
}

/// The media types of a detached signature (RFC 3156, RFC 8551 and its older `x-` form).
const SIGNATURE_TYPES: [&str; 3] = [
    "application/pgp-signature",
    "application/pkcs7-signature",
    "application/x-pkcs7-signature",
];

/// The `smime-type` values of RFC 8551 section 3.2.2 that say the data is encrypted
/// (`authEnveloped-data` of section 3.4 too), compared without case.
const SMIME_ENCRYPTED: [&str; 2] = ["enveloped-data", "authenveloped-data"];

/// The `smime-type` values of RFC 8551 section 3.2.2 that say the data is not encrypted.
const SMIME_PLAIN: [&str; 3] = ["signed-data", "certs-only", "compressed-data"];

/// Whether `part` is surely encrypted, may be encrypted, or neither: an S/MIME part
/// (`application/pkcs7-mime` or its older `x-` form) is encrypted when its `smime-type` says
/// so, plain when it names one of the other kinds, and may be encrypted without a
/// `smime-type` or with one RFC 8551 does not define (RFC 8551 section 3.2.2 makes it
/// optional for older senders, so the type alone does not tell).
fn smime(part: &Part) -> Option<Kind> {
    if !matches!(
        part.media_type.as_str(),
        "application/pkcs7-mime" | "application/x-pkcs7-mime"
    ) {
        return None;
    }
    let smime_type = part
        .params
        .iter()
        .find(|(name, _)| name == "smime-type")
        .map(|(_, value)| value.as_str());
    let is =
        |list: &[&str]| smime_type.is_some_and(|v| list.iter().any(|t| v.eq_ignore_ascii_case(t)));
    if is(&SMIME_ENCRYPTED) {
        Some(Kind::Encrypted)
    } else if is(&SMIME_PLAIN) {
        None
    } else {
        Some(Kind::MaybeEncrypted)
    }
}

/// The id of the multipart that holds part `id` (`2.1` gives `2`); `None` for the mail's own
/// multipart.
pub(crate) fn holder(id: &str) -> Option<&str> {
    id.rsplit_once('.').map(|(prefix, _)| prefix)
}

/// The encrypted parts of the mail itself and those that may be, with one loss per
/// encrypted container.
///
/// Every part of a `multipart/encrypted` (RFC 1847, whatever its protocol: PGP of RFC 3156 or
/// another) is encrypted, and the container gets one Encrypted loss, at `body` for the mail's
/// own multipart, else at `part/<id of the multipart>`. An S/MIME part ([`smime`]) gets an
/// Encrypted loss when it is surely encrypted, an Uncertain one when it may be. A
/// `multipart/signed` is not encrypted: it is read.
fn encrypted_parts(message: &Message, losses: &mut Vec<Loss>) -> Vec<(String, Kind)> {
    let mut found: Vec<(String, Kind)> = Vec::new();
    let mut containers: Vec<Option<&str>> = Vec::new();
    for part in message.parts.iter().filter(|p| in_scope(p)) {
        if part.multipart.as_deref() == Some("multipart/encrypted") {
            found.push((part.id.clone(), Kind::Encrypted));
            let container = holder(&part.id);
            if !containers.contains(&container) {
                containers.push(container);
                let at = container.map_or_else(|| "body".to_string(), |id| format!("part/{id}"));
                losses.push(encrypted_loss(&at));
            }
        } else if let Some(kind) = smime(part) {
            found.push((part.id.clone(), kind));
            let at = format!("part/{}", part.id);
            losses.push(if kind == Kind::Encrypted {
                encrypted_loss(&at)
            } else {
                loss(
                    &at,
                    MAYBE_ENCRYPTED.to_string(),
                    LossReason::Uncertain,
                    Severity::Warning,
                )
            });
        }
    }
    found
}

/// The loss of an S/MIME part that may be encrypted.
pub(crate) const MAYBE_ENCRYPTED: &str = "may be encrypted, not decrypted";

fn encrypted_loss(location: &str) -> Loss {
    loss(
        location,
        ENCRYPTED.to_string(),
        LossReason::Encrypted,
        Severity::Warning,
    )
}

/// The field Apple Mail writes into a part of a partial `.emlx` whose body it keeps outside
/// the file; its value is the size of the body.
const APPLE_CONTENT_LENGTH: &str = "X-Apple-Content-Length";

/// The text of the loss of a partial part whose bytes are not at hand.
const PARTIAL_MISSING: &str =
    "partial emlx: the attachment bytes Apple Mail keeps in Attachments/<n>/<part>/ are missing";

/// Fills the parts of a partial `.emlx` that Apple Mail keeps outside the file: a part of the
/// mail itself with an empty body and an `X-Apple-Content-Length` field takes its bytes from
/// `ctx.partial`. (Parts of a forwarded mail are not filled here: the forward is read from its
/// own bytes, where they would be missing again. Its own read fills them: a forward of a
/// partial `.emlx` is read with partial files that take its own part ids, so it is filled when
/// `ctx.partial` is given whatever its format.)
///
/// The files are asked with the most bytes the part limit and the rest of the unpacked budget
/// allow; what they return is charged to the budget, and a longer answer is dropped. Once the
/// budget is used up the files are not asked any more: one loss names the parts left. Without
/// bytes (no files given, no file, an empty file, a part over a limit) the part stays without
/// bytes and a Warning names it: nothing is written in place of bytes that are not known.
///
/// The field is compared with the file by [`length_fits`].
pub(crate) fn fill_partial(
    message: &mut Message,
    ctx: &MessageContext<'_>,
    caps: &Caps,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) {
    if ctx.source_format != crate::SourceFormat::Emlx && ctx.partial.is_none() {
        return;
    }
    let mut left_out: Vec<String> = Vec::new();
    for part in message.parts.iter_mut().filter(|p| p.in_message.is_none()) {
        let declared = part
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(APPLE_CONTENT_LENGTH))
            .map(|(_, value)| value.trim().parse::<u64>().ok());
        let outside = declared.is_some() && part.bytes().is_some_and(<[u8]>::is_empty);
        if !outside {
            continue;
        }
        let declared = declared.flatten();
        let location = format!("part/{}", part.id);
        let max_bytes = caps.max_part_bytes.min(budget.unpacked_left());
        let which = if budget.unpacked_left() < caps.max_part_bytes {
            "the unpacked budget left"
        } else {
            "the part limit"
        };
        let too_large = |what: String| loss(&location, what, LossReason::Limit, Severity::Warning);
        let bytes = match ctx.partial {
            None => {
                losses.push(missing(&location, PARTIAL_MISSING.to_string()));
                None
            }
            Some(_) if max_bytes == 0 => {
                left_out.push(part.id.clone());
                None
            }
            Some(files) => match files.part_bytes(&part.id, max_bytes) {
                Ok(bytes) if bytes.is_empty() => {
                    losses.push(missing(
                        &location,
                        format!("{PARTIAL_MISSING}: the file is empty"),
                    ));
                    None
                }
                Ok(bytes) if bytes.len() as u64 > max_bytes => {
                    losses.push(too_large(format!(
                        "part {} of {} bytes is over {which} ({max_bytes} bytes): listed, not \
                         read",
                        part.id,
                        bytes.len()
                    )));
                    None
                }
                Ok(bytes) => match budget.add_unpacked(bytes.len() as u64) {
                    Ok(()) => Some(bytes),
                    Err(hit) => {
                        losses.push(too_large(format!(
                            "part {}: {hit}: listed, not read",
                            part.id
                        )));
                        None
                    }
                },
                Err(PartialError::TooLarge) => {
                    losses.push(too_large(format!(
                        "part {} is over {which} ({max_bytes} bytes): listed, not read",
                        part.id
                    )));
                    None
                }
                Err(PartialError::Missing(why)) => {
                    losses.push(missing(&location, format!("{PARTIAL_MISSING}: {why}")));
                    None
                }
                Err(PartialError::Unreadable(why)) => {
                    losses.push(missing(
                        &location,
                        format!(
                            "partial emlx: the attachment bytes Apple Mail keeps in \
                             Attachments/<n>/<part>/ could not be read: {why}"
                        ),
                    ));
                    None
                }
            },
        };
        if let (Some(bytes), Some(declared)) = (&bytes, declared)
            && !length_fits(declared, bytes, part.transfer_encoding.as_deref())
        {
            losses.push(loss(
                &location,
                format!(
                    "the file has {} bytes, the message says {declared} (the size of the part \
                     as stored): the file may be the wrong one or cut",
                    bytes.len()
                ),
                LossReason::Uncertain,
                Severity::Warning,
            ));
        }
        part.set_external_bytes(bytes);
    }
    if !left_out.is_empty() {
        losses.push(loss(
            "parts",
            format!(
                "the unpacked budget is used up: the files of the parts {} are not read",
                left_out.join(", ")
            ),
            LossReason::Limit,
            Severity::Warning,
        ));
    }
}

fn missing(location: &str, what: String) -> Loss {
    loss(location, what, LossReason::Damaged, Severity::Warning)
}

/// The longest encoded line of a base64 part, in characters: 76, the limit of RFC 2045 that
/// mail programs write (the Apple Mail samples use it). The part as stored then has at least
/// `L = ceil(encoded / 76)` line ends: one LF per line (the last one counted or not, one more
/// or less) or one CRLF per line (2 L, give or take a final end). A wider window would let a
/// cut file pass, since a cut of one base64 group changes the line ends by one at most; a
/// part written with shorter lines gets a Warning, which is the honest answer when the size
/// does not fit.
const BASE64_LINE: u64 = 76;

/// True when the file `got` fits the `declared` length of an `X-Apple-Content-Length` field.
///
/// The field is the size of the part body as transfer-encoded and stored, line ends included
/// (seen in public Apple Mail samples: base64 at 76-character lines plus one LF each, so 100088
/// characters and 1316 line ends are declared as 101404; quoted-printable text larger than its
/// decoded size; 7bit equal), so the file (decoded) is compared in encoded size:
/// - base64: the field is `4 * ceil(got / 3)` plus `L` (LF, give or take 1) or `2 * L` (CRLF, give
///   or take 2) bytes of line ends,
///   where `L = ceil(encoded / 76)` ([`BASE64_LINE`])
/// - quoted-printable: `got` at most the field (a tighter bound is guessing)
/// - 7bit, 8bit, binary and none: `got` at most the field, the rest at most one line end per
///   line of the file plus one
///
/// Only a value outside these is reported (as Uncertain): the file may be a wrong or a cut one.
fn length_fits(declared: u64, got: &[u8], transfer_encoding: Option<&str>) -> bool {
    let len = got.len() as u64;
    match transfer_encoding {
        Some("base64") => {
            let encoded = 4 * len.div_ceil(3);
            let lines = encoded.div_ceil(BASE64_LINE);
            let extra = declared.saturating_sub(encoded);
            declared >= encoded && (extra.abs_diff(lines) <= 1 || extra.abs_diff(2 * lines) <= 2)
        }
        Some("quoted-printable") => len <= declared,
        _ => {
            let lines = got.iter().filter(|&&b| b == b'\n').count() as u64 + 1;
            len <= declared && declared - len <= lines
        }
    }
}

/// The parts of the mail itself: the parts table, the attachments and forwards with their
/// links, the derived parts, and the losses of encrypted parts, of forwards that are not read
/// and of a table cut by the element budget.
///
/// Derived (read as documents of their own): every forward that has its bytes and is within
/// the container depth (`ctx.depth` against `Limits::max_container_depth`); every attachment
/// (a part with a file name or an `attachment` disposition) that has its bytes, whether or not
/// Rezzer has a reader for it (the spec: each attachment is a document, one that says it
/// is not read when no reader fits, so every `has_attachment` link has its target); and every
/// other part that has its bytes and that `ctx.reads` says Rezzer has a reader for (a
/// calendar, a vCard, a delivery report). `ctx.reads` decides only for those other parts.
/// One exception: a picture shown in the body (`MediaBody`) is `inline`, not an attachment,
/// even with a file name: it is derived only when `ctx.reads` says so (`crate::body` places
/// such pictures in the body as assets that need vision, and this table lists them). Never
/// derived: body text, encrypted parts and parts that may be, detached signatures (listed, as
/// spec section 5 lists them), and parts without bytes (cut or in an unknown transfer
/// encoding; their problem is the loss). A part without bytes has no size, hash or key:
/// nothing is written in place of a value that is not known.
///
/// Not listed: the parts the body shows ([`Shown`]) and the pictures and style sheets its HTML
/// used (`used`): the body says them, and they are no attachments. A part the HTML names only
/// as a frame is listed and derived by the rules above. A version the body does not show is
/// listed as `text version` or `html version` and never derived.
pub(crate) fn read_parts(
    message: &Message,
    ctx: &MessageContext<'_>,
    shown: &Shown,
    used: &BTreeSet<String>,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) -> PartsRead {
    let encrypted = encrypted_parts(message, losses);
    let mut out = PartsRead::default();
    let mut rows: Vec<Vec<Cell>> = vec![row(["Part", "Type", "Name", "Size", "Role"])];
    let mut unlisted: u64 = 0;
    let max_depth = budget.limits().max_container_depth;
    for part in message.parts.iter().filter(|p| in_scope(p)) {
        if shown.shows(part) {
            continue;
        }
        let kind = kind(part, shown, &encrypted);
        // A picture or a style sheet the HTML body used (a picture in place, a spacer, the
        // page's style) is the body's: not listed again, and no attachment. A part the HTML
        // names only as a frame is listed and derived as any other part: a frame is listed,
        // never read, so its content would be in no output.
        if used.contains(&part.id) && (is_picture(part) || part.media_type == "text/css") {
            continue;
        }
        let size = part
            .bytes()
            .map(|b| b.len() as u64)
            .or((part.decoded_len > 0).then_some(part.decoded_len));
        if unlisted > 0 || budget.add_elements(ROW_ELEMENTS).is_err() {
            unlisted += 1;
        } else {
            rows.push(row([
                part.id.as_str(),
                if part.content_cut {
                    UNKNOWN_TYPE
                } else {
                    part.media_type.as_str()
                },
                part.filename.as_deref().unwrap_or_default(),
                &size.map(|s| s.to_string()).unwrap_or_default(),
                kind.name(),
            ]));
        }
        let Some(bytes) = part.bytes() else {
            continue;
        };
        // A declared picture whose bytes are something else (text, a PDF) is no picture,
        // inline or attached: a note says what the bytes are.
        if let Some(found) = contradicted_by(part) {
            losses.push(loss(
                &format!("part/{}", part.id),
                format!(
                    "part {} is declared {}, but its bytes are {found}: it is listed with the \
                     parts, not shown as a picture",
                    part.id, part.media_type
                ),
                LossReason::Damaged,
                Severity::Info,
            ));
        }
        match kind {
            Kind::Forward if ctx.depth >= max_depth => losses.push(loss(
                &format!("part/{}", part.id),
                format!(
                    "part {} is a mail forwarded {} levels deep, past the limit of {max_depth}: \
                     not read",
                    part.id,
                    ctx.depth.saturating_add(1)
                ),
                LossReason::Limit,
                Severity::Warning,
            )),
            Kind::Forward => forward(part, bytes, &mut out, losses),
            // An HTML body that is not shown (it has no bytes) and a text version that is not
            // shown are the body's, never documents of their own.
            Kind::Encrypted
            | Kind::MaybeEncrypted
            | Kind::Signature
            | Kind::HtmlBody
            | Kind::TextVersion
            | Kind::HtmlVersion => {}
            // In the facts with its hash, but no key: it is no document of its own.
            Kind::Attachment if is_attached_picture(part) => {
                out.attachments.push(MailAttachment {
                    name: part.filename.clone(),
                    mime: part.media_type.clone(),
                    size: bytes.len() as u64,
                    sha256: sha256_hex(bytes),
                    key: String::new(),
                    part: part.id.clone(),
                    inline: false,
                });
            }
            Kind::Attachment => attachment(part, bytes, &mut out),
            // Placed in the body for vision; no document of its own.
            Kind::Inline if is_related_picture(part) => {}
            Kind::Inline | Kind::NotShown | Kind::Other => {
                if (ctx.reads)(bytes, &part.media_type) {
                    attachment(part, bytes, &mut out);
                }
            }
        }
    }
    if unlisted > 0 {
        losses.push(loss(
            "parts",
            format!("the parts table is cut by the element limit: {unlisted} parts are not listed"),
            LossReason::Limit,
            Severity::Warning,
        ));
    }
    if rows.len() > 1 {
        out.table = Some(Block::Table {
            caption: None,
            header_rows: 1,
            role: Some("parts".to_string()),
            rows,
            alignments: Vec::new(),
            anchor: None,
            layout: None,
        });
    }
    out
}

/// Model elements one row of the parts table costs: the row and its five cells.
const ROW_ELEMENTS: u64 = 6;

fn row<'a>(cells: impl IntoIterator<Item = &'a str>) -> Vec<Cell> {
    cells
        .into_iter()
        .map(|text| Cell::new(vec![Inline::plain(text)]))
        .collect()
}

fn kind(part: &Part, shown: &Shown, encrypted: &[(String, Kind)]) -> Kind {
    if is_forward(part) {
        Kind::Forward
    } else if let Some((_, kind)) = encrypted.iter().find(|(id, _)| *id == part.id) {
        *kind
    } else if SIGNATURE_TYPES.contains(&part.media_type.as_str()) {
        Kind::Signature
    } else if shown.is_version(part) {
        if is_html(part) {
            Kind::HtmlVersion
        } else {
            Kind::TextVersion
        }
    } else if is_body_part(part) && is_html(part) {
        Kind::HtmlBody
    } else if part.role == PartRole::MediaBody || is_related_picture(part) {
        Kind::Inline
    } else if part.filename.is_some() || part.disposition.as_deref() == Some("attachment") {
        Kind::Attachment
    } else if part.role == PartRole::Dropped {
        Kind::NotShown
    } else {
        Kind::Other
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    rezzer_model::text::hex(&Sha256::digest(bytes))
}

fn attachment(part: &Part, bytes: &[u8], out: &mut PartsRead) {
    let sha256 = sha256_hex(bytes);
    let key = attachment_key(&sha256);
    debug_assert!(is_key_safe(&key), "a hash prefix is a safe key");
    out.attachments.push(MailAttachment {
        name: part.filename.clone(),
        mime: part.media_type.clone(),
        size: bytes.len() as u64,
        sha256: sha256.clone(),
        key: key.clone(),
        part: part.id.clone(),
        inline: part.role == PartRole::MediaBody,
    });
    derive(
        out,
        DerivedKind::Attachment,
        part,
        bytes,
        sha256,
        key.clone(),
        format!("attachment/{key}"),
    );
}

/// A forwarded mail: its key is the one its own read gives it ([`forward_key`]). Bytes that
/// hold no mail header are not read as a mail.
fn forward(part: &Part, bytes: &[u8], out: &mut PartsRead, losses: &mut Vec<Loss>) {
    let Some((id, key)) = forward_key(bytes) else {
        losses.push(loss(
            &format!("part/{}", part.id),
            format!(
                "part {} is a forwarded mail without a header: not read",
                part.id
            ),
            LossReason::Damaged,
            Severity::Warning,
        ));
        return;
    };
    let key = key.as_str().to_string();
    out.forwards.push(MailRef {
        id: id.unwrap_or_default(),
        key: key.clone(),
    });
    derive(
        out,
        DerivedKind::Forward,
        part,
        bytes,
        sha256_hex(bytes),
        key.clone(),
        format!("mail/{key}"),
    );
}

/// Adds a derived part and its link, each key once (the same bytes under two names are one
/// document; each name stays in the facts).
fn derive(
    out: &mut PartsRead,
    kind: DerivedKind,
    part: &Part,
    bytes: &[u8],
    sha256: String,
    key: String,
    target: String,
) {
    if out.derived.iter().any(|d| d.kind == kind && d.key == key) {
        return;
    }
    out.links.push(DocLink {
        kind: "has_attachment".to_string(),
        target,
    });
    out.derived.push(DerivedPart {
        kind,
        part: part.id.clone(),
        name: part.filename.clone(),
        mime: part.media_type.clone(),
        bytes: bytes.to_vec(),
        sha256,
        key,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Detection looks at as many header bytes as the read parses
    /// (`rezzer_detect::MAIL_HEAD_BYTES`): a field the read cannot see is no evidence for the
    /// detection either, and the two can never drift apart.
    #[test]
    fn detection_and_read_share_the_header_cap() {
        let read = caps(&Limits::default()).max_header_bytes;
        assert_eq!(rezzer_detect::MAIL_HEAD_BYTES, read);
        assert_eq!(crate::envelope::key_caps().max_header_bytes, read);
    }

    /// A boundaries cut in parts that were not opened says what a reference to a part under
    /// them reads as: a `cid:` one as a missing part, an address one as a remote address.
    #[test]
    fn a_boundaries_cut_says_how_references_read() {
        let caps = Caps::default();
        for (more, words) in [
            (1, "1 more was not learned"),
            (3, "3 more were not learned"),
        ] {
            let l = part_loss(&Problem::InnerBoundariesCut { kept: 50, more }, &caps, &[]);
            assert_eq!(l.location, "parts");
            assert_eq!((l.why, l.severity), (LossReason::Limit, Severity::Info));
            assert!(
                l.what.starts_with(
                    "the parts that were not opened declare more than 50 boundaries: "
                ),
                "{}",
                l.what
            );
            assert!(l.what.contains(words), "{}", l.what);
            assert!(
                l.what.ends_with(
                    "a cid: reference of the HTML body to one of those parts reads as a missing \
                     part and an address reference as a remote address"
                ),
                "{}",
                l.what
            );
        }
    }

    #[test]
    fn holder_drops_the_last_segment() {
        assert_eq!(holder("1"), None);
        assert_eq!(holder("2.1"), Some("2"));
        assert_eq!(holder("2.3.1"), Some("2.3"));
    }

    #[test]
    fn inside_forward_needs_the_dot() {
        assert!(inside_forward("2.1", &["2"]));
        assert!(!inside_forward("2", &["2"]));
        assert!(!inside_forward("21.1", &["2"]));
    }

    #[test]
    fn caps_take_the_per_unit_limit_and_the_mail_depth() {
        let limits = Limits {
            max_file_bytes: 123,
            ..Limits::default()
        };
        assert_eq!(
            caps(&limits),
            Caps {
                max_part_bytes: 123,
                max_depth: MAIL_MIME_DEPTH,
                ..Caps::default()
            }
        );
    }

    #[test]
    fn every_problem_of_the_mail_itself_is_one_loss() {
        let caps = caps(&Limits::default());
        for problem in [
            Problem::DepthCut { part: "2".into() },
            Problem::PartsCut { more: 1 },
            Problem::PartTooLarge {
                part: "2".into(),
                size: 1,
            },
            Problem::BadTransferEncoding { part: "2".into() },
            Problem::Unterminated,
            Problem::HeaderTooLarge {
                part: "2".into(),
                size: 1,
            },
            Problem::SearchCut {
                part: "2".into(),
                offset: 0,
            },
            Problem::HeadersTotalCut {
                part: "2".into(),
                offset: 0,
                parts: 1,
                ids: vec!["2".into()],
            },
            Problem::Malformed {
                part: "2".into(),
                what: "missing_delimiter",
            },
            Problem::UnknownCharset {
                part: "2".into(),
                field: "Content-Type".into(),
                label: "x".into(),
            },
            Problem::TextOutside {
                part: Some("2".into()),
                place: "epilogue",
            },
        ] {
            let loss = part_loss(&problem, &caps, &[]);
            let warning = matches!(
                problem,
                Problem::PartTooLarge { .. }
                    | Problem::Unterminated
                    | Problem::HeaderTooLarge { .. }
            );
            let severity = if warning {
                Severity::Warning
            } else {
                Severity::Info
            };
            assert_eq!(loss.severity, severity, "{problem:?}");
            if let Some(part) = problem_part(&problem) {
                assert_eq!(loss.location, format!("part/{part}"), "{problem:?}");
                assert!(inside_forward(&format!("{part}.1"), &[part]));
            }
        }
    }
}
