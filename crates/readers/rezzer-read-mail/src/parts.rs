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

use mailstore::{attachment_key, is_key_safe};
use mimeparts::{Caps, Message, Part, PartRole, Problem};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Cell, DocLink, Inline, Loss, LossReason, MailAttachment, MailRef, Severity,
};
use sha2::{Digest, Sha256};

use crate::envelope::{forward_key, header_loss, loss};
use crate::{DerivedKind, DerivedPart, MAIL_MIME_DEPTH, MessageContext};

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

/// Whether `part` is shown as body text: a text or HTML part in the body lists of its
/// message (RFC 8621 section 4.1.4, as `mimeparts` gives them). Such a part is never in the
/// parts table and never derived; every other part of the scope is listed. The body choice
/// (Task 10b-1) picks among these parts only, so no part is both or neither.
pub(crate) fn is_body_text(part: &Part) -> bool {
    in_scope(part)
        && !is_forward(part)
        && matches!(
            part.role,
            PartRole::TextBody | PartRole::HtmlBody | PartRole::Copied
        )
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
/// A problem of a part inside a forward is the forward's own read's (none here).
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
            if problem_part(problem).is_some_and(|id| inside_forward(id, &forwards)) {
                return None;
            }
            let top = single.then(|| as_top_block(problem)).flatten();
            let problem = top.as_ref().unwrap_or(problem);
            Some(header_loss(problem, caps).unwrap_or_else(|| part_loss(problem, caps)))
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
        Problem::PartsCut { .. } | Problem::Unterminated | Problem::ListCut { .. } => None,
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
fn part_loss(problem: &Problem, caps: &Caps) -> Loss {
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
        Problem::HeadersTotalCut { part, parts, .. } => loss(
            &at(part),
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

/// Whether `part` is S/MIME enveloped (encrypted) data, RFC 8551 section 3.2.2 (and
/// `authEnveloped-data` of RFC 8551 section 3.4, compared without case).
fn is_smime_encrypted(part: &Part) -> bool {
    matches!(
        part.media_type.as_str(),
        "application/pkcs7-mime" | "application/x-pkcs7-mime"
    ) && part.params.iter().any(|(name, value)| {
        name == "smime-type"
            && (value.eq_ignore_ascii_case("enveloped-data")
                || value.eq_ignore_ascii_case("authenveloped-data"))
    })
}

/// The id of the part after `id` in the same multipart (`2.1` gives `2.2`).
fn next_sibling(id: &str) -> Option<String> {
    let (prefix, last) = match id.rsplit_once('.') {
        Some((prefix, last)) => (Some(prefix), last),
        None => (None, id),
    };
    let next = last.parse::<u64>().ok()?.checked_add(1)?;
    Some(match prefix {
        Some(prefix) => format!("{prefix}.{next}"),
        None => next.to_string(),
    })
}

/// The encrypted parts of the mail itself, and one loss per encrypted container.
///
/// A `multipart/encrypted` (RFC 1847) is not listed itself (`mimeparts` lists leaves only):
/// with PGP (RFC 3156) its first part is the `application/pgp-encrypted` control part and the
/// second holds the ciphertext; a top-level one with another protocol is found by the mail's
/// own `Content-Type`, and all its parts are encrypted. An S/MIME part is encrypted when its
/// `smime-type` says enveloped data. A `multipart/signed` is not encrypted: it is read.
fn encrypted_parts(message: &Message, losses: &mut Vec<Loss>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for part in message.parts.iter().filter(|p| in_scope(p)) {
        if is_smime_encrypted(part) {
            ids.push(part.id.clone());
            losses.push(encrypted_loss(&format!("part/{}", part.id)));
        } else if part.media_type == "application/pgp-encrypted" {
            ids.push(part.id.clone());
            let payload = next_sibling(&part.id)
                .filter(|next| message.parts.iter().any(|p| &p.id == next && in_scope(p)));
            let at = payload.clone().unwrap_or_else(|| part.id.clone());
            losses.push(encrypted_loss(&format!("part/{at}")));
            ids.extend(payload);
        }
    }
    let top_encrypted = message.header("Content-Type").is_some_and(|value| {
        value
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("multipart/encrypted")
    });
    let top_parts = || {
        message
            .parts
            .iter()
            .filter(|p| in_scope(p) && !p.id.contains('.'))
    };
    if top_encrypted && !top_parts().any(|p| ids.contains(&p.id)) {
        ids.extend(top_parts().map(|p| p.id.clone()));
        losses.push(encrypted_loss("body"));
    }
    ids
}

fn encrypted_loss(location: &str) -> Loss {
    loss(
        location,
        ENCRYPTED.to_string(),
        LossReason::Encrypted,
        Severity::Warning,
    )
}

/// The parts of the mail itself: the parts table, the attachments and forwards with their
/// links, the derived parts, and the losses of encrypted parts, of forwards that are not read
/// and of a table cut by the element budget.
///
/// Derived (read as documents of their own): every forward that has its bytes and is within
/// the container depth (`ctx.depth` against `Limits::max_container_depth`); every attachment
/// (a part with a file name or an `attachment` disposition) that has its bytes; and every
/// other part that has its bytes and that `ctx.reads` says Rezzer has a reader for (a
/// calendar, a vCard, a delivery report). Never derived: body text, encrypted parts, detached
/// signatures (listed, as spec section 5 lists them), and parts without bytes (cut or in an
/// unknown transfer encoding; their problem is the loss). A part without bytes has no size,
/// hash or key: nothing is written in place of a value that is not known.
pub(crate) fn read_parts(
    message: &Message,
    ctx: &MessageContext<'_>,
    budget: &Budget,
    losses: &mut Vec<Loss>,
) -> PartsRead {
    let encrypted = encrypted_parts(message, losses);
    let mut out = PartsRead::default();
    let mut rows: Vec<Vec<Cell>> = vec![row(["Part", "Type", "Name", "Size", "Role"])];
    let mut unlisted: u64 = 0;
    let max_depth = budget.limits().max_container_depth;
    for part in message.parts.iter().filter(|p| in_scope(p)) {
        if is_body_text(part) {
            continue;
        }
        let kind = kind(part, &encrypted);
        let size = part
            .bytes()
            .map(|b| b.len() as u64)
            .or((part.decoded_len > 0).then_some(part.decoded_len));
        if unlisted > 0 || budget.add_elements(ROW_ELEMENTS).is_err() {
            unlisted += 1;
        } else {
            rows.push(row([
                part.id.as_str(),
                part.media_type.as_str(),
                part.filename.as_deref().unwrap_or_default(),
                &size.map(|s| s.to_string()).unwrap_or_default(),
                kind.name(),
            ]));
        }
        let Some(bytes) = part.bytes() else {
            continue;
        };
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
            Kind::Encrypted | Kind::Signature => {}
            Kind::Attachment => attachment(part, bytes, &mut out),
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

fn kind(part: &Part, encrypted: &[String]) -> Kind {
    if is_forward(part) {
        Kind::Forward
    } else if encrypted.contains(&part.id) {
        Kind::Encrypted
    } else if SIGNATURE_TYPES.contains(&part.media_type.as_str()) {
        Kind::Signature
    } else if part.role == PartRole::MediaBody {
        Kind::Inline
    } else if part.filename.is_some() || part.disposition.as_deref() == Some("attachment") {
        Kind::Attachment
    } else if part.role == PartRole::Dropped {
        Kind::NotShown
    } else {
        Kind::Other
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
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

    #[test]
    fn next_sibling_counts_the_last_segment() {
        assert_eq!(next_sibling("1").as_deref(), Some("2"));
        assert_eq!(next_sibling("2.1").as_deref(), Some("2.2"));
        assert_eq!(next_sibling("x"), None);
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
        ] {
            let loss = part_loss(&problem, &caps);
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
