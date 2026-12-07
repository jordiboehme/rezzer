// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mailbox store layouts, recognized by the names in a folder listing.
//!
//! Nothing here touches the file system: the caller walks the folders and passes each
//! folder's name and listing. No account or settings file is read; the layouts are told
//! apart by names alone:
//!
//! - Maildir++: a Maildir root (`cur/`, `new/` and `tmp/`, [`is_maildir`]) holding `.Name.Child`
//!   folders. The root's mailbox is `INBOX` (Dovecot and Courier name it so); its children are
//!   `Name/Child`, their names decoded from IMAP's modified UTF-7.
//! - A Maildir without `.Name` folders (mbsync, offlineimap: one Maildir per mailbox side by
//!   side) is named by its folder, as the spec takes the folder above `cur/` or `new/`. So a
//!   Maildir++ root with no child yet is named by its folder too, not `INBOX`.
//! - Apple Mail: `V<n>/<account uuid>/<name>.mbox/`, a mailbox being a `.mbox` folder with
//!   `Info.plist`, `Messages/`, a `<uuid>/` data folder or child mailboxes.
//! - Thunderbird: an account folder of mbox files with `.msf` summaries, the children of the
//!   mbox file `Name` in the folder `Name.sbd/`.
//!
//! A [`MailboxPath`] is relative to its account: the levels up to and including the account
//! root are dropped, so the mailbox is named as the mail program names it. Where no account
//! root is recognized, the path is the folders below the run root. A wrong path is a wrong
//! value (two folders with one path merge their mailboxes); the tests check that the folders of
//! one store never share a path.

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
    /// A Maildir (`cur/` and `new/`) with no `.Name` folders: one mailbox named by its folder,
    /// or a Maildir++ child.
    Maildir,
    /// A Maildir whose listing holds `.Name` folders: a Maildir++ root, the mailbox `INBOX`.
    MaildirRoot,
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
/// mailbox comes right before its children. Segments are names as listed (Maildir++ names
/// decoded), never empty, `.` or `..` and never holding `/`, `\` or NUL, so joining them with
/// `/` is unambiguous. A path is a label for folders and tags, not a place on disk: never join
/// it to a folder (the walk has the on-disk path).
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
        // Maildir++ keeps the account's other mailboxes as `.Name` folders in the root.
        let pp_child = |n: &str| n.len() > 1 && n.starts_with('.') && is_listed_name(n);
        return if has_dir(&pp_child) {
            DirKind::MaildirRoot
        } else {
            DirKind::Maildir
        };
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

/// The mailbox path of the last of `levels`: the folders below the run root (the run root
/// itself is not a level), outermost first, each with its [`classify_dir`] kind. The last level
/// may be an mbox file (`Plain`). `root` is the run root's own kind and acts as the parent of
/// `levels[0]`: with a Maildir++ root, no levels give `INBOX` and `.Sent` gives `Sent`. The run
/// root's name is never a segment, so a run root that is a mailbox but no account root (a bare
/// Maildir, an Apple mailbox) gives an empty path for its own messages; the caller names it.
///
/// A plain folder above a store changes no path when the store folder is an account root
/// (a Maildir++ root, an Apple store, a Thunderbird account folder); else the store folder's
/// name comes first, as for any plain level. The tests check this both ways.
///
/// - An Apple store or account folder, a Thunderbird account folder (a `ThunderbirdChildren`
///   not named `.sbd`) and a Maildir++ root drop every level above and themselves; a Maildir++
///   root is `INBOX` until a child follows.
/// - A `.Name.Child` Maildir right below a Maildir++ root is `Name/Child`
///   ([`crate::maildirpp_path`]), not below `INBOX`. A dotted folder there that is no Maildir
///   is no mailbox and keeps its name as written.
/// - Any other Maildir is its folder name, below the levels above it (mbsync's
///   `Archive/2019`; Dovecot's `LAYOUT=fs` children of a root).
/// - `.mbox` and `.sbd` are taken off the name.
/// - The storage below a mailbox (`cur`, `new`, `tmp` of a Maildir; `<uuid>/Data/...` of an
///   Apple mailbox) is skipped with everything below it.
///
/// Names are kept as written (`50% off` stays `50% off`). A suffix stays on when taking it off
/// would leave an empty name, `.` or `..` (`..mbox` stays `..mbox`), so such hostile names can
/// share a segment (`.mbox` and `.mbox.mbox` both give `.mbox`). A Maildir++ name that does
/// not split (`.Archive..2019`) or would read as the root (`.INBOX`) stays whole.
///
/// `None` when a level's name could not come from a listing: empty, `.`, `..`, or holding
/// `/`, `\` or NUL. The caller treats the folder as unknown.
pub fn mailbox_path(root: DirKind, levels: &[(String, DirKind)]) -> Option<MailboxPath> {
    if !levels.iter().all(|(name, _)| is_listed_name(name)) {
        return None;
    }
    // `out` is a Maildir++ root's `INBOX` while `inbox_only` holds; the first mailbox below the
    // root takes its place. The run root's name is never a segment: as the account root it
    // would be dropped, and a plain run root is where the walk starts, not a mailbox.
    let mut inbox_only = root == DirKind::MaildirRoot;
    let mut out: Vec<String> = if inbox_only {
        vec![INBOX.to_string()]
    } else {
        Vec::new()
    };
    let mut last_kept: Option<DirKind> = Some(root);
    for (name, kind) in levels {
        let parent = last_kept;
        let below_maildir = matches!(parent, Some(DirKind::Maildir | DirKind::MaildirRoot));
        let storage = match parent {
            _ if below_maildir => MAILDIR_STORAGE.contains(&name.as_str()),
            Some(DirKind::AppleMailbox) => *kind != DirKind::AppleMailbox,
            _ => false,
        };
        if storage {
            break;
        }
        let is_maildir = matches!(kind, DirKind::Maildir | DirKind::MaildirRoot);
        if parent == Some(DirKind::MaildirRoot) && is_maildir && name.starts_with('.') {
            match maildirpp_segments(name) {
                Some(parts) => {
                    out = parts;
                    inbox_only = false;
                }
                None => push(&mut out, &mut inbox_only, name),
            }
            last_kept = Some(DirKind::Maildir);
            continue;
        }
        match kind {
            DirKind::MaildirRoot if !below_maildir => {
                out = vec![INBOX.to_string()];
                inbox_only = true;
            }
            DirKind::Maildir | DirKind::MaildirRoot => push(&mut out, &mut inbox_only, name),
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
    Some(MailboxPath(out))
}

/// Adds one segment; the root's `INBOX` gives way to it.
fn push(out: &mut Vec<String>, inbox_only: &mut bool, seg: &str) {
    if std::mem::take(inbox_only) {
        out.clear();
    }
    out.push(seg.to_string());
}

/// The Maildir++ split of `name`, unless it would read as the Maildir root itself.
fn maildirpp_segments(name: &str) -> Option<Vec<String>> {
    crate::maildirpp_path(name).filter(|parts| parts.len() != 1 || parts[0] != INBOX)
}

/// `name` without `suffix` (ASCII case ignored), when the stem could be a listed name; else
/// the whole name, so `..mbox` never becomes `.`.
fn strip_suffix<'a>(name: &'a str, suffix: &str) -> &'a str {
    if ends_with_ci(name, suffix) {
        let stem = &name[..name.len() - suffix.len()];
        if is_listed_name(stem) {
            return stem;
        }
    }
    name
}

/// A name a folder listing can give: not empty, not `.` or `..`, no `/`, `\` or NUL.
fn is_listed_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.bytes().any(|b| matches!(b, b'/' | b'\\' | 0))
}

/// A name that may be joined to a path on disk as one segment: not empty, not only dots (`.`,
/// `..`, and `...`, which Windows reads as `.`), no `/`, `\` or NUL.
pub(crate) fn is_safe_segment(name: &str) -> bool {
    !name.is_empty()
        && !name.bytes().all(|b| b == b'.')
        && !name.bytes().any(|b| matches!(b, b'/' | b'\\' | 0))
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
