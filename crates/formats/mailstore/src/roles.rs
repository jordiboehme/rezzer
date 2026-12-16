// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which mailbox is a sent mailbox, folder tags and Gmail labels.
//!
//! A wrong Sent role files the user's own mail as received, or the reverse, so the match is
//! strict: the last segment of the [`MailboxPath`] must equal one of [`SENT_NAMES`] as a whole,
//! after NFC and a Unicode lowercase. `Sentinel`, `Unsent`, `Sent-old` and `Sent 2019` are not
//! sent; neither is a folder below `Sent` (`Sent/2019`), because its last segment is `2019`.
//! The parent is not looked at: `[Gmail]/Sent Mail` and `Work/Sent` both end in a sent name.
//! The layouts' fixed Sent names (`Sent Messages.mbox` of Apple Mail, `.Sent` of Maildir++)
//! reach this module with `.mbox` and the leading dot already taken off by [`crate::mailbox_path`].
//! No account file is read.
//!
//! Tags come from [`fold_tag`], which is deterministic and gives the same tag for NFC and NFD
//! input. Two different folders can fold to one tag (`A B` and `a-b`): a tag only joins labels,
//! never mails, so such a join is harmless; nothing may use a tag as a key.

use crate::MailboxPath;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Names of sent mailboxes, matched on the last mailbox segment after NFC and Unicode
/// lowercase. The nine names of the spec plus the forms Outlook, Gmail IMAP and Apple Mail
/// write in the same languages; a longer list would only add guesses.
pub const SENT_NAMES: &[&str] = &[
    "Sent",
    "Sent Items",
    "Sent Messages",
    "Sent Mail",
    "Gesendet",
    "Gesendete Objekte",
    "Gesendete Elemente",
    "Envoyés",
    "Éléments envoyés",
    "Enviados",
    "Elementos enviados",
    "Inviati",
    "Posta inviata",
    "Verzonden",
    "Verzonden items",
];

/// NFC, then Unicode lowercase (full mapping, so `ß` stays and `İ` expands).
fn fold_name(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// The last segment of `path` is one of [`SENT_NAMES`] as a whole (see the module doc).
pub fn is_sent_mailbox(path: &MailboxPath) -> bool {
    let Some(last) = path.0.last() else {
        return false;
    };
    let folded = fold_name(last);
    SENT_NAMES.iter().any(|n| fold_name(n) == folded)
}

/// The role of a mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxRole {
    /// A sent mailbox ([`is_sent_mailbox`]).
    Sent,
    /// A recognized mailbox that is not Sent: a Maildir, an Apple mailbox, an mbox in a store.
    Other,
    /// A loose file with no layout, or an empty path.
    Unknown,
}

/// The role of `path`. `recognized`: the path is a mailbox of a known layout. `Sent` wins
/// whatever the layout; an empty path is `Unknown` even when recognized.
pub fn mailbox_role(path: &MailboxPath, recognized: bool) -> MailboxRole {
    if is_sent_mailbox(path) {
        MailboxRole::Sent
    } else if recognized && !path.0.is_empty() {
        MailboxRole::Other
    } else {
        MailboxRole::Unknown
    }
}

/// Folds `raw` to a tag part: NFC first (so NFC and NFD input agree), lowercase, `ä ö ü` to
/// `ae oe ue`, `ß` to `ss`, other accents removed (NFD, marks dropped), every run of other
/// characters one `-`, none at the ends. `None` when nothing is left.
pub fn fold_tag(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in raw.nfc().flat_map(|c| c.to_lowercase()) {
        let spelled: &str = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'ß' => "ss",
            _ => "",
        };
        let letters: Vec<char> = if spelled.is_empty() {
            // Accents off: decompose, drop the marks. A lone mark neither joins nor splits.
            std::iter::once(c)
                .nfd()
                .filter(|d| !is_combining_mark(*d))
                .collect()
        } else {
            spelled.chars().collect()
        };
        for d in letters {
            if d.is_alphanumeric() {
                if pending_dash && !out.is_empty() {
                    out.push('-');
                }
                pending_dash = false;
                out.push(d);
            } else {
                pending_dash = true;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The tag of a folder: `folder-` plus the folded segments joined by `-`. Segments with
/// nothing left are skipped; `None` when no segment is left.
pub fn folder_tag(path: &MailboxPath) -> Option<String> {
    let parts: Vec<String> = path.0.iter().filter_map(|s| fold_tag(s)).collect();
    (!parts.is_empty()).then(|| format!("folder-{}", parts.join("-")))
}

/// The fewest messages an mbox file needs to count as a Takeout export. Reason: Google Takeout
/// writes `X-Gmail-Labels` on every message, so the evidence is support across the file (every
/// message carries the field), never one message: one message with the field is a header its
/// sender could have written, so a file of one message is no support.
pub const TAKEOUT_MIN_MESSAGES: u64 = 2;

/// Whether an mbox file of `messages` messages, `labelled` of them with an `X-Gmail-Labels`
/// field, is a Takeout export (spec line 108; plan's call 3): at least
/// [`TAKEOUT_MIN_MESSAGES`] messages, every one labelled. Only then are its labels Gmail's
/// filing; in any other file the field is ignored for every message.
pub fn is_takeout(messages: u64, labelled: u64) -> bool {
    messages >= TAKEOUT_MIN_MESSAGES && labelled == messages
}

/// Whether an mbox file loses its labels only because not all of it was read: of its
/// `messages` (at least [`TAKEOUT_MIN_MESSAGES`]), `read` were read, every one of them
/// labelled, but a message was not read (`read < messages`) or the walk was `cut`. Such a file
/// may be a Takeout export, but the support is not known ([`is_takeout`]), so its labels are
/// not kept; the caller names that in each message's document instead of dropping them without
/// a word.
pub fn labels_unknown(messages: u64, read: u64, labelled: u64, cut: bool) -> bool {
    messages >= TAKEOUT_MIN_MESSAGES && read > 0 && labelled == read && (cut || read < messages)
}

/// The note of a message whose file loses its labels ([`labels_unknown`]). No count is in it:
/// the note stays the same while the file's support stays unknown.
pub const LABELS_UNKNOWN: &str = "the X-Gmail-Labels of this mbox file are not read: not every \
                                  message of the file was read, so it is not known to be a \
                                  Google Takeout export";

/// What one `X-Gmail-Labels` label gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GmailLabel {
    /// `Sent`: the sent role, and the caller adds `label-sent`.
    Sent,
    /// The whole tag, `label-` included (`label-inbox`, `label-work-2020`).
    Tag(String),
    /// No tag: labels that change after the read (`Important`, `Starred`, `Opened`, `Unread`,
    /// `Archived`), Gmail's own guesses (`Category ...`), sync markers (`IMAP_...`) and labels
    /// with nothing left after folding.
    Skip,
}

/// Maps one label (no surrounding quotes, as [`parse_gmail_labels`] returns it). Matching is by
/// whole name, case-folded: `Important stuff` is the user's label, `Important` is not.
pub fn gmail_label(label: &str) -> GmailLabel {
    let label = label.trim();
    let folded = fold_name(label);
    match folded.as_str() {
        "sent" => return GmailLabel::Sent,
        "important" | "starred" | "opened" | "unread" | "archived" => return GmailLabel::Skip,
        _ => {}
    }
    if folded.starts_with("category ") || folded.starts_with("imap_") {
        return GmailLabel::Skip;
    }
    match fold_tag(label) {
        Some(t) => GmailLabel::Tag(format!("label-{t}")),
        None => GmailLabel::Skip,
    }
}

/// Splits an `X-Gmail-Labels` value (already unfolded and decoded by the caller) at commas.
/// A double quote starts a quoted label in which commas are text and `\"` and `\\` are the
/// character after the backslash. Labels are trimmed, empty ones dropped, order kept, no
/// dedup. One pass over the input: linear, never panics. An unclosed quote takes the rest of
/// the input as the end of that one label (commas included); a trailing backslash is kept.
pub fn parse_gmail_labels(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = raw.chars();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        let t = cur.trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
        cur.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => match chars.clone().next() {
                Some(n @ ('"' | '\\')) => {
                    cur.push(n);
                    chars.next();
                }
                _ => cur.push('\\'),
            },
            ',' if !quoted => flush(&mut cur, &mut out),
            _ => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    out
}
