// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The mail reader of Rezzer: one RFC 5322 message into the model.
//!
//! [`read_message`] reads one message with the facts its caller knows about it (the
//! [`MessageContext`]: the format it came in, the mailboxes it was met in, the account's
//! addresses, the copies a run met). [`MailReader`] is the [`Reader`] for a mail file given
//! alone, with a context that knows nothing beyond the file.
//!
//! The MIME parts are read by `mimeparts` (the only crate that reaches mail-parser), keys and
//! roles come from `mailstore`. Every name and link of a mail comes from the mail alone.

#![forbid(unsafe_code)]

mod body;
mod envelope;
mod parts;

/// The deepest nesting of MIME containers read in a mail, the mail's own multipart counted
/// (the `max_depth` of the mail's [`mimeparts::Caps`]: a mail of 10 nested multiparts is read
/// whole, one of 11 is cut). 10: the `mimeparts` default of 4 holds a mixed plus
/// alternative plus related tree, and each `message/rfc822` adds 2 (the forward part and the
/// multipart of the forwarded mail), so 4 + 2 x 3 lets every forward level the default
/// `Limits::max_container_depth` (3) allows fit. A deeper hostile mail costs a boundary search
/// budget of `MAIL_MIME_DEPTH + 1` times its length plus the floor (see
/// [`mimeparts::Caps::min_search_bytes`]): bounded, and measured in the tests.
pub const MAIL_MIME_DEPTH: u32 = 10;

use mailstore::{MailboxPath, MailboxRole};
use rezzer_limits::Budget;
use rezzer_model::{
    Completeness, FormatId, Loss, LossReason, MailCopies, ReadOptions, ReadOutcome, Reader,
    Severity, Source,
};

/// The file format a message was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceFormat {
    Eml,
    Emlx,
    Mbox,
    Maildir,
}

impl SourceFormat {
    /// The name in [`rezzer_model::MailFacts::source_format`] and in the tags.
    pub fn name(self) -> &'static str {
        match self {
            SourceFormat::Eml => "eml",
            SourceFormat::Emlx => "emlx",
            SourceFormat::Mbox => "mbox",
            SourceFormat::Maildir => "maildir",
        }
    }

    /// The source format of a file detected as `format`: `Emlx` and `Mbox` as they are, every
    /// other format (a mail file given alone) `Eml`.
    pub fn of(format: FormatId) -> SourceFormat {
        match format {
            FormatId::Emlx => SourceFormat::Emlx,
            FormatId::Mbox => SourceFormat::Mbox,
            _ => SourceFormat::Eml,
        }
    }
}

/// Why the bytes of a part of a partial `.emlx` are not at hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartialError {
    /// There is no file for the part (or no path can be built for it).
    Missing(String),
    /// The file is larger than the `max_bytes` asked for: nothing of it was read.
    TooLarge,
    /// There is a file that could not be read.
    Unreadable(String),
}

/// The bytes of the parts a partial `.emlx` keeps outside the file.
pub trait PartialFiles {
    /// The decoded bytes of part `part_id` (an IMAP-style id, `2`, `1.3`), or why there are
    /// none. An implementation reads at most `max_bytes` bytes (the part limit and what is left
    /// of the unpacked budget): it checks the size of the file first and answers
    /// [`PartialError::TooLarge`] for a larger one, before any of it is in memory, and reads
    /// through a bounded reader so a file that grows meanwhile is still cut. The mail reader
    /// enforces the limit too: a longer answer is dropped with a Limit loss.
    fn part_bytes(&self, part_id: &str, max_bytes: u64) -> Result<Vec<u8>, PartialError>;
}

/// What the caller knows about one message beyond its bytes.
pub struct MessageContext<'a> {
    pub source_format: SourceFormat,
    /// The mailboxes the message was met in, sorted; empty when unknown.
    pub folders: Vec<MailboxPath>,
    /// The role of the mailbox of the primary copy.
    pub role: MailboxRole,
    /// Another copy of the mail the run met lies in a Sent mailbox: the mail is the account's
    /// own and is `sent`, whatever the role of the primary copy's mailbox (a Gmail IMAP store
    /// keeps every sent mail in All Mail and in Sent Mail; the copy order reads the one
    /// outside Sent). `false` for a caller that met one copy.
    pub sent_copy: bool,
    /// The account addresses are the user's own list (`--account-address`, the config), not
    /// learned from Sent mailboxes: a copy in a Sent mailbox then makes the mail `sent` only
    /// when its From is one of them. `false` without such a list.
    pub accounts_given: bool,
    /// The mailbox of the copy that is read, for the resource; `None`: the first of the sorted
    /// `folders` (a caller that met one copy).
    pub mailbox: Option<MailboxPath>,
    /// The account folder the store layout shows (Apple Mail's `V<n>/<account>/`), for
    /// [`rezzer_model::MailFacts::account`]; `None` when the layout shows none.
    pub account: Option<String>,
    /// The account's own addresses, lowercased.
    pub account_addresses: &'a [String],
    /// The `X-Gmail-Labels` labels of the copies the run met, as written; empty for a caller
    /// that met one copy. They join the read message's own labels in
    /// [`rezzer_model::MailFacts::labels`], as the folders of every copy join `folders`.
    pub labels: Vec<String>,
    /// The message is one of a Takeout export ([`mailstore::is_takeout`]: an mbox file of at
    /// least two messages that all carry `X-Gmail-Labels`, outside a Thunderbird profile):
    /// only then are its own labels read, its `Sent` label included. `false` for any other
    /// message and for a mail given alone.
    pub takeout: bool,
    /// How many copies of the message the run met; `None` for one copy.
    pub copies: Option<MailCopies>,
    /// The parts a partial `.emlx` keeps outside the file. `Sync`, so a caller can hand the
    /// context to a read that runs inside the pipeline (its read function is `Sync`).
    pub partial: Option<&'a (dyn PartialFiles + Sync)>,
    /// 0 for a mail of its own, n for a mail forwarded n levels deep.
    pub depth: u32,
    /// Info losses the caller found about the message (for example an mbox separator line
    /// without a date); appended to the losses of the read.
    pub notes: Vec<Loss>,
    /// (part bytes, media type as a hint): true when the pipeline has a reader for the format
    /// the bytes are detected as by content.
    pub reads: &'a (dyn Fn(&[u8], &str) -> bool + Sync),
    /// `Some(d)`: the direction an earlier read fixed (`d` may be `None`); `None`: decide it
    /// from the role, the Gmail labels and the account's addresses.
    pub known_direction: Option<Option<String>>,
}

/// The `reads` of a context that knows no reader: no part is read.
fn no_reader(_: &[u8], _: &str) -> bool {
    false
}

impl MessageContext<'static> {
    /// The context of a mail file given alone: no folder, role `Unknown`, no account
    /// addresses, one copy, no partial files, depth 0, no notes, no reader for parts.
    pub fn alone(source_format: SourceFormat) -> MessageContext<'static> {
        MessageContext {
            source_format,
            folders: Vec::new(),
            role: MailboxRole::Unknown,
            sent_copy: false,
            accounts_given: false,
            mailbox: None,
            account: None,
            account_addresses: &[],
            labels: Vec::new(),
            takeout: false,
            copies: None,
            partial: None,
            depth: 0,
            notes: Vec::new(),
            reads: &no_reader,
            known_direction: None,
        }
    }
}

/// The result of reading one message: its document, and the parts that are read as documents
/// of their own.
#[derive(Debug, Clone)]
pub struct MailRead {
    pub outcome: ReadOutcome,
    pub derived: Vec<DerivedPart>,
}

/// What a derived part is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DerivedKind {
    /// A file attached to the mail (`attachment/<key>`).
    Attachment,
    /// A mail attached as `message/rfc822` (`mail/<key>`).
    Forward,
}

/// A part of a message that is read as a document of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedPart {
    pub kind: DerivedKind,
    /// The IMAP-style id of the part (`2`, `1.3`).
    pub part: String,
    /// The file name the part gives, decoded.
    pub name: Option<String>,
    /// The media type, lowercase, without parameters.
    pub mime: String,
    /// The transfer-decoded bytes.
    pub bytes: Vec<u8>,
    /// The SHA-256 of `bytes`, lowercase hex.
    pub sha256: String,
    /// The key of the part's document.
    pub key: String,
}

/// Reads one message with what the caller knows about it.
pub fn read_message(
    src: &Source,
    ctx: &MessageContext<'_>,
    opts: &ReadOptions,
    budget: &Budget,
) -> MailRead {
    envelope::read(src, ctx, opts, budget)
}

/// The key of a message, known before its read, with the bytes it is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKey {
    /// The key [`read_message`] gives in [`rezzer_model::MailFacts::key`].
    pub key: String,
    /// The SHA-256 of the message bytes (for an `.emlx` the counted range, without the count
    /// line and the property list), lowercase hex.
    pub sha256: String,
    /// The size of the message bytes.
    pub size: u64,
}

/// The key [`read_message`] gives the message in `bytes` in [`rezzer_model::MailFacts::key`]
/// (`name` and `source_format` as in the read's [`Source`] and [`MessageContext`]), known
/// before the read: the name of the mail's document (`mail/<key>`). An `.emlx` is framed as
/// the read frames it; the hash and size are those of the framed message. `None` when the
/// bytes hold no message, so the read gives no key either. The key is made with fixed caps,
/// as the read makes it, so no limit changes it.
pub fn message_key(bytes: &[u8], name: &str, source_format: SourceFormat) -> Option<MessageKey> {
    envelope::message_key(bytes, name, source_format)
}

/// Whether the header block `head` (a message's header, as an mbox split keeps it) holds an
/// `X-Gmail-Labels` field with a value: one message's share of the support
/// [`mailstore::is_takeout`] counts. `false` when it is no header block.
pub fn head_has_gmail_labels(head: &[u8]) -> bool {
    mimeparts::parse(head, &mimeparts::Caps::default())
        .is_ok_and(|m| m.envelope.gmail_labels.is_some())
}

/// The Message-ID and key a mail in `bytes` gets as a forward of the mail that holds it, the
/// same [`rezzer_model::MailRef`] a `message/rfc822` part gives in
/// [`rezzer_model::MailFacts::forwards`]. For a part that holds a mail under another type (an
/// `.eml` sent as `application/octet-stream`). `None` when the bytes hold no mail header.
pub fn forward_ref(bytes: &[u8]) -> Option<rezzer_model::MailRef> {
    let (id, key) = envelope::forward_key(bytes)?;
    Some(rezzer_model::MailRef {
        id: id.unwrap_or_default(),
        key: key.as_str().to_string(),
    })
}

/// The reader of a mail file given alone (`.eml`, `.emlx`): [`read_message`] with
/// [`MessageContext::alone`], read as any file. Nothing writes the parts of such a read as
/// documents of their own (only a caller of [`read_message`] that takes
/// [`MailRead::derived`] does: `rezzer_mail`), so it links none of them
/// ([`unlink_unwritten_parts`]): a mail sent as data and a mail read as an attachment.
#[derive(Debug, Clone, Copy, Default)]
pub struct MailReader;

impl Reader for MailReader {
    fn id(&self) -> &'static str {
        READER_ID
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Eml, FormatId::Emlx]
    }

    fn read_elsewhere(&self) -> &'static [(FormatId, &'static str)] {
        &[(FormatId::Mbox, MBOX_ELSEWHERE)]
    }

    fn read(&self, src: &Source, opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        let ctx = MessageContext::alone(SourceFormat::of(src.format));
        let mut outcome = read_message(src, &ctx, opts, budget).outcome;
        unlink_unwritten_parts(&mut outcome);
        outcome
    }
}

/// Why an mbox file is not read as one file (`MailReader` reads one message): it is a
/// mailbox, read from its path into an output folder (`rezzer convert`, `rezzer read -o`, MCP
/// `rez` with a path and `output_dir`). Said by a plain file read of an mbox
/// (`Pipeline::run_path`, `rez` with data) and by `rezzer inspect`, so every path names the
/// same reason. A read without an output folder (`read_inline`) refuses a mailbox of more than
/// one mail with its own message.
pub const MBOX_ELSEWHERE: &str = "An mbox file is a mailbox. Rezzer reads it from its path into \
                                  an output folder (rezzer convert, rezzer read -o, or rez with \
                                  path and output_dir), not as one file.";

/// Why [`unlink_unwritten_parts`] gives its loss: the end of the loss text, after the count of
/// parts, so a caller that knows a more exact reason can find the loss and say it.
pub const UNWRITTEN_PARTS: &str = "this read of the mail writes no documents for its parts";

/// The relation of a link to a part of a mail: an attachment or a forwarded mail.
const HAS_ATTACHMENT: &str = "has_attachment";

/// For a read whose parts are not written as documents of their own: their `has_attachment`
/// links go and the attachments keep no key (so no `attachment/<key>` points to nothing), the
/// facts still list them with their hash, and a Warning says how many are not read; the read
/// is then partial. Without such links nothing changes.
pub fn unlink_unwritten_parts(outcome: &mut ReadOutcome) {
    let document = &mut outcome.document;
    let before = document.facets.links.len();
    document.facets.links.retain(|l| l.kind != HAS_ATTACHMENT);
    let n = before - document.facets.links.len();
    if n == 0 {
        return;
    }
    if let Some(mail) = &mut document.facets.mail {
        for a in &mut mail.attachments {
            a.key.clear();
        }
    }
    let parts = if n == 1 {
        "1 part it holds is not read as a document of its own".to_string()
    } else {
        format!("{n} parts it holds are not read as documents of their own")
    };
    document.losses.push(Loss {
        location: "document".to_string(),
        what: format!("{parts}: {UNWRITTEN_PARTS}"),
        why: LossReason::Unsupported,
        severity: Severity::Warning,
    });
    if outcome.completeness == Completeness::Complete {
        outcome.completeness = Completeness::Partial;
    }
}

/// The id of the mail reader in [`rezzer_model::SourceInfo::reader`].
const READER_ID: &str = "mail";
