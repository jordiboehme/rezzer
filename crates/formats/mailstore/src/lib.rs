// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Keys for mails, threads and attachments, derived from the mail alone, a bounded splitter
//! for mbox files ([`Splitter`]), the framing of Apple Mail `.emlx` files ([`parse_emlx`]),
//! Maildir names ([`unique_name`]) and mailbox store layouts ([`classify_dir`],
//! [`mailbox_path`]), sent mailbox names, folder tags and Gmail labels ([`is_sent_mailbox`],
//! [`folder_tag`], [`gmail_label`]) and quoted history and reply headers in a text body
//! ([`segments`]). Nothing here reads a file: callers pass bytes and folder listings.
//!
//! A key is the first [`KEY_HEX`] (24) lowercase hex digits, 96 bits, of a SHA-256. For n
//! mails the chance that any two share a key is about n^2 / 2^97: for 4 million mails in one
//! knowledge base 1.0e-16 (80 bits would give 6.6e-12). Lowercase hex because Crystalline
//! lowercases permalinks and APFS folds case; a hex key never equals a reserved name such as
//! `index`, `log` or `overview`.
//!
//! A mail with a Message-ID gets [`id_key`] over its [`normalize_id`] form; a mail without
//! gets [`content_key`] (or [`raw_content_key`] when its first part has no decoded bytes). The
//! hash inputs start with different prefixes, so no two kinds of key are ever equal. Keys come only from the mail, never from a path, a folder or
//! the order of reading. Never derive a key from a value that is not normalized: a wrong
//! merge of two mails into one key is a wrong value.

#![forbid(unsafe_code)]

mod emlx;
mod ids;
mod layout;
mod maildir;
mod mbox;
mod quotes;
mod roles;
pub use emlx::{
    EMLX_COUNT_LINE_BYTES, Emlx, EmlxError, emlx_count_line, parse_emlx, partial_part_path,
    plist_follows,
};
pub use ids::{
    ContentKeyInput, KEY_HEX, MailKey, attachment_key, content_key, id_key, is_key_safe,
    normalize_id, raw_content_key, thread_key,
};
pub use layout::{DirEntry, DirKind, MailboxPath, classify_dir, mailbox_path};
pub use maildir::{
    INFO_SEPARATORS, is_maildir, is_maildir_name, is_maildir_program_file, maildirpp_path,
    unique_name,
};
pub use mbox::{
    LINE_PIECE_BYTES, MboxCaps, MboxEntry, MboxEvent, Separator, Splitter, parse_separator, unquote,
};
pub use quotes::{
    OUTLOOK_LABEL_WINDOW, Segment, is_reply_header, opens_outlook_block, outlook_block, segments,
};
pub use roles::{
    GmailLabel, LABELS_UNKNOWN, MailboxRole, SENT_NAMES, TAKEOUT_MIN_MESSAGES, fold_tag,
    folder_tag, gmail_label, is_sent_mailbox, is_takeout, labels_unknown, mailbox_role,
    parse_gmail_labels,
};
