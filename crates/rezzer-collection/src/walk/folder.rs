// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The folder walk: depth first over open folder handles, never through a symbolic link.

use std::ffi::OsString;
use std::io;

use rezzer_limits::Limits;
use rezzer_pipeline::{EntryKind, Folder, Meta, is_plain_component};

use super::{At, LevelItem, UnitItem, WalkLoss, WalkOptions, Walked, file_stamp};
use crate::names::{NameError, RESERVED_IN_LEVEL, Sibling, SiblingKind, plan_names};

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
    Dir {
        name: OsString,
        leaf: String,
    },
}

struct State<'a> {
    root_name: String,
    max_entries: u64,
    opts: &'a WalkOptions,
    counted: u64,
    hit: bool,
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
    let root_name = root
        .path()
        .file_name()
        .map_or_else(|| ".".to_string(), |n| n.to_string_lossy().into_owned());
    let mut st = State {
        root_name: root_name.clone(),
        max_entries: limits.max_container_entries,
        opts,
        counted: 0,
        hit: false,
        walked: Walked::default(),
    };
    st.walked.levels.push(LevelItem {
        address: run_address.to_string(),
        parent: String::new(),
        title: root_name,
        source_rel: String::new(),
    });
    let first = st.list(root, run_address, &[])?;
    let mut stack = vec![Frame {
        folder: Handle::Root(root),
        address: run_address.to_string(),
        dirs: Vec::new(),
        depth: 0,
        pending: first.into_iter(),
    }];
    while let Some(top) = stack.last_mut() {
        let Some(next) = top.pending.next() else {
            stack.pop();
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
            Pending::Dir { name, leaf } => {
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
                    let why = format!("and more entries in {rel} not walked");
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
                        st.walked.losses.push(loss("folder", e.to_string()));
                        continue;
                    }
                };
                // The identity of the open handle, not of the name that was listed.
                if let (Some(skip), Ok(me)) = (st.opts.skip, sub.self_meta())
                    && me.ino != 0
                    && (me.dev, me.ino) == skip
                {
                    continue;
                }
                let mut dirs = top.dirs.clone();
                dirs.push(name.clone());
                let pending = match st.list(&sub, &address, &dirs) {
                    Ok(p) => p,
                    Err(e) => {
                        st.walked.losses.push(loss("folder", e.to_string()));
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
    walked.complete = !st.hit;
    walked
        .units
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked
        .levels
        .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
    walked.losses.sort_by(|a, b| {
        (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
    });
    Ok(walked)
}

impl State<'_> {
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
                why: format!("{more} more entries in {where_} not walked"),
            });
        }
        self.counted += entries.len() as u64;

        // (name, is a folder, meta of a file) of what will be named.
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
            if !self.opts.include_hidden && name.as_encoded_bytes().first() == Some(&b'.') {
                lose(label, "hidden, not read; use --include-hidden");
                continue;
            }
            let meta = match folder.meta(&name) {
                Ok(Some(meta)) => meta,
                Ok(None) => {
                    lose(label, "gone while the folder was listed");
                    continue;
                }
                Err(e) => {
                    lose(label, &e.to_string());
                    continue;
                }
            };
            if meta.symlink {
                lose("symbolic link", "symbolic link, not followed");
                continue;
            }
            match meta.kind {
                EntryKind::File => named.push((name, false, Some(meta))),
                EntryKind::Dir => {
                    if self.opts.skip == Some((meta.dev, meta.ino)) && meta.ino != 0 {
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
                        let lossy = name.to_string_lossy().into_owned();
                        self.walked.losses.push(WalkLoss {
                            address: join(address, &lossy),
                            parent: address.to_string(),
                            source_rel: rel_of(dirs, Some(name)),
                            what: "entry".to_string(),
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
            for (name, _, _) in &named {
                let lossy = name.to_string_lossy().into_owned();
                self.walked.losses.push(WalkLoss {
                    address: join(address, &lossy),
                    parent: address.to_string(),
                    source_rel: rel_of(dirs, Some(name)),
                    what: "entry".to_string(),
                    why: "no unique output name found, not read".to_string(),
                });
            }
            return Ok(Vec::new());
        }
        Ok(named
            .into_iter()
            .zip(leaves)
            .map(|((name, dir, meta), leaf)| match (dir, meta) {
                (false, Some(meta)) => Pending::File { name, leaf, meta },
                _ => Pending::Dir { name, leaf },
            })
            .collect())
    }
}
