// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The folder walk: depth first over open folder handles, never through a symbolic link.

use std::ffi::{OsStr, OsString};
use std::io;

use rezzer_limits::Limits;
use rezzer_pipeline::{EntryKind, Folder, Meta, is_plain_component};

use super::{At, LevelItem, UnitItem, WalkLoss, WalkOptions, Walked, file_stamp};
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
    root_name: String,
    max_entries: u64,
    opts: &'a WalkOptions,
    counted: u64,
    hit: bool,
    unknown: Vec<String>,
    walked: Walked,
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
fn limit_hint(max: u64) -> String {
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
        root_name: root_name.clone(),
        max_entries: limits.max_container_entries,
        opts,
        counted: 0,
        hit: false,
        unknown: Vec::new(),
        walked: Walked::default(),
    };
    st.walked.levels.push(LevelItem {
        address: run_address.to_string(),
        parent: String::new(),
        title: root_name,
        source_rel: String::new(),
    });
    let first = st.list(root, run_address, &[])?;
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
    }];
    let mut cancelled = false;
    while let Some(top) = stack.last_mut() {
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
                });
            }
            Pending::Container { name, leaf, meta } => {
                let address = join(&top.address, &leaf);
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
                let pending = match st.list(&sub, &address, &dirs) {
                    Ok(p) => p,
                    Err(e) => {
                        st.walked.losses.push(loss("folder", reason(&e)));
                        st.unknown.push(address.clone());
                        continue;
                    }
                };
                st.walked.levels.push(LevelItem {
                    address: address.clone(),
                    parent: top.address.clone(),
                    title: name.to_string_lossy().into_owned(),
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
    walked.losses.sort_by(|a, b| {
        (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
    });
    Ok(walked)
}

impl State<'_, '_> {
    /// Lists one folder: files and folders that are read get their output leaves, everything
    /// else becomes a loss right here.
    fn list(
        &mut self,
        folder: &Folder,
        address: &str,
        dirs: &[OsString],
    ) -> io::Result<Vec<Pending>> {
        let mut entries = folder.entries()?;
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

        // (name, is a folder or a container, meta of a file) of what will be named.
        let mut named: Vec<(OsString, bool, Option<Meta>)> = Vec::new();
        for (name, kind) in entries {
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
            if !self.opts.include_hidden && name.as_encoded_bytes().first() == Some(&b'.') {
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
                EntryKind::File => {
                    let rel = rel_of(dirs, Some(&name));
                    let container = (self.classify)(folder, &name, &meta, &rel);
                    named.push((name, container, Some(meta)));
                }
                EntryKind::Dir => {
                    if self.opts.skip == Some((meta.dev, meta.ino)) && meta.ino != 0 {
                        lose("folder", WHY_OUTPUT);
                        continue;
                    }
                    named.push((name, true, None));
                }
                EntryKind::Other => lose("special file", "not a regular file"),
            }
        }

        let mut names: Vec<Sibling> = named
            .iter()
            .map(|(name, dir, _)| Sibling {
                name: name.clone(),
                kind: if *dir {
                    SiblingKind::Level
                } else {
                    SiblingKind::Unit
                },
            })
            .collect();
        let leaves = loop {
            match plan_names(&names, RESERVED_IN_LEVEL) {
                Ok(leaves) => break leaves,
                Err(NameError::Unsettled(clash)) => {
                    for name in &clash {
                        let dir = named.iter().any(|(n, d, m)| n == name && *d && m.is_none());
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
                    named.retain(|(n, _, _)| !clash.contains(n));
                    if names.len() == before {
                        // Nothing to take out: give up on the whole level.
                        break Vec::new();
                    }
                }
            }
        };
        if leaves.len() != named.len() {
            for (name, level, meta) in &named {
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
            return Ok(Vec::new());
        }
        Ok(named
            .into_iter()
            .zip(leaves)
            .map(|((name, level, meta), leaf)| match (level, meta) {
                (false, Some(meta)) => Pending::File { name, leaf, meta },
                (true, Some(meta)) => Pending::Container { name, leaf, meta },
                _ => Pending::Dir { name, leaf },
            })
            .collect())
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
