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
//! run holds at most `2 * workers + 1` members in memory, each at most the cut: with the
//! default cut of 64 MiB and 16 workers that is 33 members, about 2.1 GiB, before the
//! readers' own memory. A member's buffer grows by doubling from 64 KiB chunks, so at a cut
//! that is not a power of two it may reserve up to twice the cut before it spills.
//!
//! How much one archive may unpack (`max_container_bytes`) is decided by the walk from the
//! sizes the directory declares, in archive order (see [`crate::ZipContainer`]), so the same
//! archive is cut the same way on every run. Each member is then held to its declared size: a
//! member whose real bytes pass it fails alone.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::rc::Rc;
use std::sync::Arc;

use rezzer_pipeline::{Folder, file_meta};
use zipguard::{Caps, ZipError};

use super::{Ctx, changed};
use crate::walk::{ZipContainer, ZipPlace, encrypted_why, file_stamp, member_stamp};

/// Where a run finds an archive again.
#[derive(Clone)]
pub(super) enum Origin {
    /// A file of the source folder: its folders from the root and its name.
    Folder { dirs: Vec<OsString>, name: OsString },
    /// The run's own source (a file or bytes, see [`Top`]).
    Top,
    /// A member of another archive of the run: that archive's number and the member's index.
    Nested { parent: usize, index: usize },
}

/// The run's own source when it is an archive.
pub(super) enum Top {
    /// A ZIP file, open since the plan; never opened again by path.
    File(File),
    /// A ZIP archive sent inline.
    Bytes(Arc<[u8]>),
}

/// An archive of the run, by its number in [`crate::At::Member`].
#[derive(Clone)]
pub(super) struct Archive {
    /// The archive's level address.
    pub address: String,
    pub from: Origin,
    /// The file stamp at walk time (`f:<size>:<mtime>`); `""` for bytes.
    pub stamp: String,
    /// The outermost archive as a unit's `container` names it: its path, or `data:<name>`.
    pub container: String,
    /// The path of this archive inside the outermost one, with a closing `/`; `""` for the
    /// outermost. A member's `container_member` is this prefix and its own path.
    pub prefix: String,
    /// How deep the archive is: 1 for the outermost, 2 for an archive in it, and so on.
    pub nest: u32,
    /// For a nested archive its size as its parent declares it; 0 else.
    pub size: u64,
    pub place: ZipPlace,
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
    /// The first I/O error: its kind and text.
    failed: Rc<RefCell<Option<(io::ErrorKind, String)>>>,
    /// A test's I/O error for every read while set (`TestHooks::archive_read_error` and
    /// `TestHooks::member_read_error`).
    inject: Rc<RefCell<Option<String>>>,
}

impl Watched {
    fn note<T>(&self, r: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &r {
            let mut failed = self.failed.borrow_mut();
            if failed.is_none() {
                *failed = Some((e.kind(), e.to_string()));
            }
        }
        r
    }
}

impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let injected = self.inject.borrow().clone();
        let r = match injected {
            Some(error) => Err(io::Error::other(error)),
            None => self.inner.read(buf),
        };
        self.note(r)
    }
}

impl Seek for Watched {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let r = self.inner.seek(pos);
        self.note(r)
    }
}

/// An open archive of the run, with what its reader saw: an I/O error tells a source that
/// could not be read (which may pass) from bytes that are damaged (which stay so).
pub(super) struct Open {
    zip: ZipContainer<Watched>,
    failed: Rc<RefCell<Option<(io::ErrorKind, String)>>>,
    inject: Rc<RefCell<Option<String>>>,
}

impl std::ops::Deref for Open {
    type Target = ZipContainer<Watched>;
    fn deref(&self) -> &Self::Target {
        &self.zip
    }
}

impl std::ops::DerefMut for Open {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.zip
    }
}

/// Opens `bytes` as an archive at `place` within `max` entries, watching its reads; `inject`
/// is a test's I/O error.
fn open_watched(
    bytes: Bytes,
    max: usize,
    place: ZipPlace,
    inject: Option<String>,
) -> Result<Open, OpenFail> {
    let failed = Rc::new(RefCell::new(None));
    let inject = Rc::new(RefCell::new(inject));
    let reader = Watched {
        inner: bytes,
        failed: failed.clone(),
        inject: inject.clone(),
    };
    match ZipContainer::open(reader, max, place) {
        Ok(zip) => {
            // A test's error for the whole archive ends with its open: members read clean.
            Ok(Open {
                zip,
                failed,
                inject,
            })
        }
        Err(e) => Err(match failed.borrow_mut().take() {
            Some((kind @ (io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound), _)) => {
                OpenFail::Unreadable(kind_reason(kind))
            }
            Some((_, text)) => OpenFail::Unreadable(format!("could not be read: {text}")),
            None => OpenFail::Bad(e),
        }),
    }
}

/// Why an archive could not be opened. Either way its contents are unknown, so its old
/// member outputs stay and its members are tried again on the next run: a damaged or cut
/// archive may be one still being copied, which does not prove its members are gone.
pub(super) enum OpenFail {
    /// The source could not be read (gone, changed, an I/O error).
    Unreadable(String),
    /// The archive is not one Rezzer reads (damaged, ambiguous, too many entries).
    Bad(ZipError),
    /// A limit or an unpack error stopped it, with the reason.
    Why(String),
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
            OpenFail::Why(why) => why.clone(),
        }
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
            Origin::Nested { .. } => {
                return Err(OpenFail::Unreadable(
                    "a nested archive is opened from its parent".to_string(),
                ));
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
        let inject = self
            .opts
            .hooks
            .archive_read_error
            .as_ref()
            .and_then(|hook| hook(&archive.address));
        let max = usize::try_from(self.pipeline.config().limits.max_container_entries)
            .unwrap_or(usize::MAX);
        open_watched(bytes, max, archive.place.clone(), inject)
    }
}

impl Ctx<'_> {
    /// Opens the nested `archive` from its open `parent`: unpacks the member into memory (at
    /// most `max_nested_container_bytes`, held to its declared size), or takes `bytes` the walk
    /// already unpacked of this very member, and lists its entries.
    pub(super) fn open_nested(
        &self,
        parent: &mut Open,
        archive: &Archive,
        bytes: Option<Vec<u8>>,
    ) -> Result<Open, OpenFail> {
        self.event(|| format!("open {}", archive.address));
        let Origin::Nested { index, .. } = archive.from else {
            return Err(OpenFail::Unreadable("not a nested archive".to_string()));
        };
        let limits = &self.pipeline.config().limits;
        let Some(info) = parent.entries().get(index) else {
            return Err(OpenFail::Unreadable(changed("the archive changed")));
        };
        if member_stamp(info) != archive.stamp {
            return Err(OpenFail::Unreadable(changed("the archive changed")));
        }
        // Reached when the journal says the member is an archive and the limit is lower now:
        // the walk's own rule never unpacks a larger member (see `is_nested_zip`).
        if info.size > limits.max_nested_container_bytes {
            return Err(OpenFail::Why(nested_size_why(
                info.size,
                limits.max_nested_container_bytes,
            )));
        }
        let bytes = match bytes {
            Some(bytes) => bytes,
            None => {
                self.event(|| format!("unpack {}", archive.address));
                let size = info.size;
                let shown = archive.prefix.trim_end_matches('/').to_string();
                let caps = Caps {
                    max_entry_bytes: size,
                    max_ratio: u64::from(limits.max_ratio),
                    remaining_total: u64::MAX,
                };
                let mut bytes = Vec::new();
                // As for a member (see `unpack`): an I/O error reading the parent may pass and
                // is tried again; anything else comes from the bytes and is settled.
                parent.failed.borrow_mut().take();
                *parent.inject.borrow_mut() = self
                    .opts
                    .hooks
                    .nested_read_error
                    .as_ref()
                    .and_then(|hook| hook(&archive.address));
                let copied = parent.copy_to(index, &mut bytes, caps);
                parent.inject.borrow_mut().take();
                let io = parent.failed.borrow_mut().take();
                if let Err(e) = copied {
                    return Err(match io {
                        Some((_, text)) => {
                            OpenFail::Unreadable(format!("could not be read: {text}"))
                        }
                        None => OpenFail::Why(member_why(
                            &e,
                            &shown,
                            Some(size),
                            self.request.password.is_some(),
                        )),
                    });
                }
                bytes
            }
        };
        let inject = self
            .opts
            .hooks
            .archive_read_error
            .as_ref()
            .and_then(|hook| hook(&archive.address));
        let max = usize::try_from(limits.max_container_entries).unwrap_or(usize::MAX);
        let bytes = Bytes::Memory(Cursor::new(Arc::from(bytes)));
        open_watched(bytes, max, archive.place.clone(), inject)
    }
}

/// The reason of an archive nested deeper than `max` archives.
pub(super) fn nested_depth_why(max: u32) -> String {
    format!(
        "a ZIP archive nested deeper than max_container_depth ({max} archives), not read; \
         raise max_container_depth in the [limits] section of the config"
    )
}

/// The reason of a nested archive of `size` bytes over `max`.
pub(super) fn nested_size_why(size: u64, max: u64) -> String {
    format!(
        "a ZIP archive of {size} bytes inside an archive, more than \
         max_nested_container_bytes ({max} bytes), not read; raise \
         max_nested_container_bytes in the [limits] section of the config"
    )
}

/// The reason of a nested archive whose lines pass what is left of `max` entries.
pub(super) fn nested_entries_why(max: u64) -> String {
    format!(
        "the archives inside one archive give more than max_container_entries ({max}) journal \
         lines together (units, folder levels and not-read lines), so this one is not read; \
         raise max_container_entries in the [limits] section of the config"
    )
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
    /// Whether the member's name was read as code page 437.
    pub name_cp437: bool,
    /// How deep the member's archive is (see [`Archive::nest`]).
    pub nest: u32,
    /// The member's declared size.
    pub size: u64,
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
    /// A not-read line that is settled: the reason depends only on the member's bytes and
    /// the settings (a limit, damaged data), see `Entry::settled`.
    Settled(String),
    /// A not-read line with this reason; the run goes on.
    NotRead(String),
    /// A temporary file could not be written: an output-side error, the run stops.
    Stop(String),
}

/// The not-read reason of a member that zipguard stopped, naming the limit and where it is
/// set. `declared` says the entry cap was the member's declared size.
/// `password_given` says the request has a password (see [`encrypted_why`]).
pub(super) fn member_why(
    e: &ZipError,
    name: &str,
    declared: Option<u64>,
    password_given: bool,
) -> String {
    match e {
        ZipError::Encrypted(_) => encrypted_why(password_given),
        ZipError::Limit { what } if what.contains("compression ratio") => format!(
            "limit reached: {name} exceeds the compression ratio limit; raise max_ratio in the \
             [limits] section of the config"
        ),
        ZipError::Limit { what }
            if what.contains("declared size")
                || (declared.is_some() && what.contains("entry size")) =>
        {
            match declared {
                Some(size) => format!(
                    "{name} unpacks to more than the {size} bytes the archive declares for it, \
                     not read"
                ),
                None => {
                    format!("{name} unpacks to more than the archive declares for it, not read")
                }
            }
        }
        ZipError::Limit { what } if what.contains("entry size") => format!(
            "limit reached: {name} exceeds the entry size limit; raise max_file_bytes in the \
             [limits] section of the config"
        ),
        // The text names the entry by its own name; the member's path says where it is.
        e => format!("{name}: {e}"),
    }
}

/// Unpacks entry `index` of `open` for the unit `leaf`: into memory up to `cut`, else into a
/// temporary file in `tmp`. `stamp` is the member's stamp at walk time. The member may unpack
/// to at most `max_file_bytes` (it is a file to read) and to at most its declared size (the
/// archive's total was planned from the declared sizes), and at most `max_ratio` bytes per
/// compressed byte.
#[allow(clippy::too_many_arguments)]
pub(super) fn unpack<'c>(
    open: &mut Open,
    index: usize,
    stamp: &str,
    leaf: &str,
    archive: &Archive,
    (max_file_bytes, max_ratio): (u64, u64),
    cut: u64,
    tmp: &'c Folder,
    inject: Option<String>,
    password_given: bool,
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
    let name_cp437 = info.name_cp437;
    let declared_size = info.size;
    // A second guard: zip 9.10.1 already stops an entry that outgrows its declared size
    // ("larger than its declared size"), and `member_why` gives both the same reason, so no
    // test can trip this cap through the crate. It stays in case a later zip stops checking.
    let declared = (info.size < max_file_bytes).then_some(info.size);
    let caps = Caps {
        max_entry_bytes: declared.unwrap_or(max_file_bytes),
        max_ratio,
        // The total was decided by the walk from the declared sizes, and each member is held
        // to its own: nothing is left for a running total to stop.
        remaining_total: u64::MAX,
    };
    let mut sink = Sink {
        cut,
        buf: Vec::new(),
        tmp,
        leaf: leaf.to_string(),
        file: None,
    };
    open.failed.borrow_mut().take();
    *open.inject.borrow_mut() = inject;
    let copied = open.copy_to(index, &mut sink, caps);
    open.inject.borrow_mut().take();
    let io = open.failed.borrow_mut().take();
    match copied {
        Ok(_) => {}
        Err(ZipError::Write(why)) => {
            return Err(Unpacked::Stop(format!(
                "cannot write a temporary file in {}: {why}",
                tmp.path().display()
            )));
        }
        Err(e) => {
            // An I/O error reading the archive may pass: tried again. Anything else comes
            // from the member's bytes and the settings: settled.
            if let Some((_, text)) = io {
                return Err(Unpacked::NotRead(format!("could not be read: {text}")));
            }
            let shown = format!("{}{}", archive.prefix, parts.join("/"));
            return Err(Unpacked::Settled(member_why(
                &e,
                &shown,
                declared,
                password_given,
            )));
        }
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
            container: archive.container.clone(),
            path: format!("{}{}", archive.prefix, parts.join("/")),
            name_cp437,
            nest: archive.nest,
            size: declared_size,
            payload,
        },
        spilled,
    ))
}
