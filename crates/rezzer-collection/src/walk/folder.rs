// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The folder walk: depth first over open folder handles, never through a symbolic link.
//!
//! With the `mail` feature each folder is classified by its listing
//! ([`mailstore::classify_dir`]): a Maildir is a mailbox level whose units are its messages
//! (see [`super::mailbox`]), its `cur`, `new` and `tmp` folders are no levels, and its
//! Maildir++ children (`.Sent`) are walked although their names start with `.`. An Apple Mail
//! mailbox (`<name>.mbox`) is a mailbox level too: its storage folders (`Messages/`,
//! `Attachments/`, `<uuid>/`) are no levels, its child mailboxes are.
//!
//! A mailbox whose message list is as the journal has it is carried (see
//! [`super::MailboxCheck`]): its messages are not read, and their leaves stay reserved.

use std::ffi::{OsStr, OsString};
use std::io;

use rezzer_limits::Limits;
use rezzer_pipeline::{EntryKind, Folder, Meta, is_plain_component};

#[cfg(feature = "mail")]
use super::mailbox;
use super::{At, LevelItem, MailboxCheck, UnitItem, WalkLoss, WalkOptions, Walked, file_stamp};
use crate::names::{NameError, RESERVED_IN_LEVEL, Sibling, SiblingKind, plan_names};
use crate::state::{STATE_DIR, is_run_state};

/// A folder being walked: its handle (held while its subfolders are opened, so at most
/// `max_walk_depth + 1` are open), its address and what is left of it.
struct Frame<'a> {
    folder: Handle<'a>,
    address: String,
    /// The folder names from the root, outermost first.
    dirs: Vec<OsString>,
    depth: u32,
    pending: std::vec::IntoIter<Pending>,
    /// What the folder is in a mail store.
    kind: Kind,
}

/// What a folder is to the walk. Without the `mail` feature (or with
/// [`WalkOptions::mail_as_files`]) every folder is plain.
#[derive(Debug, Clone, Default)]
struct Kind {
    /// The folder's kind in a mail store; `None` when the walk takes every folder as plain.
    #[cfg(feature = "mail")]
    dir: Option<mailstore::DirKind>,
    /// The folders below the run root down to this one, each with its kind, as
    /// [`mailstore::mailbox_path`] takes them.
    #[cfg(feature = "mail")]
    chain: Vec<(String, mailstore::DirKind)>,
}

enum Handle<'a> {
    Root(&'a Folder),
    Sub(Folder),
}

impl Handle<'_> {
    fn get(&self) -> &Folder {
        match self {
            Handle::Root(f) => f,
            Handle::Sub(f) => f,
        }
    }
}

enum Pending {
    File {
        name: OsString,
        leaf: String,
        meta: Meta,
    },
    /// A file that is a container of its own, named as a level.
    Container {
        name: OsString,
        leaf: String,
        meta: Meta,
    },
    Dir {
        name: OsString,
        leaf: String,
    },
}

/// Tells whether the file `name` in `folder` (source-relative path `rel`, metadata `meta` as
/// listed) is a container that becomes a level of its own, such as a ZIP archive. It is asked
/// before the names of the folder are planned, so a container is named as a level.
pub type Classify<'c> = dyn FnMut(&Folder, &OsStr, &Meta, &str) -> bool + 'c;

struct State<'a, 'c> {
    classify: &'a mut Classify<'c>,
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    check: &'a mut MailboxCheck<'c>,
    root_name: String,
    max_entries: u64,
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    limits: &'a Limits,
    opts: &'a WalkOptions,
    counted: u64,
    hit: bool,
    /// A cancel ended the walk inside a listing (the messages of a mailbox).
    cancelled: bool,
    unknown: Vec<String>,
    walked: Walked,
    /// The run root's kind in a mail store, `Plain` when it is none.
    #[cfg(feature = "mail")]
    root_kind: mailstore::DirKind,
    /// The caps of a mailbox walk's header reads.
    #[cfg(feature = "mail")]
    caps: mimeparts::Caps,
}

/// Whether a folder of this kind is a mailbox: a Maildir or an Apple Mail mailbox.
#[cfg(feature = "mail")]
fn is_mailbox(kind: mailstore::DirKind) -> bool {
    mailbox::is_maildir(kind) || kind == mailstore::DirKind::AppleMailbox
}

/// The source-relative path of `name` under `dirs`, `/`-joined and lossy.
fn rel_of(dirs: &[OsString], name: Option<&OsString>) -> String {
    let mut parts: Vec<String> = dirs
        .iter()
        .map(|d| d.to_string_lossy().into_owned())
        .collect();
    if let Some(name) = name {
        parts.push(name.to_string_lossy().into_owned());
    }
    parts.join("/")
}

fn join(address: &str, leaf: &str) -> String {
    format!("{address}/{leaf}")
}

/// A plain reason for an I/O error, without the operating system's number.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::NotFound => "not found".to_string(),
        io::ErrorKind::NotADirectory => "not a folder".to_string(),
        kind => format!("could not be read ({kind})"),
    }
}

/// The reason on the line of the skipped output folder.
pub(crate) const WHY_OUTPUT: &str = "the output folder, not read as source";

/// The reason on the line of a folder that holds a Rezzer run.
pub(crate) const WHY_RUN_FOLDER: &str = "a Rezzer run folder, not read as source";

/// Whether `folder` holds a Rezzer run: a `.rezzer/` folder that is Rezzer's (see
/// [`is_run_state`]: with `run.json`, or a first run's that stopped before storing it). Such a
/// folder is a run's output, never source.
fn holds_run(folder: &Folder) -> bool {
    let has_state = matches!(folder.kind(OsStr::new(STATE_DIR)), Ok(Some(EntryKind::Dir)));
    has_state
        && folder
            .sub(STATE_DIR, false)
            .is_ok_and(|state| is_run_state(&state))
}

/// The sentence that names the entry limit and how to raise it.
pub(super) fn limit_hint(max: u64) -> String {
    format!(
        "the entry limit of {max} was reached; raise max_container_entries in the [limits] section of the config"
    )
}

/// The address of the ancestor that has the identity `id`, if any (a folder that is its own
/// ancestor: a bind mount or a directory hard link). An identity of 0 is "not known" and
/// never matches.
fn loop_target(ancestors: &[((u64, u64), String)], id: (u64, u64)) -> Option<&str> {
    if id.1 == 0 {
        return None;
    }
    ancestors
        .iter()
        .find(|(a, _)| *a == id)
        .map(|(_, address)| address.as_str())
}

/// Walks `root` and everything under it, without following a symbolic link and without opening
/// a file for its content.
///
/// Entries are sorted by name bytes, so the walk is the same on every file system. A folder
/// that cannot be opened or listed is a loss; only the root failing to list is an error. The
/// entry limit counts every entry listed; when it is hit the rest of the folder being listed is
/// counted in one loss and folders not opened yet are named "and more".
pub fn walk_folder(
    root: &Folder,
    run_address: &str,
    limits: &Limits,
    opts: &WalkOptions,
) -> io::Result<Walked> {
    walk_folder_with(root, run_address, limits, opts, &mut |_, _, _, _| false)
}

/// [`walk_folder`] with `classify`, which picks the files that are containers of their own:
/// they are named as levels and listed in [`Walked::containers`] instead of the units.
pub fn walk_folder_with(
    root: &Folder,
    run_address: &str,
    limits: &Limits,
    opts: &WalkOptions,
    classify: &mut Classify<'_>,
) -> io::Result<Walked> {
    walk_folder_mail(root, run_address, limits, opts, classify, &mut |_, _| None)
}

/// [`walk_folder_with`] with `check`, asked for every mailbox whose message list the walk saw
/// whole: a mailbox it says is unchanged is carried (no message read, its leaves reserved), and
/// [`Walked::mailboxes`] names it.
pub fn walk_folder_mail<'c>(
    root: &Folder,
    run_address: &str,
    limits: &Limits,
    opts: &WalkOptions,
    classify: &mut Classify<'c>,
    check: &mut MailboxCheck<'c>,
) -> io::Result<Walked> {
    if opts.cancelled() {
        return Ok(Walked {
            cancelled: true,
            ..Walked::default()
        });
    }
    let root_name = root
        .path()
        .file_name()
        .map_or_else(|| ".".to_string(), |n| n.to_string_lossy().into_owned());
    let mut st = State {
        classify,
        check,
        root_name: root_name.clone(),
        max_entries: limits.max_container_entries,
        limits,
        opts,
        counted: 0,
        hit: false,
        cancelled: false,
        unknown: Vec::new(),
        walked: Walked::default(),
        #[cfg(feature = "mail")]
        root_kind: mailstore::DirKind::Plain,
        #[cfg(feature = "mail")]
        caps: mimeparts::Caps::default(),
    };
    st.walked.levels.push(LevelItem {
        address: run_address.to_string(),
        parent: String::new(),
        title: root_name.clone(),
        source_rel: String::new(),
    });
    let root_entries = root.entries()?;
    let root_kind = st.kind_of(root, &root_name, &root_entries, None);
    #[cfg(feature = "mail")]
    {
        st.root_kind = root_kind.dir.unwrap_or(mailstore::DirKind::Plain);
        st.plain_folder(run_address, &root_kind);
    }
    let first = st.list(root, root_entries, run_address, &[], &root_kind);
    let mut ancestors: Vec<((u64, u64), String)> = vec![(
        root.self_meta().map_or((0, 0), |m| (m.dev, m.ino)),
        run_address.to_string(),
    )];
    let mut stack = vec![Frame {
        folder: Handle::Root(root),
        address: run_address.to_string(),
        dirs: Vec::new(),
        depth: 0,
        pending: first.into_iter(),
        kind: root_kind,
    }];
    let mut cancelled = false;
    while let Some(top) = stack.last_mut() {
        if st.cancelled {
            cancelled = true;
            break;
        }
        let Some(next) = top.pending.next() else {
            stack.pop();
            ancestors.pop();
            continue;
        };
        match next {
            Pending::File { name, leaf, meta } => {
                let address = join(&top.address, &leaf);
                st.walked.units.push(UnitItem {
                    address,
                    parent: top.address.clone(),
                    leaf,
                    source_rel: rel_of(&top.dirs, Some(&name)),
                    size: meta.size,
                    stamp: file_stamp(&meta),
                    at: At::File {
                        dirs: top.dirs.clone(),
                        name,
                    },
                    mail: None,
                });
            }
            Pending::Container { name, leaf, meta } => {
                let address = join(&top.address, &leaf);
                #[cfg(feature = "mail")]
                if let Some(place) = st.mbox_place(&top.kind, &name, &address) {
                    st.walked.mbox_places.push(place);
                }
                st.walked.containers.push(UnitItem {
                    address,
                    parent: top.address.clone(),
                    leaf,
                    source_rel: rel_of(&top.dirs, Some(&name)),
                    size: meta.size,
                    stamp: file_stamp(&meta),
                    at: At::File {
                        dirs: top.dirs.clone(),
                        name,
                    },
                    mail: None,
                });
            }
            Pending::Dir { name, leaf } => {
                // Per folder: a stop ends the walk before the next folder is opened.
                if st.opts.cancelled() {
                    cancelled = true;
                    break;
                }
                let address = join(&top.address, &leaf);
                let rel = rel_of(&top.dirs, Some(&name));
                let loss = |what: &str, why: String| WalkLoss {
                    address: address.clone(),
                    parent: top.address.clone(),
                    source_rel: rel.clone(),
                    what: what.to_string(),
                    why,
                };
                if st.hit {
                    let why = format!(
                        "folder {rel} not opened, and more entries not walked; {}",
                        limit_hint(limits.max_container_entries)
                    );
                    st.walked.losses.push(loss("folder", why));
                    continue;
                }
                if top.depth + 1 > limits.max_walk_depth {
                    let why = format!("folder deeper than {} levels", limits.max_walk_depth);
                    st.walked.losses.push(loss("folder", why));
                    continue;
                }
                let sub = match top.folder.get().sub_os(&name) {
                    Ok(sub) => sub,
                    Err(e) => {
                        st.walked.losses.push(loss("folder", reason(&e)));
                        st.unknown.push(address.clone());
                        continue;
                    }
                };
                // The identity of the open handle, not of the name that was listed.
                if let (Some(skip), Ok(me)) = (st.opts.skip, sub.self_meta())
                    && me.ino != 0
                    && (me.dev, me.ino) == skip
                {
                    st.walked
                        .losses
                        .push(loss("folder", WHY_OUTPUT.to_string()));
                    continue;
                }
                if holds_run(&sub) {
                    st.walked
                        .losses
                        .push(loss("folder", WHY_RUN_FOLDER.to_string()));
                    continue;
                }
                if let Ok(me) = sub.self_meta()
                    && let Some(target) = loop_target(&ancestors, (me.dev, me.ino))
                {
                    let why = format!("a loop back to {target}, not walked again");
                    st.walked.losses.push(loss("folder", why));
                    continue;
                }
                let mut dirs = top.dirs.clone();
                dirs.push(name.clone());
                let entries = match sub.entries() {
                    Ok(entries) => entries,
                    Err(e) => {
                        st.walked.losses.push(loss("folder", reason(&e)));
                        st.unknown.push(address.clone());
                        continue;
                    }
                };
                let lossy = name.to_string_lossy().into_owned();
                let kind = st.kind_of(&sub, &lossy, &entries, Some(&top.kind));
                #[cfg(feature = "mail")]
                st.plain_folder(&address, &kind);
                let title = st.title_of(&lossy, &kind);
                let pending = st.list(&sub, entries, &address, &dirs, &kind);
                st.walked.levels.push(LevelItem {
                    address: address.clone(),
                    parent: top.address.clone(),
                    title,
                    source_rel: rel,
                });
                let depth = top.depth + 1;
                let id = sub.self_meta().map_or((0, 0), |m| (m.dev, m.ino));
                ancestors.push((id, address.clone()));
                stack.push(Frame {
                    folder: Handle::Sub(sub),
                    address,
                    dirs,
                    depth,
                    pending: pending.into_iter(),
                    kind,
                });
            }
        }
    }
    let mut walked = st.walked;
    walked.complete = !st.hit && !cancelled;
    walked.cancelled = cancelled;
    walked.unknown_levels = st.unknown;
    walked.unknown_levels.sort();
    walked
        .units
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked
        .levels
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked
        .containers
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked
        .mailboxes
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    #[cfg(feature = "mail")]
    walked
        .mbox_places
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked.losses.sort_by(|a, b| {
        (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
    });
    Ok(walked)
}

impl State<'_, '_> {
    /// What the folder `name` (open as `folder`) with the listing `entries` is, below the
    /// folder of `parent` (`None` for the run root). A folder whose listing shows a Maildir is
    /// one only when its files support it ([`mailbox::supported`]); else it is plain.
    #[cfg(feature = "mail")]
    fn kind_of(
        &self,
        folder: &Folder,
        name: &str,
        entries: &[(OsString, EntryKind)],
        parent: Option<&Kind>,
    ) -> Kind {
        if self.opts.mail_as_files {
            return Kind::default();
        }
        let mut dir = mailbox::classify(name, entries);
        if mailbox::is_maildir(dir) && !mailbox::supported(folder, &self.caps, self.opts) {
            dir = mailstore::DirKind::Plain;
        }
        let chain = match parent {
            None => Vec::new(),
            Some(p) => {
                let mut chain = p.chain.clone();
                chain.push((name.to_string(), dir));
                chain
            }
        };
        Kind {
            dir: Some(dir),
            chain,
        }
    }

    #[cfg(not(feature = "mail"))]
    fn kind_of(&self, _: &Folder, _: &str, _: &[(OsString, EntryKind)], _: Option<&Kind>) -> Kind {
        Kind::default()
    }

    /// The mailbox name of a folder of `kind` when it is a mailbox (a Maildir or an Apple Mail
    /// mailbox), and whether it is known. The run root's name is no segment of a mailbox path
    /// (see [`mailstore::mailbox_path`]), so a run root that is a bare Maildir is named by its
    /// folder here, and one that is an Apple mailbox by its folder without `.mbox`.
    #[cfg(feature = "mail")]
    fn mailbox_of(&self, kind: &Kind) -> Option<(mailstore::MailboxPath, bool)> {
        let dir = kind.dir.filter(|d| is_mailbox(*d))?;
        let unknown = || Some((mailstore::MailboxPath(Vec::new()), false));
        match mailstore::mailbox_path(self.root_kind, &kind.chain) {
            // Below a run root that is an Apple mailbox: Apple Mail shows the child under the
            // root's mailbox (`Foo/B`), and the root's own messages are named `Foo`.
            Some(mut path) if !path.0.is_empty() => {
                if self.root_kind == mailstore::DirKind::AppleMailbox {
                    let name = mailbox::apple_root_name(&self.root_name);
                    if !(name.is_empty() || name == "." || name == "..") {
                        path.0.insert(0, name);
                    }
                }
                Some((path, true))
            }
            Some(_) => {
                let name = if dir == mailstore::DirKind::AppleMailbox {
                    mailbox::apple_root_name(&self.root_name)
                } else {
                    self.root_name.clone()
                };
                if name.is_empty() || name == "." || name == ".." {
                    unknown()
                } else {
                    Some((mailstore::MailboxPath(vec![name]), true))
                }
            }
            None => unknown(),
        }
    }

    /// The account folder the layout shows for the Apple mailbox of `kind` (see
    /// [`mailbox::apple_account`]).
    #[cfg(feature = "mail")]
    fn account_of(&self, kind: &Kind) -> Option<String> {
        mailbox::apple_account((&self.root_name, self.root_kind), &kind.chain)
    }

    /// Where the container file `name` (at `address`) in the folder of `kind` stands in a mail
    /// store, should it be an mbox: its mailbox name (the folders above it as
    /// [`mailstore::mailbox_path`] names them, then the file name without `.mbox`, an mbox file
    /// being the last level) and the Thunderbird account above it. `None` when the walk takes
    /// every folder as plain.
    #[cfg(feature = "mail")]
    fn mbox_place(&self, kind: &Kind, name: &OsStr, address: &str) -> Option<super::MboxPlace> {
        kind.dir?;
        let mut levels = kind.chain.clone();
        levels.push((
            mailbox::mbox_file_segment(&name.to_string_lossy()),
            mailstore::DirKind::Plain,
        ));
        let path = mailstore::mailbox_path(self.root_kind, &levels)
            .unwrap_or_else(|| mailstore::MailboxPath(Vec::new()));
        Some(super::MboxPlace {
            address: address.to_string(),
            path,
            account: mailbox::thunderbird_account((&self.root_name, self.root_kind), &kind.chain),
        })
    }

    /// Notes the folder at `address` of `kind` when it is plain: a mail file in it is a mail
    /// unit whose mailbox is the folder's path ([`super::Walked::plain_folders`]).
    #[cfg(feature = "mail")]
    fn plain_folder(&mut self, address: &str, kind: &Kind) {
        if kind.dir != Some(mailstore::DirKind::Plain) {
            return;
        }
        let path = mailstore::mailbox_path(self.root_kind, &kind.chain)
            .unwrap_or_else(|| mailstore::MailboxPath(Vec::new()));
        self.walked.plain_folders.push((address.to_string(), path));
    }

    /// The title of the level of the folder `name` of `kind`.
    #[cfg(feature = "mail")]
    fn title_of(&self, name: &str, kind: &Kind) -> String {
        match kind.dir {
            Some(dir) => {
                let path = self.mailbox_of(kind).map(|(path, _)| path);
                mailbox::level_title(name, dir, path.as_ref())
            }
            None => name.to_string(),
        }
    }

    #[cfg(not(feature = "mail"))]
    fn title_of(&self, name: &str, _: &Kind) -> String {
        name.to_string()
    }

    /// Walks the messages of the mailbox of `kind` at `address` into the walk, or carries it
    /// when its message list is unchanged; gives their keys, which no other leaf of the level
    /// may take.
    #[cfg(feature = "mail")]
    fn messages(
        &mut self,
        folder: &Folder,
        address: &str,
        dirs: &[OsString],
        path: &mailstore::MailboxPath,
        kind: &Kind,
    ) -> Vec<String> {
        let room = self.max_entries.saturating_sub(self.counted);
        let got = if kind.dir == Some(mailstore::DirKind::AppleMailbox) {
            let account = self.account_of(kind);
            mailbox::AppleBox {
                folder,
                address,
                dirs,
                path,
                account: account.as_deref(),
                caps: &self.caps,
                limits: self.limits,
                opts: self.opts,
                room,
            }
            .walk_with(self.check)
        } else {
            mailbox::Maildir {
                folder,
                address,
                dirs,
                path,
                caps: &self.caps,
                limits: self.limits,
                opts: self.opts,
                room,
            }
            .walk_with(self.check)
        };
        self.counted += got.counted;
        self.hit |= got.hit;
        self.cancelled |= got.cancelled;
        self.unknown.extend(got.unknown);
        self.walked.losses.extend(got.losses);
        if let Some(stamp) = got.stamp {
            self.walked.mailboxes.push(super::MailboxStamp {
                address: address.to_string(),
                stamp,
                carried: got.carried.is_some(),
            });
        }
        if let Some(leaves) = got.carried {
            self.walked.carried_boxes.push(super::CarriedBox {
                address: address.to_string(),
                dirs: dirs.to_vec(),
                path: path.clone(),
                apple: kind.dir == Some(mailstore::DirKind::AppleMailbox),
                account: self.account_of(kind),
            });
            return leaves;
        }
        let keys = got.units.iter().map(|u| u.leaf.clone()).collect();
        self.walked.units.extend(got.units);
        keys
    }

    /// Lists one folder (its `entries` as listed): files and folders that are read get their
    /// output leaves, everything else becomes a loss right here. A Maildir's messages become
    /// units of its level.
    fn list(
        &mut self,
        folder: &Folder,
        mut entries: Vec<(OsString, EntryKind)>,
        address: &str,
        dirs: &[OsString],
        kind: &Kind,
    ) -> Vec<Pending> {
        entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        let room =
            usize::try_from(self.max_entries.saturating_sub(self.counted)).unwrap_or(usize::MAX);
        if entries.len() > room {
            let more = entries.len() - room;
            entries.truncate(room);
            self.hit = true;
            let where_ = if dirs.is_empty() {
                self.root_name.clone()
            } else {
                rel_of(dirs, None)
            };
            self.walked.losses.push(WalkLoss {
                address: address.to_string(),
                parent: address.to_string(),
                source_rel: rel_of(dirs, None),
                what: "entries".to_string(),
                why: format!(
                    "{more} more {} in {where_} not walked; {}",
                    if more == 1 { "entry" } else { "entries" },
                    limit_hint(self.max_entries)
                ),
            });
        }
        self.counted += entries.len() as u64;

        // The keys of a mailbox's messages: no folder of the level may take one as its leaf.
        #[cfg_attr(not(feature = "mail"), allow(unused_mut))]
        let mut keys: Vec<String> = Vec::new();
        #[cfg(feature = "mail")]
        let mailbox = self.mailbox_of(kind);
        #[cfg(not(feature = "mail"))]
        let _ = kind;
        #[cfg(feature = "mail")]
        // Only a Maildir++ account root (its own mailbox is INBOX) has `.Name` children; a dotted
        // folder below any other mailbox (`.Sent/.Old`) stays hidden.
        let maildir_root = kind.dir == Some(mailstore::DirKind::MaildirRoot)
            && mailbox
                .as_ref()
                .is_some_and(|(path, _)| path.0 == [mailbox::INBOX]);
        #[cfg(feature = "mail")]
        if let Some((path, known)) = &mailbox {
            if !known {
                self.walked.losses.push(WalkLoss {
                    address: address.to_string(),
                    parent: address.to_string(),
                    source_rel: rel_of(dirs, None),
                    what: "folder".to_string(),
                    why: mailbox::WHY_FOLDER_UNKNOWN.to_string(),
                });
            }
            // Past the entry limit the line above names what is not walked.
            if !self.hit {
                keys = self.messages(folder, address, dirs, path, kind);
            }
        }

        // (name, is a folder or a container, meta of a file, the name it is planned under
        // when that is not its own) of what will be named.
        #[cfg(feature = "mail")]
        let apple = mailbox.is_some() && kind.dir == Some(mailstore::DirKind::AppleMailbox);
        let mut named: Vec<(OsString, bool, Option<Meta>, Option<OsString>)> = Vec::new();
        for (name, kind) in entries {
            #[cfg(feature = "mail")]
            let in_mailbox = mailbox.is_some();
            // A Maildir's own folders: `cur` and `new` were walked for messages above, `tmp`
            // holds mail still being written and is never listed. An Apple mailbox's storage
            // folders were walked for its messages above.
            #[cfg(feature = "mail")]
            if in_mailbox
                && kind == EntryKind::Dir
                && name.to_str().is_some_and(|n| {
                    if apple {
                        mailbox::is_apple_storage(n)
                    } else {
                        mailbox::STORAGE_DIRS.contains(&n)
                    }
                })
            {
                continue;
            }
            #[cfg_attr(not(feature = "mail"), allow(unused_mut))]
            let mut planned: Option<OsString> = None;
            let label = if kind == EntryKind::Dir {
                "folder"
            } else {
                "file"
            };
            let mut lose = |what: &str, why: &str| {
                let lossy = name.to_string_lossy().into_owned();
                self.walked.losses.push(WalkLoss {
                    address: join(address, &lossy),
                    parent: address.to_string(),
                    source_rel: rel_of(dirs, Some(&name)),
                    what: what.to_string(),
                    why: why.to_string(),
                });
            };
            if !is_plain_component(&name) {
                let why = if name.as_encoded_bytes().contains(&b'\\') {
                    "name holds a backslash, not read"
                } else {
                    "name is not a plain file name, not read"
                };
                lose(label, why);
                continue;
            }
            // The output folder is left out with one line, hidden or not.
            if kind == EntryKind::Dir
                && let Some(skip) = self.opts.skip
                && let Ok(Some(m)) = folder.meta(&name)
                && m.ino != 0
                && (m.dev, m.ino) == skip
            {
                lose("folder", WHY_OUTPUT);
                continue;
            }
            let dotted = name.as_encoded_bytes().first() == Some(&b'.');
            // A Maildir++ child (`.Sent`, itself a Maildir) of a Maildir root is a mailbox,
            // planned under its mailbox name so its output folder is not hidden.
            #[cfg(feature = "mail")]
            if maildir_root
                && dotted
                && kind == EntryKind::Dir
                && mailbox::probe(folder, &name, &self.caps, self.opts)
            {
                planned = Some(mailbox::maildirpp_leaf(&name.to_string_lossy()).into());
            }
            if !self.opts.include_hidden && dotted && planned.is_none() {
                lose(label, super::HIDDEN_WHY);
                continue;
            }
            let meta = match folder.meta(&name) {
                Ok(Some(meta)) => meta,
                Ok(None) => {
                    lose(label, "gone while the folder was listed");
                    continue;
                }
                Err(e) => {
                    lose(label, &reason(&e));
                    // The level, not the entry: the entry's planned leaf is not known yet.
                    self.unknown.push(address.to_string());
                    continue;
                }
            };
            if meta.symlink {
                lose("symbolic link", "symbolic link, not followed");
                continue;
            }
            match meta.kind {
                #[cfg(feature = "mail")]
                // Only the known files of mail programs; any other file is a file of the level.
                EntryKind::File
                    if in_mailbox
                        && !apple
                        && mailstore::is_maildir_program_file(&name.to_string_lossy()) =>
                {
                    lose("file", mailbox::WHY_PROGRAM_FILE);
                }
                #[cfg(feature = "mail")]
                EntryKind::File
                    if apple && mailbox::is_apple_program_file(&name.to_string_lossy()) =>
                {
                    lose("file", mailbox::WHY_APPLE_PROGRAM_FILE);
                }
                EntryKind::File => {
                    let rel = rel_of(dirs, Some(&name));
                    let container = (self.classify)(folder, &name, &meta, &rel);
                    named.push((name, container, Some(meta), None));
                }
                EntryKind::Dir => {
                    if self.opts.skip == Some((meta.dev, meta.ino)) && meta.ino != 0 {
                        lose("folder", WHY_OUTPUT);
                        continue;
                    }
                    named.push((name, true, None, planned));
                }
                EntryKind::Other => lose("special file", "not a regular file"),
            }
        }

        // A planned name that another entry of the folder folds to (`.Sent` or `.sent` next to
        // `Sent`; the fold of `plan_names`) gives way: the dotted folder is planned under its
        // own name, which the file system keeps unique, so the other keeps its plain leaf.
        let slugs = |name: &OsString| crate::names::keys(&name.to_string_lossy());
        let taken: Vec<usize> = named
            .iter()
            .enumerate()
            .filter_map(|(i, (_, _, _, planned))| Some((i, planned.as_ref()?)))
            .filter(|(i, planned)| {
                let mine = slugs(planned);
                named.iter().enumerate().any(|(j, (n, _, _, p))| {
                    j != *i
                        && slugs(p.as_ref().unwrap_or(n))
                            .iter()
                            .any(|k| mine.contains(k))
                })
            })
            .map(|(i, _)| i)
            .collect();
        for i in taken {
            named[i].3 = None;
        }
        let mut names: Vec<Sibling> = named
            .iter()
            .map(|(name, dir, _, planned)| Sibling {
                name: planned.as_ref().unwrap_or(name).clone(),
                kind: if *dir {
                    SiblingKind::Level
                } else {
                    SiblingKind::Unit
                },
            })
            .collect();
        let reserved: Vec<&str> = RESERVED_IN_LEVEL
            .iter()
            .copied()
            .chain(keys.iter().map(String::as_str))
            .collect();
        let leaves = loop {
            match plan_names(&names, &reserved) {
                Ok(leaves) => break leaves,
                Err(NameError::Unsettled(clash)) => {
                    for name in &clash {
                        let dir = named.iter().any(|(n, d, m, p)| {
                            p.as_ref().unwrap_or(n) == name && *d && m.is_none()
                        });
                        let lossy = name.to_string_lossy().into_owned();
                        self.walked.losses.push(WalkLoss {
                            address: join(address, &lossy),
                            parent: address.to_string(),
                            source_rel: rel_of(dirs, Some(name)),
                            what: (if dir { "folder" } else { "file" }).to_string(),
                            why: "no unique output name found, not read".to_string(),
                        });
                    }
                    let before = names.len();
                    names.retain(|s| !clash.contains(&s.name));
                    named.retain(|(n, _, _, p)| !clash.contains(p.as_ref().unwrap_or(n)));
                    if names.len() == before {
                        // Nothing to take out: give up on the whole level.
                        break Vec::new();
                    }
                }
            }
        };
        if leaves.len() != named.len() {
            for (name, level, meta, _) in &named {
                let dir = *level && meta.is_none();
                let lossy = name.to_string_lossy().into_owned();
                self.walked.losses.push(WalkLoss {
                    address: join(address, &lossy),
                    parent: address.to_string(),
                    source_rel: rel_of(dirs, Some(name)),
                    what: (if dir { "folder" } else { "file" }).to_string(),
                    why: "no unique output name found, not read".to_string(),
                });
            }
            return Vec::new();
        }
        named
            .into_iter()
            .zip(leaves)
            .map(|((name, level, meta, _), leaf)| match (level, meta) {
                (false, Some(meta)) => Pending::File { name, leaf, meta },
                (true, Some(meta)) => Pending::Container { name, leaf, meta },
                _ => Pending::Dir { name, leaf },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::loop_target;

    #[test]
    fn a_folder_that_is_its_own_ancestor_is_found_by_identity() {
        let ancestors = vec![((1, 10), "run".to_string()), ((1, 11), "run/a".to_string())];
        assert_eq!(loop_target(&ancestors, (1, 10)), Some("run"));
        assert_eq!(loop_target(&ancestors, (1, 11)), Some("run/a"));
        assert_eq!(loop_target(&ancestors, (2, 11)), None);
        assert_eq!(loop_target(&ancestors, (1, 12)), None);
        // An unknown inode never matches, so a system without identities loses nothing.
        let unknown = vec![((0, 0), "run".to_string())];
        assert_eq!(loop_target(&unknown, (0, 0)), None);
    }
}
