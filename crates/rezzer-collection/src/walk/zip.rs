// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A ZIP archive as a level of a collection. The archive is untrusted input: its entries are
//! listed by [`zipguard::SeekArchive`], which fails an archive that can be read two ways or has
//! a NUL byte in a name, and every entry it says is not safe (a name that climbs out, an
//! absolute name, a symbolic link, an encrypted entry) becomes a not-read line here. Entry names are never used
//! as file system paths: each path part is one sibling of its level, named by
//! [`plan_names`] like a file in a folder, so the output names follow the same rules (NFC and
//! NFD slugs, reserved names, name hashes).
//!
//! Every path in the archive that holds entries is a level, whether the archive lists a
//! directory entry for it or not. A directory entry is a level, never a unit.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Read, Seek, Write};

use rezzer_limits::Limits;
use zipguard::{Caps, EntryInfo, Listed, SeekArchive, ZipError, listable_members};

use super::{At, ContainerReader, HIDDEN_WHY, LevelItem, UnitItem, WalkLoss, WalkOptions, Walked};
use crate::names::{NameError, RESERVED_IN_LEVEL, Sibling, SiblingKind, plan_names};

/// The stamp of a member: `z:<crc32>:<compressed>:<size>`, all as the central directory
/// declares them (crc32 in 8 lower case hex digits). A re-run reads a member again when its
/// stamp changed. The declared values are only a change signal: what is unpacked is counted
/// and checked by zipguard.
pub fn member_stamp(info: &EntryInfo) -> String {
    format!("z:{:08x}:{}:{}", info.crc32, info.compressed, info.size)
}

/// Where a ZIP archive stands in the collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipPlace {
    /// The archive's number in its run, given to [`At::Member`].
    pub number: usize,
    /// The address of the level that holds the archive; `""` for the run root.
    pub parent: String,
    /// The archive's name, read lossily, for headings.
    pub title: String,
    /// The archive's source-relative path; `""` for the run's own archive.
    pub source_rel: String,
    /// The folder depth of the archive's own level (the run root is 0), so the folders in it
    /// count against `max_walk_depth` with the folders around it.
    pub depth: u32,
}

/// A ZIP archive read as a container.
pub struct ZipContainer<R: Read + Seek> {
    archive: SeekArchive<R>,
    place: ZipPlace,
}

/// What one outermost archive may still unpack, shared by the archives nested in it: the
/// bytes left of `max_container_bytes`, counted from the sizes the directories declare in a
/// fixed order (each archive in archive order, the archives nested in it after it, in archive
/// order too), so the same archive is cut the same way on every run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Total {
    /// Bytes left.
    pub bytes_left: u64,
    /// The total was passed: every later member is not read.
    pub over: bool,
}

impl Total {
    /// The whole `max_container_bytes`.
    pub fn new(limits: &Limits) -> Total {
        Total {
            bytes_left: limits.max_container_bytes,
            over: false,
        }
    }
}

/// The start of the reason of a member past the container total, so a line can be told.
pub const TOTAL_WHY: &str =
    "with this member the archive's members declare more than max_container_bytes";

/// Reads a member when a walk asks whether it is an archive of its own: unpacks it into the
/// writer within the caps.
pub type ReadMember<'a> = dyn FnMut(&mut dyn Write, Caps) -> Result<u64, ZipError> + 'a;

/// Tells whether a member (its index, facts and source-relative path) is an archive of its own,
/// which becomes a level. It may read the member.
pub type ClassifyMember<'c> = dyn FnMut(usize, &EntryInfo, &str, &mut ReadMember<'_>) -> bool + 'c;

/// One folder of the archive while it is walked.
#[derive(Default)]
struct Dir {
    /// File parts, their entry index and whether the file is an archive of its own.
    files: Vec<(String, usize, bool)>,
    /// Sub folder parts.
    dirs: BTreeSet<String>,
    /// Entries not read: label, what, why.
    losses: Vec<(String, &'static str, String)>,
}

impl<R: Read + Seek> ZipContainer<R> {
    /// Opens the archive; see [`SeekArchive::open`] for what fails it.
    pub fn open(reader: R, max_entries: usize, place: ZipPlace) -> Result<Self, ZipError> {
        Ok(ZipContainer {
            archive: SeekArchive::open(reader, max_entries)?,
            place,
        })
    }

    /// Facts about every entry, in archive order.
    pub fn entries(&self) -> &[EntryInfo] {
        self.archive.entries()
    }

    /// Unpacks entry `index` into `out` within `caps`; see [`SeekArchive::copy_to`].
    pub fn copy_to(
        &mut self,
        index: usize,
        out: &mut dyn Write,
        caps: Caps,
    ) -> Result<u64, ZipError> {
        self.archive.copy_to(index, out, caps)
    }

    /// Bytes unpacked so far, failed copies included; see [`SeekArchive::unpacked`].
    pub fn unpacked(&self) -> u64 {
        self.archive.unpacked()
    }
}

fn join(address: &str, leaf: &str) -> String {
    format!("{address}/{leaf}")
}

/// The reason of an encrypted archive member. ZIP member passwords are not supported, so a
/// given password is not tried on it, and the reason says so.
pub(crate) fn encrypted_why(password_given: bool) -> String {
    if password_given {
        "encrypted; ZIP member passwords are not supported, so the given password was not tried"
            .to_string()
    } else {
        "encrypted, no password given".to_string()
    }
}

/// A label for a name in a not-read line: control characters and quotes escaped, so a NUL
/// byte or a line break never reaches a page.
fn label(name: &str) -> String {
    name.escape_debug().to_string()
}

impl<R: Read + Seek> ZipContainer<R> {
    fn rel(&self, parts: &[String]) -> String {
        let inner = parts.join("/");
        match (self.place.source_rel.is_empty(), inner.is_empty()) {
            (true, _) => inner,
            (false, true) => self.place.source_rel.clone(),
            (false, false) => format!("{}/{inner}", self.place.source_rel),
        }
    }

    /// Sorts every entry into the folder tree, or into a loss of the folder it lies in.
    fn tree(
        &self,
        limits: &Limits,
        opts: &WalkOptions,
        total: &mut Total,
        nested: &BTreeSet<usize>,
    ) -> BTreeMap<Vec<String>, Dir> {
        let mut tree: BTreeMap<Vec<String>, Dir> = BTreeMap::new();
        tree.insert(Vec::new(), Dir::default());
        let mut cut: BTreeSet<Vec<String>> = BTreeSet::new();
        // The bytes the members planned so far declare, in archive order. The total a run may
        // unpack from this archive is decided here, from the directory, so the same archive is
        // cut the same way on every run; each member is held to its declared size when it is
        // unpacked. `max_ratio` is no part of this total: each member is held to `max_ratio`
        // times its own compressed size, the compressed sizes of entries that do not overlap
        // add up to less than the archive, so their sum stays below `max_ratio` times the
        // archive's size and a total from it could never stop a member.
        for (index, e) in self.archive.entries().iter().enumerate() {
            let parts = match &e.parts {
                Ok(parts) => parts,
                Err(why) => {
                    let what = if e.is_dir { "folder" } else { "file" };
                    let root = tree.entry(Vec::new()).or_default();
                    root.losses
                        .push((label(&e.name), what, format!("name {why}, not read")));
                    continue;
                }
            };
            let folders = if e.is_dir {
                parts.len()
            } else {
                parts.len() - 1
            };
            // The first part that is not walked: a hidden one, or a folder too deep.
            let stop = parts.iter().enumerate().find_map(|(k, part)| {
                if !opts.include_hidden && part.starts_with('.') {
                    return Some((k, HIDDEN_WHY.to_string()));
                }
                let depth = self.place.depth.saturating_add(k as u32 + 1);
                (k < folders && depth > limits.max_walk_depth).then(|| {
                    (
                        k,
                        format!("folder deeper than {} levels", limits.max_walk_depth),
                    )
                })
            });
            let end = stop.as_ref().map_or(folders, |(k, _)| *k);
            for depth in 1..=end {
                let (dir, name) = (&parts[..depth - 1], &parts[depth - 1]);
                tree.entry(dir.to_vec())
                    .or_default()
                    .dirs
                    .insert(name.clone());
                tree.entry(parts[..depth].to_vec()).or_default();
            }
            if let Some((k, why)) = stop {
                // One line per folder or file left out, however many entries it holds.
                if cut.insert(parts[..=k].to_vec()) {
                    let what = if k < folders { "folder" } else { "file" };
                    let dir = tree.entry(parts[..k].to_vec()).or_default();
                    dir.losses.push((label(&parts[k]), what, why));
                }
                continue;
            }
            if e.is_dir {
                continue;
            }
            let dir = tree.entry(parts[..folders].to_vec()).or_default();
            let name = parts[folders].clone();
            if e.is_symlink {
                dir.losses.push((
                    label(&name),
                    "symbolic link",
                    "symbolic link, not followed".to_string(),
                ));
            } else if e.encrypted {
                dir.losses
                    .push((label(&name), "file", encrypted_why(opts.password_given)));
            } else if total.over || e.size > total.bytes_left {
                total.over = true;
                dir.losses.push((
                    label(&name),
                    "file",
                    format!(
                        "{TOTAL_WHY} ({} bytes) in all, not read; raise \
                         max_container_bytes in the [limits] section of the config",
                        limits.max_container_bytes
                    ),
                ));
            } else {
                total.bytes_left -= e.size;
                dir.files.push((name, index, nested.contains(&index)));
            }
        }
        tree
    }
}

impl<R: Read + Seek> ContainerReader for ZipContainer<R> {
    fn id(&self) -> &'static str {
        "zip"
    }

    /// Lists the archive under `address` (the archive's own level): its level, the levels of
    /// its folders, a unit per readable file entry and a not-read line per entry that is not
    /// read. Nothing is unpacked, so no member is taken for an archive of its own (see
    /// [`ZipContainer::walk_with`]).
    fn walk(&self, address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked> {
        Ok(self.list(
            address,
            limits,
            opts,
            &mut Total::new(limits),
            &BTreeSet::new(),
        ))
    }
}

/// What a name of a folder of the archive stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Folder,
    File,
    /// A file that is an archive of its own.
    Nested,
}

impl<R: Read + Seek> ZipContainer<R> {
    /// [`ContainerReader::walk`] that asks `classify` of every member that may be read whether
    /// it is an archive of its own (`classify` may unpack it to tell). Such a member is named
    /// as a level and listed in [`Walked::containers`]. The member sizes count against
    /// `total`, which the archives nested in one outermost archive share.
    pub fn walk_with(
        &mut self,
        address: &str,
        limits: &Limits,
        opts: &WalkOptions,
        total: &mut Total,
        classify: &mut ClassifyMember<'_>,
    ) -> Walked {
        let mut nested = BTreeSet::new();
        // zipguard's member rules (unsafe names, links, encrypted entries) decide which
        // members may be unpacked; the total is the walk's own (`tree`), so nothing is capped.
        let uncapped = Caps {
            max_entry_bytes: u64::MAX,
            max_ratio: u64::MAX,
            remaining_total: u64::MAX,
        };
        let open: Vec<bool> = listable_members(self.archive.entries(), &uncapped)
            .iter()
            .map(|listed| matches!(listed, Listed::Member(_)))
            .collect();
        for (index, open) in open.into_iter().enumerate() {
            // Per member: a stop ends the walk before the next member may be unpacked.
            if opts.cancelled() {
                return Walked {
                    cancelled: true,
                    ..Walked::default()
                };
            }
            if !open {
                continue;
            }
            let info = self.archive.entries()[index].clone();
            let Ok(parts) = &info.parts else {
                continue;
            };
            let hidden = !opts.include_hidden && parts.iter().any(|p| p.starts_with('.'));
            if info.is_dir || hidden {
                continue;
            }
            let rel = self.rel(parts);
            let archive = &mut self.archive;
            let mut read = |out: &mut dyn Write, caps: Caps| archive.copy_to(index, out, caps);
            if classify(index, &info, &rel, &mut read) {
                nested.insert(index);
            }
        }
        self.list(address, limits, opts, total, &nested)
    }

    fn list(
        &self,
        address: &str,
        limits: &Limits,
        opts: &WalkOptions,
        total: &mut Total,
        nested: &BTreeSet<usize>,
    ) -> Walked {
        let mut walked = Walked {
            complete: true,
            ..Walked::default()
        };
        walked.levels.push(LevelItem {
            address: address.to_string(),
            parent: self.place.parent.clone(),
            title: self.place.title.clone(),
            source_rel: self.place.source_rel.clone(),
        });
        let mut tree = self.tree(limits, opts, total, nested);
        let mut stack: Vec<(Vec<String>, String)> = vec![(Vec::new(), address.to_string())];
        while let Some((parts, at)) = stack.pop() {
            let Some(dir) = tree.remove(&parts) else {
                continue;
            };
            let loss = |name: &str, what: &str, why: String| {
                let mut rel = parts.clone();
                rel.push(name.to_string());
                WalkLoss {
                    address: join(&at, name),
                    parent: at.clone(),
                    source_rel: self.rel(&rel),
                    what: what.to_string(),
                    why,
                }
            };
            for (name, what, why) in &dir.losses {
                walked.losses.push(loss(name, what, why.clone()));
            }
            // (part, what it is, entry index of a file)
            let mut named: Vec<(String, Kind, usize)> =
                dir.dirs
                    .iter()
                    .map(|d| (d.clone(), Kind::Folder, 0))
                    .chain(dir.files.iter().map(|(f, i, n)| {
                        (f.clone(), if *n { Kind::Nested } else { Kind::File }, *i)
                    }))
                    .collect();
            let leaves = loop {
                let siblings: Vec<Sibling> = named
                    .iter()
                    .map(|(name, kind, _)| Sibling {
                        name: OsString::from(name),
                        kind: if *kind == Kind::File {
                            SiblingKind::Unit
                        } else {
                            SiblingKind::Level
                        },
                    })
                    .collect();
                match plan_names(&siblings, RESERVED_IN_LEVEL) {
                    Ok(leaves) => break leaves,
                    Err(NameError::Unsettled(clash)) => {
                        let before = named.len();
                        named.retain(|(name, kind, _)| {
                            let keep = !clash.iter().any(|c| c.to_str() == Some(name));
                            if !keep {
                                let what = if *kind == Kind::Folder {
                                    "folder"
                                } else {
                                    "file"
                                };
                                let why = "no unique output name found, not read".to_string();
                                walked.losses.push(loss(&label(name), what, why));
                            }
                            keep
                        });
                        if named.len() == before {
                            for (name, kind, _) in named.drain(..) {
                                let what = if kind == Kind::Folder {
                                    "folder"
                                } else {
                                    "file"
                                };
                                let why = "no unique output name found, not read".to_string();
                                walked.losses.push(loss(&label(&name), what, why));
                            }
                            break Vec::new();
                        }
                    }
                }
            };
            for ((name, kind, index), leaf) in named.into_iter().zip(leaves) {
                let child = join(&at, &leaf);
                let mut child_parts = parts.clone();
                child_parts.push(name.clone());
                if kind == Kind::Folder {
                    walked.levels.push(LevelItem {
                        address: child.clone(),
                        parent: at.clone(),
                        title: name,
                        source_rel: self.rel(&child_parts),
                    });
                    stack.push((child_parts, child));
                } else {
                    let info = &self.archive.entries()[index];
                    let list = if kind == Kind::Nested {
                        &mut walked.containers
                    } else {
                        &mut walked.units
                    };
                    list.push(UnitItem {
                        address: child,
                        parent: at.clone(),
                        leaf,
                        source_rel: self.rel(&child_parts),
                        size: info.size,
                        stamp: member_stamp(info),
                        at: At::Member {
                            archive: self.place.number,
                            index,
                        },
                        mail: None,
                    });
                }
            }
        }
        walked
            .units
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked
            .levels
            .sort_by(|a, b| a.address.as_bytes().cmp(b.address.as_bytes()));
        walked.losses.sort_by(|a, b| {
            (a.address.as_bytes(), a.why.as_bytes()).cmp(&(b.address.as_bytes(), b.why.as_bytes()))
        });
        // The archives in it in archive order: they are walked in this order, so the total
        // they share is spent the same way on every run.
        walked.containers.sort_by_key(|c| match c.at {
            At::Member { index, .. } => index,
            At::File { .. } | At::MailFile { .. } | At::MboxRange { .. } => 0,
        });
        walked
    }
}
