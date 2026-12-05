// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Maildir file and folder names.
//!
//! A Maildir is a folder with `cur/`, `new/` and `tmp/`. A message file is named
//! `<unique>:2,<flags>` in `cur/` and `<unique>` in `new/`; the unique name stays when the
//! flags change or the file moves from `new/` to `cur/` (the Maildir spec). Maildir++ keeps
//! the other mailboxes of an account as `.Name.Child` folders in the Maildir root.

use crate::layout::{DirEntry, is_safe_segment};

/// The separators that start the info part of a Maildir file name: `:2,` from the Maildir
/// spec, and `!2,` as tools write it on file systems that forbid `:`.
const INFO_SEPARATORS: [&str; 2] = [":2,", "!2,"];

/// The unique name of a Maildir message file: the name before the first `:2,` or `!2,`, so a
/// flag change or a move from `new/` to `cur/` keeps it. A name with neither is its own unique
/// name. The first separator counts, so adding flags to any name never changes its unique name.
pub fn unique_name(file_name: &str) -> &str {
    let cut = INFO_SEPARATORS
        .iter()
        .filter_map(|sep| file_name.find(sep))
        .min()
        .unwrap_or(file_name.len());
    &file_name[..cut]
}

/// A folder is a Maildir when it holds the folders `cur` and `new` (the Maildir spec; `tmp`
/// holds mail still being written, so it is neither needed nor read). Names are compared
/// exactly: Maildir writers use these lowercase names.
pub fn is_maildir(entries: &[DirEntry]) -> bool {
    let has = |name: &str| entries.iter().any(|e| e.dir && e.name == name);
    has("cur") && has("new")
}

/// The mailbox path of a Maildir++ folder: `.Archive.2019` is `["Archive", "2019"]`.
///
/// `None` when the name does not start with `.` or a part is not a safe name: empty (`.`,
/// `..`, `.Archive..2019`, `.Archive.`), only dots, or holding `/`, `\` or NUL. The caller
/// keeps such a folder's name as text instead of guessing a split.
pub fn maildirpp_path(dir_name: &str) -> Option<Vec<String>> {
    let rest = dir_name.strip_prefix('.')?;
    let parts: Vec<String> = rest.split('.').map(str::to_string).collect();
    parts.iter().all(|p| is_safe_segment(p)).then_some(parts)
}
