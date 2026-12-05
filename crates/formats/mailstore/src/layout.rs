// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mailbox store layouts, recognized by the names in a folder listing.
//!
//! Nothing here touches the file system: the caller walks the folders and passes each
//! folder's name and listing. No account or settings file is read; the layouts are told
//! apart by names alone:
//!
//! - Maildir: a folder with `cur/` and `new/` ([`is_maildir`]). Its mailbox is `INBOX` (Dovecot
//!   and Courier name the root so); its Maildir++ `.Name.Child` folders are `Name/Child`.
//! - Apple Mail: `V<n>/<account uuid>/<name>.mbox/`, a mailbox being a `.mbox` folder with
//!   `Info.plist`, `Messages/`, a `<uuid>/` data folder or child mailboxes.
//! - Thunderbird: an account folder of mbox files with `.msf` summaries, the children of the
//!   mbox file `Name` in the folder `Name.sbd/`.
//!
//! A [`MailboxPath`] is relative to its account: the levels up to and including the account
//! root are dropped, so the mailbox is named as the mail program names it. A wrong path is a
//! wrong value (two folders with one path merge their mailboxes); the tests check that the
//! folders of one store never share a path.

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// The entry's name as listed.
    pub name: String,
    /// The entry is a folder.
    pub dir: bool,
}

/// What a folder is in a mail store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirKind {
    /// A Maildir (`cur/` and `new/`): one mailbox, a root or a Maildir++ child.
    Maildir,
    /// An Apple Mail mailbox folder (`<name>.mbox/`).
    AppleMailbox,
    /// An Apple Mail store root (`V<n>/`) or account folder (`V<n>/<uuid>/`).
    AppleStore,
    /// A Thunderbird account folder or a `<name>.sbd/` folder of child mailboxes.
    ThunderbirdChildren,
    /// Any other folder.
    Plain,
}

/// A mailbox's path, segment by segment, relative to its account. Sorting is by segments, so a
/// mailbox comes right before its children. No segment is empty, only dots, or holds `/`, `\`
/// or NUL, so the segments can be joined with `/` and joined to a folder.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MailboxPath(pub Vec<String>);

/// The Maildir root's mailbox name, as Dovecot and Courier give it.
const INBOX: &str = "INBOX";
/// The suffix of an Apple Mail mailbox folder.
const MBOX_SUFFIX: &str = ".mbox";
/// The suffix of a Thunderbird folder holding the children of the mbox file of the same stem.
const SBD_SUFFIX: &str = ".sbd";
/// The suffix of a Thunderbird summary file, one next to each mbox file.
const MSF_SUFFIX: &str = ".msf";
/// The Maildir folders that hold message files, never mailboxes (the Maildir spec).
const MAILDIR_STORAGE: [&str; 3] = ["cur", "new", "tmp"];

/// What kind of folder `name` with the listing `entries` is. Cues in the listing come first
/// (Maildir folders, Apple Mail's files), cues in the name after.
pub fn classify_dir(name: &str, entries: &[DirEntry]) -> DirKind {
    let has_dir = |pred: &dyn Fn(&str) -> bool| entries.iter().any(|e| e.dir && pred(&e.name));
    let has_file = |pred: &dyn Fn(&str) -> bool| entries.iter().any(|e| !e.dir && pred(&e.name));
    if crate::is_maildir(entries) {
        return DirKind::Maildir;
    }
    if ends_with_ci(name, MBOX_SUFFIX) {
        // Apple Mail's "Export Mailbox" writes `<name>.mbox/` holding one mbox file named
        // `mbox`: an mbox container, not a mailbox folder.
        let export = has_file(&|n| n == "mbox");
        // Apple Mail writes `Info.plist` and `Messages/` (older stores) or `<uuid>/Data/`
        // (V3 and later) into a mailbox; a mailbox with children holds `.mbox` folders.
        let cue = has_file(&|n| n == "Info.plist")
            || has_dir(&|n| n == "Messages" || is_uuid(n) || ends_with_ci(n, MBOX_SUFFIX));
        if cue && !export {
            return DirKind::AppleMailbox;
        }
    }
    // `V2` to `V10` so far: Apple Mail numbers its store by format version. The account
    // folders below it are named by UUID and hold the `.mbox` folders.
    if (is_version_dir(name) && has_dir(&is_uuid))
        || (is_uuid(name) && has_dir(&|n| ends_with_ci(n, MBOX_SUFFIX)))
    {
        return DirKind::AppleStore;
    }
    if ends_with_ci(name, SBD_SUFFIX)
        || has_file(&|n| ends_with_ci(n, MSF_SUFFIX))
        || has_dir(&|n| ends_with_ci(n, SBD_SUFFIX))
    {
        return DirKind::ThunderbirdChildren;
    }
    DirKind::Plain
}

/// The mailbox path of the last of `levels`, the folders from the run root down, each with
/// its [`classify_dir`] kind. The last level may be an mbox file (`Plain`).
///
/// - An Apple store or account folder, a Thunderbird account folder (a `ThunderbirdChildren`
///   not named `.sbd`) and a Maildir root drop every level above and themselves; a Maildir
///   root is `INBOX` until a child follows.
/// - A `.Name.Child` folder right below a Maildir is `Name/Child` ([`crate::maildirpp_path`]),
///   not below `INBOX`; another Maildir below one (Dovecot's `LAYOUT=fs`) is its name.
/// - `.mbox` and `.sbd` are taken off the name.
/// - The storage below a mailbox (`cur`, `new`, `tmp` of a Maildir; `<uuid>/Data/...` of an
///   Apple mailbox) is skipped with everything below it.
///
/// Names are kept as text. A name that would not be one safe segment keeps its suffix
/// (`..mbox` stays `..mbox`), a Maildir++ name that does not split (`.Archive..2019`) or would
/// read as the root (`.INBOX`) stays whole, and names no listing gives (empty, only dots,
/// with `/`, `\` or NUL) are escaped as `%XX` (`%` itself as `%25`; empty as `%`), so two
/// different names never give one segment.
pub fn mailbox_path(levels: &[(String, DirKind)]) -> MailboxPath {
    let mut out: Vec<String> = Vec::new();
    // `out` is the root's `INBOX` and gives way to the first mailbox below the root.
    let mut inbox_only = false;
    let mut last_kept: Option<DirKind> = None;
    for (name, kind) in levels {
        let parent = last_kept;
        let storage = match parent {
            Some(DirKind::Maildir) => MAILDIR_STORAGE.contains(&name.as_str()),
            Some(DirKind::AppleMailbox) => *kind != DirKind::AppleMailbox,
            _ => false,
        };
        if storage {
            break;
        }
        let below_maildir = parent == Some(DirKind::Maildir);
        if below_maildir && name.starts_with('.') {
            match maildirpp_segments(name) {
                Some(parts) => {
                    out.clear();
                    inbox_only = false;
                    for p in &parts {
                        out.push(escape_segment(p));
                    }
                }
                None => push(&mut out, &mut inbox_only, name),
            }
            last_kept = Some(DirKind::Maildir);
            continue;
        }
        match kind {
            DirKind::Maildir if below_maildir => push(&mut out, &mut inbox_only, name),
            DirKind::Maildir => {
                out = vec![INBOX.to_string()];
                inbox_only = true;
            }
            DirKind::AppleStore => {
                out.clear();
                inbox_only = false;
            }
            DirKind::ThunderbirdChildren if !ends_with_ci(name, SBD_SUFFIX) => {
                out.clear();
                inbox_only = false;
            }
            DirKind::ThunderbirdChildren => {
                push(&mut out, &mut inbox_only, strip_suffix(name, SBD_SUFFIX));
            }
            DirKind::AppleMailbox => {
                push(&mut out, &mut inbox_only, strip_suffix(name, MBOX_SUFFIX));
            }
            DirKind::Plain => push(&mut out, &mut inbox_only, name),
        }
        last_kept = Some(*kind);
    }
    MailboxPath(out)
}

/// Adds one segment; the root's `INBOX` gives way to it.
fn push(out: &mut Vec<String>, inbox_only: &mut bool, seg: &str) {
    if std::mem::take(inbox_only) {
        out.clear();
    }
    out.push(escape_segment(seg));
}

/// The Maildir++ split of `name`, unless it would read as the Maildir root itself.
fn maildirpp_segments(name: &str) -> Option<Vec<String>> {
    crate::maildirpp_path(name).filter(|parts| parts.len() != 1 || parts[0] != INBOX)
}

/// `name` without `suffix` (ASCII case ignored), when the stem is a safe segment; else the
/// whole name, so `..mbox` never becomes `.`.
fn strip_suffix<'a>(name: &'a str, suffix: &str) -> &'a str {
    if ends_with_ci(name, suffix) {
        let stem = &name[..name.len() - suffix.len()];
        if is_safe_segment(stem) {
            return stem;
        }
    }
    name
}

/// A name that may be joined to a path as one segment: not empty, not only dots (`.`, `..`,
/// and `...`, which Windows reads as `.`), no `/`, `\` or NUL.
pub(crate) fn is_safe_segment(name: &str) -> bool {
    !name.is_empty()
        && !name.bytes().all(|b| b == b'.')
        && !name.bytes().any(|b| matches!(b, b'/' | b'\\' | 0))
}

/// `name` as one safe segment, different for different names: `%`, `/`, `\` and NUL as
/// `%XX`, a name of only dots with each dot as `%2E`, the empty name as `%` (no other name
/// gives a lone `%`, since `%` itself becomes `%25`).
fn escape_segment(name: &str) -> String {
    if name.is_empty() {
        return "%".to_string();
    }
    if name.bytes().all(|b| b == b'.') {
        return "%2E".repeat(name.len());
    }
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '%' => out.push_str("%25"),
            '/' => out.push_str("%2F"),
            '\\' => out.push_str("%5C"),
            '\0' => out.push_str("%00"),
            c => out.push(c),
        }
    }
    out
}

fn ends_with_ci(name: &str, suffix: &str) -> bool {
    let (n, s) = (name.as_bytes(), suffix.as_bytes());
    n.len() >= s.len() && n[n.len() - s.len()..].eq_ignore_ascii_case(s)
}

/// `V` and a number: the Apple Mail store folder (`V2` up to `V10` so far).
fn is_version_dir(name: &str) -> bool {
    name.strip_prefix('V')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The 8-4-4-4-12 hex form Apple Mail names accounts and mailbox data folders with.
fn is_uuid(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}
