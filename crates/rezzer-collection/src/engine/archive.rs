// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ZIP archives in a run: how one is opened (a file of the source folder, the run's own file
//! or bytes sent inline), and how a member is unpacked on the calling thread for a worker.
//!
//! Members are unpacked on the one thread that feeds the workers, one at a time and in address
//! order, so an archive is open only while its members are fed. A member up to the cut
//! ([`rezzer_detect::IN_MEMORY_MAX`], or `TestHooks::member_in_memory_max`) is held in memory;
//! a larger one is unpacked into a temporary file in `.rezzer/tmp/`. The job queue holds at
//! most `workers` jobs, each worker one, and the feeder one more while the queue is full, so a
//! run holds at most `2 * workers + 1` members in memory, each at most the cut.

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::rc::Rc;
use std::sync::Arc;

use rezzer_pipeline::{Folder, file_meta};
use zipguard::{Caps, ZipError};

use super::{Ctx, changed};
use crate::walk::{ZipContainer, ZipPlace, file_stamp, member_stamp};

/// Where a run finds an archive again.
pub(super) enum Origin {
    /// A file of the source folder: its folders from the root and its name.
    Folder { dirs: Vec<OsString>, name: OsString },
    /// The run's own source (a file or bytes, see [`Top`]).
    Top,
}

/// The run's own source when it is an archive.
pub(super) enum Top {
    /// A ZIP file, open since the plan; never opened again by path.
    File(File),
    /// A ZIP archive sent inline.
    Bytes(Arc<[u8]>),
}

/// An archive of the run, by its number in [`crate::At::Member`].
pub(super) struct Archive {
    /// The archive's level address.
    pub address: String,
    pub from: Origin,
    /// The file stamp at walk time (`f:<size>:<mtime>`); `""` for bytes.
    pub stamp: String,
    /// The archive's size in bytes.
    pub size: u64,
    /// The archive as a unit's `container` names it: its path, or `data:<name>`.
    pub container: String,
    pub place: ZipPlace,
}

impl Archive {
    /// The most bytes the run unpacks from this archive: `max_container_bytes`, and at most
    /// `max_ratio` times the archive's size. No entry may pass the ratio, so their sum cannot
    /// honestly pass it either.
    pub fn budget(&self, ctx: &Ctx<'_>) -> u64 {
        let limits = &ctx.pipeline.config().limits;
        limits
            .max_container_bytes
            .min(u64::from(limits.max_ratio).saturating_mul(self.size))
    }
}

/// The bytes of an archive.
pub(super) enum Bytes {
    File(File),
    Memory(Cursor<Arc<[u8]>>),
}

impl Read for Bytes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Bytes::File(f) => f.read(buf),
            Bytes::Memory(c) => c.read(buf),
        }
    }
}

impl Seek for Bytes {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Bytes::File(f) => f.seek(pos),
            Bytes::Memory(c) => c.seek(pos),
        }
    }
}

/// A reader that remembers its first I/O error, so a source that cannot be read is told from
/// an archive that is damaged: zipguard names both as a damaged archive.
pub(super) struct Watched {
    inner: Bytes,
    failed: Rc<Cell<Option<io::ErrorKind>>>,
}

impl Watched {
    fn note<T>(&self, r: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &r
            && self.failed.get().is_none()
        {
            self.failed.set(Some(e.kind()));
        }
        r
    }
}

impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let r = self.inner.read(buf);
        self.note(r)
    }
}

impl Seek for Watched {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let r = self.inner.seek(pos);
        self.note(r)
    }
}

/// An open archive of the run.
pub(super) type Open = ZipContainer<Watched>;

/// Why an archive could not be opened.
pub(super) enum OpenFail {
    /// The source could not be read (gone, changed, an I/O error): its old outputs stay.
    Unreadable(String),
    /// The archive is not one Rezzer reads (damaged, ambiguous, too many entries).
    Bad(ZipError),
}

impl OpenFail {
    /// The not-read reason.
    pub fn why(&self) -> String {
        match self {
            OpenFail::Unreadable(why) => why.clone(),
            OpenFail::Bad(e @ ZipError::Limit { .. }) => {
                format!("{e}; raise max_container_entries in the [limits] section of the config")
            }
            OpenFail::Bad(e) => e.to_string(),
        }
    }

    /// Whether the archive's contents are unknown, so its old outputs stay: a source that
    /// could not be read, or an archive cut by the entry limit (as a cut folder walk keeps
    /// what it did not see).
    pub fn unknown(&self) -> bool {
        matches!(
            self,
            OpenFail::Unreadable(_) | OpenFail::Bad(ZipError::Limit { .. })
        )
    }
}

fn kind_reason(kind: io::ErrorKind) -> String {
    match kind {
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::NotFound => "gone".to_string(),
        kind => format!("could not be read ({kind})"),
    }
}

impl Ctx<'_> {
    /// Opens `archive` and lists its entries, checking that it is still the file the walk saw.
    pub(super) fn open_archive(&self, archive: &Archive) -> Result<Open, OpenFail> {
        self.event(|| format!("open {}", archive.address));
        let bytes = match &archive.from {
            Origin::Folder { dirs, name } => {
                let dir = self.source_dir(dirs).map_err(OpenFail::Unreadable)?;
                let Some(folder) = dir.as_ref().or(self.src_root.as_ref()) else {
                    return Err(OpenFail::Unreadable("no source folder".to_string()));
                };
                let file = self
                    .open_checked(folder, name, &archive.stamp)
                    .map_err(OpenFail::Unreadable)?;
                Bytes::File(file)
            }
            Origin::Top => match &self.top {
                Some(Top::File(file)) => {
                    let meta =
                        file_meta(file).map_err(|e| OpenFail::Unreadable(kind_reason(e.kind())))?;
                    if file_stamp(&meta) != archive.stamp {
                        return Err(OpenFail::Unreadable(changed("size or time changed")));
                    }
                    let file = file
                        .try_clone()
                        .map_err(|e| OpenFail::Unreadable(kind_reason(e.kind())))?;
                    Bytes::File(file)
                }
                Some(Top::Bytes(bytes)) => Bytes::Memory(Cursor::new(bytes.clone())),
                None => return Err(OpenFail::Unreadable("no archive".to_string())),
            },
        };
        let failed = Rc::new(Cell::new(None));
        let reader = Watched {
            inner: bytes,
            failed: failed.clone(),
        };
        let max = usize::try_from(self.pipeline.config().limits.max_container_entries)
            .unwrap_or(usize::MAX);
        ZipContainer::open(reader, max, archive.place.clone()).map_err(|e| match failed.get() {
            Some(kind) => OpenFail::Unreadable(kind_reason(kind)),
            None => OpenFail::Bad(e),
        })
    }
}

/// A temporary file in `.rezzer/tmp/`, removed when dropped (after its read, or when its job
/// is never run). A crash leaves it to the next run, which empties `tmp/` before it works.
pub(super) struct TempFile<'c> {
    pub tmp: &'c Folder,
    pub name: String,
}

impl Drop for TempFile<'_> {
    fn drop(&mut self) {
        let _ = self.tmp.remove_file(OsStr::new(&self.name));
    }
}

/// An unpacked member.
pub(super) enum Payload<'c> {
    Bytes(Vec<u8>),
    Spilled(TempFile<'c>),
}

/// A member for a worker: what it needs besides its walk item.
pub(super) struct Member<'c> {
    /// The member's own name (the last part of its path), for detection and the title.
    pub name: String,
    /// The archive, as `container`.
    pub container: String,
    /// The member's path in the archive, as `container_member`.
    pub path: String,
    pub payload: Payload<'c>,
}

/// Where unpacked bytes go: memory up to `cut`, then a temporary file.
struct Sink<'c> {
    cut: u64,
    buf: Vec<u8>,
    tmp: &'c Folder,
    leaf: String,
    file: Option<(TempFile<'c>, File)>,
}

impl Write for Sink<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Some((_, file)) = &mut self.file {
            file.write_all(data)?;
            return Ok(data.len());
        }
        if self.buf.len() as u64 + data.len() as u64 > self.cut {
            let (name, mut file) = self.tmp.create_temp(&self.leaf)?;
            let guard = TempFile {
                tmp: self.tmp,
                name,
            };
            file.write_all(&self.buf)?;
            file.write_all(data)?;
            self.buf = Vec::new();
            self.file = Some((guard, file));
            return Ok(data.len());
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some((_, file)) => file.flush(),
            None => Ok(()),
        }
    }
}

/// What became of a member that could not be unpacked.
pub(super) enum Unpacked {
    /// A not-read line with this reason; the run goes on.
    NotRead(String),
    /// A temporary file could not be written: an output-side error, the run stops.
    Stop(String),
}

/// The not-read reason of a member that zipguard stopped, naming the limit and where it is
/// set.
pub(super) fn member_why(e: &ZipError, budget: u64) -> String {
    match e {
        ZipError::Encrypted(_) => "encrypted, no password given".to_string(),
        ZipError::Limit { what } if what.contains("compression ratio") => {
            format!("{e}; raise max_ratio in the [limits] section of the config")
        }
        ZipError::Limit { what } if what.contains("total unpacked size") => format!(
            "{e}: this archive may unpack to at most {budget} bytes in all, the smaller of \
             max_container_bytes and max_ratio times its size"
        ),
        ZipError::Limit { what } if what.contains("entry size") => {
            format!("{e}; raise max_file_bytes in the [limits] section of the config")
        }
        e => e.to_string(),
    }
}

/// Unpacks entry `index` of `open` for the unit `leaf`: into memory up to `cut`, else into a
/// temporary file in `tmp`. `stamp` is the member's stamp at walk time.
#[allow(clippy::too_many_arguments)]
pub(super) fn unpack<'c>(
    open: &mut Open,
    index: usize,
    stamp: &str,
    leaf: &str,
    container: &str,
    caps: Caps,
    budget: u64,
    cut: u64,
    tmp: &'c Folder,
) -> Result<(Member<'c>, bool), Unpacked> {
    let Some(info) = open.entries().get(index) else {
        return Err(Unpacked::NotRead(changed("the archive changed")));
    };
    if member_stamp(info) != stamp {
        return Err(Unpacked::NotRead(changed("the archive changed")));
    }
    let Ok(parts) = info.parts.clone() else {
        return Err(Unpacked::NotRead(changed("the archive changed")));
    };
    let mut sink = Sink {
        cut,
        buf: Vec::new(),
        tmp,
        leaf: leaf.to_string(),
        file: None,
    };
    match open.copy_to(index, &mut sink, caps) {
        Ok(_) => {}
        Err(ZipError::Write(why)) => {
            return Err(Unpacked::Stop(format!(
                "cannot write a temporary file in {}: {why}",
                tmp.path().display()
            )));
        }
        Err(e) => return Err(Unpacked::NotRead(member_why(&e, budget))),
    }
    let (payload, spilled) = match sink.file.take() {
        Some((guard, file)) => {
            drop(file);
            (Payload::Spilled(guard), true)
        }
        None => (Payload::Bytes(std::mem::take(&mut sink.buf)), false),
    };
    let name = parts.last().cloned().unwrap_or_default();
    Ok((
        Member {
            name,
            container: container.to_string(),
            path: parts.join("/"),
            payload,
        },
        spilled,
    ))
}
