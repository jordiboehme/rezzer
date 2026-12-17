// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Folders opened once, for every write, read and removal under the output folder.
//!
//! [`Folder`] is also the shared handle of the collection crate: it is public, with metadata
//! ([`Meta`]) and the name rule ([`is_plain_component`]) next to it.
//!
//! A [`Folder`] on Unix holds an open handle of its folder (`O_DIRECTORY`) and does each step
//! relative to it (`openat`, `mkdirat`, `unlinkat`, `fstatat`), so a folder that someone swaps
//! for a symlink or for another folder after it was opened takes no write, read or removal
//! elsewhere. Every method takes one path component, never a path: an empty name, `.`, `..`
//! or a name with `/` or a backslash (off Unix also a `:`) is refused with
//! [`ErrorKind::InvalidInput`]. The last component is opened with `O_NOFOLLOW`, so that one
//! flag guards the whole path. Only the output folder itself is opened by its path
//! ([`Folder::open`], [`Folder::create`]): it may be a symlink the user chose, and it is
//! resolved once there. It must be readable as well as writable, since it is opened for
//! reading (`O_RDONLY | O_DIRECTORY`).
//!
//! Known Windows limit (0.1.0): on other systems a `Folder` keeps its path, and each call
//! checks the entry with `symlink_metadata` and then opens it by name, as before. A folder
//! under the output folder that someone swaps for a link between that check and the call can
//! still redirect a write or a removal there. Handle-relative calls on Windows need
//! `NtCreateFile` with a root handle, which this code does not use yet. The file identity
//! ([`Meta::dev`], [`Meta::ino`]) is there on Windows too: the volume serial number and the file
//! id of a handle opened for the entry (`GetFileInformationByHandleEx` with `FileIdInfo`).
//!
//! Writes are atomic ([`Folder::write_atomic`]): the bytes go to a temporary file
//! `.<name>.rezzer-<pid>-<n>` (in the folder or in a given temporary folder on the same file
//! system), are synced, and only then take the name by `rename`. A reader never sees half a
//! file, and the temporary file is removed on every error. [`WriteMode::New`] never replaces:
//! the temporary file is hard-linked to the name (which fails on an existing entry, a symlink
//! included) and then unlinked. Where the file system has no hard links (`ENOTSUP`, `EPERM`
//! or `EMLINK`: exFAT, FAT, many SMB shares) it checks without following a symlink that the
//! name is free and then renames; that fallback has the small race the old exclusive create
//! also had (an entry made between the check and the rename is replaced). [`Folder::rename_into`]
//! has the same fallback, with the same race, where the file system does not know
//! `RENAME_NOREPLACE` (`EINVAL`, `ENOSYS`, `ENOTSUP`, `EOPNOTSUPP`) and on Unix systems
//! without that flag. `write_atomic` syncs the file, not the folder: the caller calls
//! [`Folder::sync`] for the new name to survive a power loss.
//! [`WriteMode::ReplaceIfChanged`] keeps an existing file whose content is the same (for a
//! `.md` file [`same_but_generated`]: the `generated:` line of the frontmatter is ignored), so
//! a second identical run leaves the file, its time and its old `generated.at` untouched.

use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// What an entry of a folder is, never following a symlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory (not a symlink to one).
    Dir,
    /// Anything else: a symlink, a FIFO, a socket, a device.
    Other,
}

/// How [`Folder::write_atomic`] treats a name that is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Never replace: an existing entry (also a symlink) makes the write fail.
    New,
    /// Replace an existing file, or a symlink itself, never its target.
    Replace,
    /// As `Replace`, but an existing file with the same content stays as it is.
    ReplaceIfChanged,
}

/// What [`Folder::write_atomic`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The name was free and now holds the bytes.
    Created,
    /// The name held something else and now holds the bytes.
    Replaced,
    /// The name already held the same content and was not touched.
    Unchanged,
}

/// Whether two Markdown files are the same but for the `generated:` line in the leading `---`
/// block (the time a run wrote it). Only the first such line inside that block is ignored, and
/// only when it sits at the same line index in both files (a line that moved is a change); a
/// `generated:` line in the body is compared like any other. Without a leading block on both
/// sides the bytes are compared.
pub fn same_but_generated(old: &[u8], new: &[u8]) -> bool {
    match (without_generated(old), without_generated(new)) {
        (Some(a), Some(b)) => a == b,
        _ => old == new,
    }
}

/// The text without the first `generated: ` line of the leading `---` block, with the index of
/// that line in the block (`None` when it has none); `None` when the text has no such block
/// (opened and closed by a line `---`).
fn without_generated(text: &[u8]) -> Option<(Vec<u8>, Option<usize>)> {
    let fence = |line: &[u8]| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        line.strip_suffix(b"\r").unwrap_or(line) == b"---"
    };
    let mut lines = text.split_inclusive(|b| *b == b'\n');
    let opener = lines.next().filter(|line| fence(line))?;
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(opener);
    let mut dropped = None;
    for (index, line) in lines.by_ref().enumerate() {
        if fence(line) {
            out.extend_from_slice(line);
            out.extend(lines.flatten());
            return Some((out, dropped));
        }
        if dropped.is_none() && line.starts_with(b"generated: ") {
            dropped = Some(index);
        } else {
            out.extend_from_slice(line);
        }
    }
    None
}

/// How much longer an old Markdown file may be than the new content and still be read for
/// the comparison: its `generated: { by: rezzer/x.y.z, at: <time> }` line is under 100 bytes,
/// so 256 leaves room. A longer old file differs from the new one anyway or is not ours.
const GENERATED_SLACK: usize = 256;

/// The most random-named temporary files [`Folder::write_atomic`] tries: a name is 64 random
/// bits plus the process id and a counter, so a collision means a planted or foreign file with
/// that very name, and more tries would not find a free one a second time.
const TMP_ATTEMPTS: usize = 8;

/// A counter for temporary names.
static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// Test switch: the temporary names the next calls of this thread take, in order.
    static FORCED_TMP_NAMES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 64 random bits from the operating system (the keys of the standard library's `RandomState`
/// come from its random source, on every system).
fn random_part() -> u64 {
    use std::hash::BuildHasher;
    std::collections::hash_map::RandomState::new().hash_one(0u8)
}

/// The temporary name for `name`: a hidden file Crystalline skips, with the name cut to
/// 100 bytes (at a character) so the whole stays under the 255 byte limit of file names. The
/// process id, a counter and a random part keep it apart from the leftover of a crashed run
/// (a container starts at the same process id every time) and from other processes.
fn tmp_name(name: &str) -> String {
    #[cfg(test)]
    if let Some(forced) = FORCED_TMP_NAMES.with(|q| {
        let mut q = q.borrow_mut();
        (!q.is_empty()).then(|| q.remove(0))
    }) {
        return forced;
    }
    let mut end = name.len().min(100);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(
        ".{}.rezzer-{}-{n}-{:016x}",
        &name[..end],
        std::process::id(),
        random_part()
    )
}

/// A folder opened once (see the module docs).
#[derive(Debug)]
pub struct Folder {
    /// The path for messages; on Unix it is never opened again.
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

/// What `lstat` tells about an entry, an open file or a folder handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    /// What the entry is, never following a symlink.
    pub kind: EntryKind,
    /// Whether the entry is a symlink (then `kind` is [`EntryKind::Other`]); a FIFO or a
    /// device is `Other` without it.
    pub symlink: bool,
    /// The size in bytes.
    pub size: u64,
    /// The modification time in nanoseconds since the Unix epoch (negative before it).
    pub modified_ns: i128,
    /// The device of the entry (on Windows the volume serial number); 0 where the system does
    /// not say.
    pub dev: u64,
    /// The inode of the entry (on Windows the file id on the volume); 0 where the system does
    /// not say (on Windows also an id longer than 64 bits, as ReFS gives, which would not fit).
    pub ino: u64,
}

/// Whether `name` is one plain path component (the rule every [`Folder`] method applies): not
/// empty, `.` or `..`, without `/` or a backslash, and off Unix also one normal component
/// without a drive or `:`.
pub fn is_plain_component(name: &OsStr) -> bool {
    plain(name, cfg!(not(unix))) && one_normal(name)
}

/// Whether `name` is one plain path component: not empty, `.` or `..`, and without `/` or a
/// backslash. With `drive`, a `:` is refused too, so a Windows name such as `C:x.md` cannot
/// name another drive's folder.
fn plain(name: &OsStr, drive: bool) -> bool {
    let bytes = name.as_encoded_bytes();
    !(bytes.is_empty()
        || bytes == b"."
        || bytes == b".."
        || bytes
            .iter()
            .any(|b| matches!(b, b'/' | b'\\') || (drive && *b == b':')))
}

/// `name` when it is one path component, else an [`ErrorKind::InvalidInput`] error. Off Unix
/// the name must also parse as exactly one normal component, so joining it to the folder's
/// path never drops or leaves that path.
fn component(name: &OsStr) -> io::Result<&OsStr> {
    if !is_plain_component(name) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not a plain file name", name.display()),
        ));
    }
    Ok(name)
}

/// On Unix [`plain`] is the whole rule: the kernel takes the name as it is.
#[cfg(unix)]
fn one_normal(_: &OsStr) -> bool {
    true
}

/// Whether `name` parses as exactly one normal component (no drive, root or share prefix).
#[cfg(not(unix))]
fn one_normal(name: &OsStr) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(std::path::Component::Normal(_))) && parts.next().is_none()
}

/// The error for a subfolder that is a symlink, a file or anything but a plain directory.
fn not_plain(name: &str) -> io::Error {
    io::Error::new(
        ErrorKind::NotADirectory,
        format!("{name} exists and is not a plain directory"),
    )
}

/// The error for a file that was not there at the check but is now.
fn appeared() -> io::Error {
    io::Error::other("it appeared while Rezzer was writing and is not replaced")
}

impl Folder {
    /// The folder's path, for messages only.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Makes the output folder `path` and its parents when missing, then opens it as
    /// [`Folder::open`] does. Called only after the check passed, so a failed check makes
    /// nothing.
    pub fn create(path: &Path) -> io::Result<Folder> {
        std::fs::create_dir_all(path)?;
        Folder::open(path)?.ok_or_else(|| io::Error::from(ErrorKind::NotFound))
    }

    /// Writes `bytes` as the file `name` in one atomic step (see the module docs): a
    /// temporary file in `tmp` (default: this folder) is written, synced and then moved to the
    /// name, so a reader sees the old file or the whole new one. `mode` says what an existing
    /// name means. The temporary file is removed on every error.
    ///
    /// The file is synced, the folder is not: the new name survives a power loss only after
    /// the caller has called [`Folder::sync`] on the folder (and on `tmp` when it is another
    /// one).
    ///
    /// With [`WriteMode::ReplaceIfChanged`] the old file is compared first and a same one
    /// costs no temporary file and no sync.
    pub fn write_atomic(
        &self,
        name: &str,
        bytes: &[u8],
        mode: WriteMode,
        tmp: Option<&Folder>,
    ) -> io::Result<Written> {
        let os = component(OsStr::new(name))?;
        let mut existed = false;
        if mode == WriteMode::ReplaceIfChanged {
            let old = match self.open_file(os) {
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                other => other?,
            };
            if let Some(old) = old {
                let md = name.ends_with(".md");
                let cap = bytes.len() + if md { GENERATED_SLACK } else { 0 };
                let mut old_bytes = Vec::new();
                // One byte more than the cap shows that the old file is longer.
                io::Read::read_to_end(&mut io::Read::take(old, cap as u64 + 1), &mut old_bytes)?;
                let same = old_bytes.len() <= cap
                    && if md {
                        same_but_generated(&old_bytes, bytes)
                    } else {
                        old_bytes == bytes
                    };
                if same {
                    return Ok(Written::Unchanged);
                }
                existed = true;
            }
        }
        let tmp_dir = tmp.unwrap_or(self);
        let (temp, mut file) = (|| {
            let mut last = None;
            for _ in 0..TMP_ATTEMPTS {
                let temp = tmp_name(name);
                match tmp_dir.create_file(&temp) {
                    Ok(file) => return Ok((temp, file)),
                    // Not ours: never removed, and a new name is tried.
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => last = Some(e),
                    Err(e) => return Err(e),
                }
            }
            Err(last.unwrap_or_else(|| io::Error::from(ErrorKind::AlreadyExists)))
        })()?;
        let result = (|| {
            use std::io::Write;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            match mode {
                WriteMode::New => {
                    tmp_dir.link_new(&temp, self, name)?;
                    Ok(Written::Created)
                }
                WriteMode::Replace | WriteMode::ReplaceIfChanged => {
                    // Also a symlink or the like at the name, which the rename replaces.
                    existed = existed || self.kind(os)?.is_some();
                    tmp_dir.rename_over(&temp, self, name)?;
                    Ok(if existed {
                        Written::Replaced
                    } else {
                        Written::Created
                    })
                }
            }
        })();
        // After a rename the temporary name is gone and this fails with NotFound, which is
        // fine; after a link or an error it removes the leftover.
        let _ = tmp_dir.remove_file(OsStr::new(&temp));
        result
    }

    /// Creates the file `name` exclusively for writing, never through a symlink; an existing
    /// entry fails it.
    pub fn create_file(&self, name: &str) -> io::Result<std::fs::File> {
        self.create_file_impl(component(OsStr::new(name))?)
    }

    /// Creates a new temporary file for `name` exclusively for writing, under a hidden name
    /// with 64 random bits, the process id and a counter (the names [`Folder::write_atomic`]
    /// uses), never through a symlink. Gives the name and the file. A taken name is never
    /// opened; after [`TMP_ATTEMPTS`] taken names it fails.
    pub fn create_temp(&self, name: &str) -> io::Result<(String, std::fs::File)> {
        let mut last = None;
        for _ in 0..TMP_ATTEMPTS {
            let temp = tmp_name(name);
            match self.create_file(&temp) {
                Ok(file) => return Ok((temp, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| io::Error::other("no free temporary name")))
    }
}

#[cfg(unix)]
pub use unix::file_meta;

#[cfg(unix)]
mod unix {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags};
    use rustix::io::Errno;

    use super::{EntryKind, Folder, Meta, appeared, component, not_plain};

    #[cfg(test)]
    thread_local! {
        /// Test switch: the error the hard-link steps of this thread fail with.
        pub(super) static FORCED_LINK_ERRNO: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    }

    /// The error a test forced for the hard-link step; none in a release build.
    fn forced_link_errno() -> Option<Errno> {
        #[cfg(test)]
        return FORCED_LINK_ERRNO
            .with(std::cell::Cell::get)
            .map(Errno::from_raw_os_error);
        #[cfg(not(test))]
        None
    }

    /// Whether the system says "not supported" (`ENOTSUP` and `EOPNOTSUPP` are two values on
    /// macOS and the BSDs, one on Linux).
    fn unsupported(e: Errno) -> bool {
        e == Errno::NOTSUP || e == Errno::OPNOTSUPP
    }

    /// The kind of a file type, a symlink as [`EntryKind::Other`].
    fn kind_of(file_type: FileType) -> EntryKind {
        match file_type {
            FileType::RegularFile => EntryKind::File,
            FileType::Directory => EntryKind::Dir,
            _ => EntryKind::Other,
        }
    }

    /// The [`Meta`] of a `stat` result.
    fn meta_of(stat: &rustix::fs::Stat) -> Meta {
        let file_type = FileType::from_raw_mode(stat.st_mode);
        // The field types differ by system (`st_dev` is a signed 32 bit number on macOS, with
        // the high bit set for a major number of 128 or more), so the cast is a no-op on some.
        // `as` keeps the bits, so two such devices stay apart.
        #[allow(clippy::unnecessary_cast)]
        let dev = stat.st_dev as u64;
        #[allow(clippy::unnecessary_cast)]
        let ino = stat.st_ino as u64;
        Meta {
            kind: kind_of(file_type),
            symlink: file_type == FileType::Symlink,
            size: u64::try_from(stat.st_size).unwrap_or(0),
            modified_ns: i128::from(stat.st_mtime) * 1_000_000_000 + i128::from(stat.st_mtime_nsec),
            dev,
            ino,
        }
    }

    /// The [`Meta`] of an open file (`fstat`).
    pub fn file_meta(file: &File) -> io::Result<Meta> {
        Ok(meta_of(&rustix::fs::fstat(file)?))
    }

    impl Folder {
        /// What `name` is with its size, time and identity (`fstatat` without following a
        /// symlink); `None` when it is missing.
        pub fn meta(&self, name: &OsStr) -> io::Result<Option<Meta>> {
            let name = component(name)?;
            match rustix::fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => Ok(Some(meta_of(&stat))),
                Err(Errno::NOENT) => Ok(None),
                Err(e) => Err(e.into()),
            }
        }

        /// The [`Meta`] of the folder itself (`fstat` of the handle).
        pub fn self_meta(&self) -> io::Result<Meta> {
            Ok(meta_of(&rustix::fs::fstat(&self.fd)?))
        }

        /// Opens the existing subfolder `name` read-only, also a name that is not UTF-8. Nothing
        /// is made and a symlink, a file or anything but a plain directory is refused.
        pub fn sub_os(&self, name: &OsStr) -> io::Result<Folder> {
            let os = component(name)?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match rustix::fs::openat(&self.fd, os, flags, Mode::empty()) {
                Ok(fd) => Ok(Folder {
                    path: self.path.join(os),
                    fd,
                }),
                Err(Errno::LOOP | Errno::NOTDIR) => Err(not_plain(&name.display().to_string())),
                Err(e) => Err(e.into()),
            }
        }

        /// Opens the output folder `path` (one `open` with `O_DIRECTORY`, following a
        /// symlink the user chose); `None` when it is missing.
        pub fn open(path: &Path) -> io::Result<Option<Folder>> {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
            match rustix::fs::openat(CWD, path, flags, Mode::empty()) {
                Ok(fd) => Ok(Some(Folder {
                    path: path.to_path_buf(),
                    fd,
                })),
                Err(Errno::NOENT) => Ok(None),
                Err(e) => Err(e.into()),
            }
        }

        /// What `name` is (`fstatat` without following a symlink); `None` when it is missing.
        pub fn kind(&self, name: &OsStr) -> io::Result<Option<EntryKind>> {
            let name = component(name)?;
            match rustix::fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => Ok(Some(kind_of(FileType::from_raw_mode(stat.st_mode)))),
                Err(Errno::NOENT) => Ok(None),
                Err(e) => Err(e.into()),
            }
        }

        /// Opens the subfolder `name`, made first when `create` (an existing one is fine). A
        /// symlink, a file or anything but a plain directory there is refused.
        pub fn sub(&self, name: &str, create: bool) -> io::Result<Folder> {
            let os = component(OsStr::new(name))?;
            if create {
                match rustix::fs::mkdirat(&self.fd, os, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match rustix::fs::openat(&self.fd, os, flags, Mode::empty()) {
                Ok(fd) => Ok(Folder {
                    path: self.path.join(name),
                    fd,
                }),
                // A symlink gives `ELOOP`, a file `ENOTDIR` (Linux may give either for a link).
                Err(Errno::LOOP | Errno::NOTDIR) => Err(not_plain(name)),
                Err(e) => Err(e.into()),
            }
        }

        /// Opens the regular file `name` for reading, never through a symlink; `None` when it
        /// is a symlink or anything but a regular file. `O_NONBLOCK` keeps a FIFO from
        /// waiting for a writer; it does nothing for a regular file.
        pub fn open_file(&self, name: &OsStr) -> io::Result<Option<File>> {
            let name = component(name)?;
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let fd = match rustix::fs::openat(&self.fd, name, flags, Mode::empty()) {
                Ok(fd) => fd,
                Err(Errno::LOOP) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let stat = rustix::fs::fstat(&fd)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Ok(None);
            }
            Ok(Some(File::from(fd)))
        }

        /// `O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW` (see [`Folder::create_file`]).
        pub(super) fn create_file_impl(&self, name: &OsStr) -> io::Result<File> {
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd = rustix::fs::openat(&self.fd, name, flags, Mode::from_raw_mode(0o666))?;
            Ok(File::from(fd))
        }

        /// Opens the file `name` for appending, made when missing, never through a symlink
        /// (`O_CREAT | O_APPEND | O_WRONLY | O_NOFOLLOW`).
        pub fn open_append(&self, name: &str) -> io::Result<File> {
            let name = component(OsStr::new(name))?;
            let flags = OFlags::WRONLY
                | OFlags::CREATE
                | OFlags::APPEND
                | OFlags::NOFOLLOW
                | OFlags::CLOEXEC;
            let fd = rustix::fs::openat(&self.fd, name, flags, Mode::from_raw_mode(0o666))?;
            Ok(File::from(fd))
        }

        /// Opens the file `name` to hold a lock on it (`File::try_lock`), made when missing,
        /// never truncated, never through a symlink (`O_CREAT | O_RDWR | O_NOFOLLOW`). Read and
        /// write access, not append only: Windows locks a file only through a handle with read
        /// or write access, and the same call serves both systems.
        pub fn open_lock(&self, name: &str) -> io::Result<File> {
            let name = component(OsStr::new(name))?;
            let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd = rustix::fs::openat(&self.fd, name, flags, Mode::from_raw_mode(0o666))?;
            Ok(File::from(fd))
        }

        /// Gives the file `name` of this folder the name `to_name` in `to` as a second hard
        /// link, which fails on an existing entry; then the old name is unlinked by the
        /// caller. Where hard links are not possible (`ENOTSUP`, `EPERM`, `EMLINK`) it checks
        /// without following that `to_name` is free and renames (the small race in the
        /// module docs).
        pub(super) fn link_new(&self, name: &str, to: &Folder, to_name: &str) -> io::Result<()> {
            let (from, target) = (
                component(OsStr::new(name))?,
                component(OsStr::new(to_name))?,
            );
            let linked = match forced_link_errno() {
                Some(errno) => Err(errno),
                None => rustix::fs::linkat(&self.fd, from, &to.fd, target, AtFlags::empty()),
            };
            match linked {
                Ok(()) => Ok(()),
                Err(Errno::EXIST) => Err(appeared()),
                Err(e) if unsupported(e) || e == Errno::PERM || e == Errno::MLINK => {
                    match rustix::fs::statat(&to.fd, target, AtFlags::SYMLINK_NOFOLLOW) {
                        Ok(_) => Err(appeared()),
                        Err(Errno::NOENT) => {
                            Ok(rustix::fs::renameat(&self.fd, from, &to.fd, target)?)
                        }
                        Err(e) => Err(e.into()),
                    }
                }
                Err(e) => Err(e.into()),
            }
        }

        /// Renames the file `name` onto `to_name` in `to`, replacing what is there (a symlink
        /// itself, never its target).
        pub(super) fn rename_over(&self, name: &str, to: &Folder, to_name: &str) -> io::Result<()> {
            let (from, target) = (
                component(OsStr::new(name))?,
                component(OsStr::new(to_name))?,
            );
            Ok(rustix::fs::renameat(&self.fd, from, &to.fd, target)?)
        }

        /// Moves the entry `name` to `to_name` in `to` and never replaces a target (an
        /// existing entry, a symlink included, fails it and both stay): `renameat2` with
        /// `RENAME_NOREPLACE` on Linux, `renameatx_np` with `RENAME_EXCL` on macOS. A file
        /// system that does not know the flag gets a no-follow existence check and a rename
        /// (the small race in the module docs).
        pub fn rename_into(&self, name: &OsStr, to: &Folder, to_name: &str) -> io::Result<()> {
            let (from, target) = (component(name)?, component(OsStr::new(to_name))?);
            #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
            {
                use rustix::fs::RenameFlags;
                match rustix::fs::renameat_with(
                    &self.fd,
                    from,
                    &to.fd,
                    target,
                    RenameFlags::NOREPLACE,
                ) {
                    Ok(()) => return Ok(()),
                    Err(e) if e == Errno::INVAL || e == Errno::NOSYS || unsupported(e) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            match rustix::fs::statat(&to.fd, target, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
                Err(Errno::NOENT) => Ok(rustix::fs::renameat(&self.fd, from, &to.fd, target)?),
                Err(e) => Err(e.into()),
            }
        }

        /// Flushes the folder's entries to disk (`fsync` of the handle), so a rename or a new
        /// file survives a crash.
        pub fn sync(&self) -> io::Result<()> {
            Ok(rustix::fs::fsync(&self.fd)?)
        }

        /// Removes the file `name`; a symlink itself is removed, never its target.
        pub fn remove_file(&self, name: &OsStr) -> io::Result<()> {
            let name = component(name)?;
            Ok(rustix::fs::unlinkat(&self.fd, name, AtFlags::empty())?)
        }

        /// Removes the empty folder `name`; a symlink or a folder with entries stays.
        pub fn remove_dir(&self, name: &str) -> io::Result<()> {
            let name = component(OsStr::new(name))?;
            Ok(rustix::fs::unlinkat(&self.fd, name, AtFlags::REMOVEDIR)?)
        }

        /// The entries of the folder with their kinds, without `.` and `..`.
        pub fn entries(&self) -> io::Result<Vec<(OsString, EntryKind)>> {
            let mut entries = Vec::new();
            for entry in Dir::read_from(&self.fd)? {
                let entry = entry?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name == "." || name == ".." {
                    continue;
                }
                let kind = match entry.file_type() {
                    // Some file systems do not say: ask without following. A listed name is
                    // one component already, also one with a backslash (a legal Unix name).
                    FileType::Unknown => {
                        match rustix::fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                            Ok(stat) => kind_of(FileType::from_raw_mode(stat.st_mode)),
                            // Gone since the listing.
                            Err(Errno::NOENT) => continue,
                            Err(e) => return Err(e.into()),
                        }
                    }
                    file_type => kind_of(file_type),
                };
                entries.push((name.to_os_string(), kind));
            }
            Ok(entries)
        }
    }
}

#[cfg(not(unix))]
pub use by_path::file_meta;

/// Elsewhere a [`Folder`] keeps its path: each call checks the entry by name first (the
/// known Windows limit in the module docs).
#[cfg(not(unix))]
mod by_path {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io::{self, ErrorKind};
    use std::path::Path;

    use super::{EntryKind, Folder, Meta, appeared, component, not_plain};

    /// The [`Meta`] of std metadata with the identity `(dev, ino)` (0 when not known).
    fn meta_of(meta: &std::fs::Metadata, (dev, ino): (u64, u64)) -> Meta {
        let modified_ns =
            meta.modified()
                .map_or(0, |time| match time.duration_since(std::time::UNIX_EPOCH) {
                    Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(0),
                    Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(0),
                });
        Meta {
            kind: kind_of(meta.file_type()),
            symlink: meta.file_type().is_symlink(),
            size: meta.len(),
            modified_ns,
            dev,
            ino,
        }
    }

    /// The [`Meta`] of an open file, with its identity.
    pub fn file_meta(file: &File) -> io::Result<Meta> {
        Ok(meta_of(&file.metadata()?, handle_id(file)))
    }

    /// The identity of an open handle: the volume serial number and the file id
    /// (`GetFileInformationByHandleEx` with `FileIdInfo`). `(0, 0)` where the file system gives
    /// none (the call fails or gives 0, as some network shares do), and where the id needs more
    /// than 64 bits (ReFS): a shortened id could name two files, so it is "not known" instead.
    #[cfg(windows)]
    fn handle_id(file: &File) -> (u64, u64) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_128, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        const SIZE: u32 = std::mem::size_of::<FILE_ID_INFO>() as u32;
        let mut info = FILE_ID_INFO {
            VolumeSerialNumber: 0,
            FileId: FILE_ID_128 {
                Identifier: [0; 16],
            },
        };
        // SAFETY: the handle is open for as long as `file` is borrowed, and `info` is a
        // FILE_ID_INFO of `SIZE` bytes that only this call writes, as the class asks for.
        let done = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                SIZE,
            )
        };
        if done == 0 {
            return (0, 0);
        }
        // The id is little-endian; a 64-bit NTFS id fills the first 8 bytes only.
        match u64::try_from(u128::from_le_bytes(info.FileId.Identifier)) {
            Ok(ino) if ino != 0 => (info.VolumeSerialNumber, ino),
            _ => (0, 0),
        }
    }

    /// No identity on the other systems without Unix calls.
    #[cfg(not(windows))]
    fn handle_id(_: &File) -> (u64, u64) {
        (0, 0)
    }

    /// The [`Meta`] of `path` with its identity, from a handle opened for its metadata only
    /// (no read or write access, every share mode, so it never blocks another program), a link
    /// itself and never its target unless `follow`. `None` when it is missing. Where no handle
    /// can be opened (a file another program holds without sharing), the std metadata of the
    /// path without an identity.
    fn path_meta(path: &Path, follow: bool) -> io::Result<Option<Meta>> {
        match open_for_meta(path, follow) {
            Ok(file) => Ok(Some(file_meta(&file)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => {
                let meta = if follow {
                    std::fs::metadata(path)
                } else {
                    std::fs::symlink_metadata(path)
                };
                match meta {
                    Ok(meta) => Ok(Some(meta_of(&meta, (0, 0)))),
                    Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e),
                }
            }
        }
    }

    /// Opens `path` for its metadata only: a folder too (`FILE_FLAG_BACKUP_SEMANTICS`), and a
    /// link itself unless `follow` (`FILE_FLAG_OPEN_REPARSE_POINT`), as std's own metadata does.
    #[cfg(windows)]
    fn open_for_meta(path: &Path, follow: bool) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let flags = if follow {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        };
        std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(flags)
            .open(path)
    }

    /// Without Windows calls a handle gives nothing more than the path: the std metadata.
    #[cfg(not(windows))]
    fn open_for_meta(_: &Path, _: bool) -> io::Result<File> {
        Err(io::Error::from(ErrorKind::Unsupported))
    }

    /// The kind of a file type, a symlink as [`EntryKind::Other`].
    fn kind_of(file_type: std::fs::FileType) -> EntryKind {
        if file_type.is_file() {
            EntryKind::File
        } else if file_type.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::Other
        }
    }

    impl Folder {
        /// What `name` is with its size, time and identity, without following a symlink;
        /// `None` when it is missing.
        pub fn meta(&self, name: &OsStr) -> io::Result<Option<Meta>> {
            path_meta(&self.path.join(component(name)?), false)
        }

        /// The [`Meta`] of the folder itself, by its path (a handle opened now, not one kept
        /// for the folder, so a symlink at the path is followed; the known limit in the module
        /// docs).
        pub fn self_meta(&self) -> io::Result<Meta> {
            path_meta(&self.path, true)?.ok_or_else(|| io::Error::from(ErrorKind::NotFound))
        }

        /// The existing subfolder `name`; anything but a plain directory is refused.
        pub fn sub_os(&self, name: &OsStr) -> io::Result<Folder> {
            let path = self.path.join(component(name)?);
            match self.kind(name)? {
                Some(EntryKind::Dir) => Ok(Folder { path }),
                Some(_) => Err(not_plain(&name.display().to_string())),
                None => Err(io::Error::from(ErrorKind::NotFound)),
            }
        }

        /// The output folder `path` when it is a folder (a link the user chose is followed);
        /// `None` when it is missing.
        pub fn open(path: &Path) -> io::Result<Option<Folder>> {
            match std::fs::metadata(path) {
                Ok(meta) if meta.is_dir() => Ok(Some(Folder {
                    path: path.to_path_buf(),
                })),
                Ok(_) => Err(io::Error::new(
                    ErrorKind::NotADirectory,
                    "it exists and is not a directory",
                )),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        /// What `name` is, without following a symlink; `None` when it is missing.
        pub fn kind(&self, name: &OsStr) -> io::Result<Option<EntryKind>> {
            match std::fs::symlink_metadata(self.path.join(component(name)?)) {
                Ok(meta) => Ok(Some(kind_of(meta.file_type()))),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        /// The subfolder `name`, made first when `create`; anything but a plain directory
        /// there is refused.
        pub fn sub(&self, name: &str, create: bool) -> io::Result<Folder> {
            let path = self.path.join(component(OsStr::new(name))?);
            if create {
                match std::fs::create_dir(&path) {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                    _ => {}
                }
            }
            match self.kind(OsStr::new(name))? {
                Some(EntryKind::Dir) => Ok(Folder { path }),
                Some(_) => Err(not_plain(name)),
                None => Err(io::Error::from(ErrorKind::NotFound)),
            }
        }

        /// The regular file `name`, opened for reading; `None` for anything else, an error
        /// ([`ErrorKind::NotFound`]) when it is missing.
        pub fn open_file(&self, name: &OsStr) -> io::Result<Option<File>> {
            match self.kind(name)? {
                Some(EntryKind::File) => {}
                // Missing is an error, as from `openat` on Unix, not "no regular file".
                None => return Err(io::Error::from(ErrorKind::NotFound)),
                Some(_) => return Ok(None),
            }
            let file = File::open(self.path.join(name))?;
            Ok(file.metadata()?.is_file().then_some(file))
        }

        /// Creates the file `name` exclusively for writing.
        pub(super) fn create_file_impl(&self, name: &OsStr) -> io::Result<File> {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.path.join(name))
        }

        /// Opens the file `name` for appending, made when missing; a symlink is refused (by
        /// a check first, the known limit in the module docs).
        pub fn open_append(&self, name: &str) -> io::Result<File> {
            let os = component(OsStr::new(name))?;
            if matches!(self.kind(os)?, Some(kind) if kind != EntryKind::File) {
                return Err(io::Error::other("it is not a regular file"));
            }
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(self.path.join(os))
        }

        /// Opens the file `name` to hold a lock on it, made when missing, never truncated; a
        /// symlink is refused (by a check first, the known limit in the module docs).
        /// `LockFileEx` needs a handle with `GENERIC_READ` or `GENERIC_WRITE`; an append-only
        /// handle (`FILE_APPEND_DATA`) fails with "Access is denied", so this asks for both.
        pub fn open_lock(&self, name: &str) -> io::Result<File> {
            let os = component(OsStr::new(name))?;
            if matches!(self.kind(os)?, Some(kind) if kind != EntryKind::File) {
                return Err(io::Error::other("it is not a regular file"));
            }
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.path.join(os))
        }

        /// Gives the file `name` the name `to_name` in `to` as a hard link, never replacing;
        /// without links, a check and a rename.
        pub(super) fn link_new(&self, name: &str, to: &Folder, to_name: &str) -> io::Result<()> {
            let from = self.path.join(component(OsStr::new(name))?);
            let target = to.path.join(component(OsStr::new(to_name))?);
            match std::fs::hard_link(&from, &target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(appeared()),
                Err(_) => {
                    if to.kind(OsStr::new(to_name))?.is_some() {
                        return Err(appeared());
                    }
                    std::fs::rename(from, target)
                }
            }
        }

        /// Renames the file `name` onto `to_name` in `to`, replacing what is there.
        pub(super) fn rename_over(&self, name: &str, to: &Folder, to_name: &str) -> io::Result<()> {
            let from = self.path.join(component(OsStr::new(name))?);
            std::fs::rename(from, to.path.join(component(OsStr::new(to_name))?))
        }

        /// Moves the entry `name` to `to_name` in `to` and never replaces a target (a check
        /// first, the known limit in the module docs).
        pub fn rename_into(&self, name: &OsStr, to: &Folder, to_name: &str) -> io::Result<()> {
            let from = self.path.join(component(name)?);
            let target = to.path.join(component(OsStr::new(to_name))?);
            if to.kind(OsStr::new(to_name))?.is_some() {
                return Err(io::Error::from(ErrorKind::AlreadyExists));
            }
            std::fs::rename(from, target)
        }

        /// Nothing to flush by handle here.
        pub fn sync(&self) -> io::Result<()> {
            Ok(())
        }

        /// Removes the file `name`; a symlink itself is removed, never its target.
        pub fn remove_file(&self, name: &OsStr) -> io::Result<()> {
            std::fs::remove_file(self.path.join(component(name)?))
        }

        /// Removes the empty folder `name`.
        pub fn remove_dir(&self, name: &str) -> io::Result<()> {
            std::fs::remove_dir(self.path.join(component(OsStr::new(name))?))
        }

        /// The entries of the folder with their kinds.
        pub fn entries(&self) -> io::Result<Vec<(OsString, EntryKind)>> {
            let mut entries = Vec::new();
            for entry in std::fs::read_dir(&self.path)? {
                let entry = entry?;
                entries.push((entry.file_name(), kind_of(entry.file_type()?)));
            }
            Ok(entries)
        }
    }
}

#[cfg(test)]
mod rule_tests {
    use std::ffi::OsStr;

    use super::plain;

    /// The name rule of every system, checked on any host.
    #[test]
    fn only_one_plain_component_is_a_name() {
        for name in ["a/b", "..", ".", "", "a\\b", "/a", "a/"] {
            for drive in [false, true] {
                assert!(!plain(OsStr::new(name), drive), "{name:?} {drive}");
            }
        }
        for name in ["a.md", "page-1.png", ".hidden", "a b.md", "a..b"] {
            assert!(plain(OsStr::new(name), true), "{name:?}");
        }
        // A `:` names a drive on Windows; on Unix it is a plain char.
        for name in ["C:x.md", "C:", "a:b.md"] {
            assert!(!plain(OsStr::new(name), true), "{name:?}");
            assert!(plain(OsStr::new(name), false), "{name:?}");
        }
    }

    #[cfg(not(unix))]
    #[test]
    fn a_drive_name_is_refused() {
        for name in ["C:x.md", "C:", "\\\\server\\share"] {
            let err = super::component(OsStr::new(name)).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{name:?}");
        }
    }
}

/// The temporary names: random, and a taken one is never removed.
#[cfg(test)]
mod tmp_tests {
    use std::io::ErrorKind;

    use super::{FORCED_TMP_NAMES, Folder, TMP_ATTEMPTS, WriteMode, Written, tmp_name};

    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn two_names_differ_in_the_random_part() {
        let (a, b) = (tmp_name("x.md"), tmp_name("x.md"));
        assert_ne!(a, b);
        assert!(a.starts_with(".x.md.rezzer-"), "{a}");
    }

    /// Plants files at the names the next write asks for: it goes on to a free name while it
    /// has tries left, and fails (leaving the planted files) when it has none.
    #[test]
    fn a_taken_temporary_name_gets_a_retry_within_the_bound() {
        for planted in [0, 1, TMP_ATTEMPTS - 1, TMP_ATTEMPTS] {
            let dir = tempfile::tempdir().unwrap();
            let f = Folder::create(dir.path()).unwrap();
            let forced: Vec<String> = (0..=TMP_ATTEMPTS).map(|i| format!(".t{i}")).collect();
            for name in &forced[..planted] {
                std::fs::write(dir.path().join(name), "foreign").unwrap();
            }
            FORCED_TMP_NAMES.with(|q| *q.borrow_mut() = forced);
            let result = f.write_atomic("a.md", b"x", WriteMode::New, None);
            FORCED_TMP_NAMES.with(|q| q.borrow_mut().clear());
            if planted < TMP_ATTEMPTS {
                assert_eq!(result.unwrap(), Written::Created, "{planted}");
                assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), b"x");
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
                assert!(!dir.path().join("a.md").exists());
            }
            // The planted files are never removed and nothing else is left.
            let left = names(dir.path());
            assert_eq!(
                left.iter().filter(|n| n.starts_with(".t")).count(),
                planted,
                "{left:?}"
            );
            assert_eq!(left.len(), planted + usize::from(planted < TMP_ATTEMPTS));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;
    use std::io::ErrorKind;
    use std::os::unix::fs::symlink;

    use super::{EntryKind, Folder, WriteMode};

    /// A handle keeps pointing at the folder it opened: a swap of its name for a symlink
    /// redirects no write.
    #[test]
    fn a_swapped_parts_folder_takes_no_write_elsewhere() {
        let root = tempfile::tempdir().unwrap();
        let out = Folder::create(root.path()).unwrap();
        let victim = root.path().join("victim");
        std::fs::create_dir(&victim).unwrap();
        let parts = out.sub("x.parts", true).unwrap();
        std::fs::rename(root.path().join("x.parts"), root.path().join("moved")).unwrap();
        symlink(&victim, root.path().join("x.parts")).unwrap();
        parts
            .write_atomic("a.md", b"part", WriteMode::New, None)
            .unwrap();
        assert_eq!(
            std::fs::read(root.path().join("moved/a.md")).unwrap(),
            b"part"
        );
        assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
        // A handle opened now refuses the link.
        let err = out.sub("x.parts", false).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotADirectory, "{err}");
        assert_eq!(
            err.to_string(),
            "x.parts exists and is not a plain directory"
        );
    }

    #[test]
    fn a_symlinked_subfolder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let out = Folder::create(&root.path().join("out")).unwrap();
        let victim = root.path().join("victim");
        std::fs::create_dir(&victim).unwrap();
        symlink(&victim, root.path().join("out/x.assets")).unwrap();
        std::fs::write(root.path().join("out/y.parts"), "mine").unwrap();
        for name in ["x.assets", "y.parts"] {
            for create in [true, false] {
                let err = out.sub(name, create).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::NotADirectory, "{name}: {err}");
                assert_eq!(
                    err.to_string(),
                    format!("{name} exists and is not a plain directory")
                );
            }
        }
        assert_eq!(
            out.kind(OsStr::new("x.assets")).unwrap(),
            Some(EntryKind::Other)
        );
        assert_eq!(
            out.kind(OsStr::new("y.parts")).unwrap(),
            Some(EntryKind::File)
        );
        assert_eq!(out.kind(OsStr::new("none")).unwrap(), None);
        // A missing folder is not made without `create`.
        let err = out.sub("z.parts", false).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound, "{err}");
        assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
        // An existing plain folder is fine, also with `create`.
        out.sub("z.parts", true).unwrap();
        out.sub("z.parts", true).unwrap();
        assert_eq!(
            out.kind(OsStr::new("z.parts")).unwrap(),
            Some(EntryKind::Dir)
        );
    }

    /// The output folder itself may be a symlink the user chose: it is resolved once.
    #[test]
    fn an_output_folder_that_is_a_symlink_is_used() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = root.path().join("link");
        symlink(&real, &link).unwrap();
        let out = Folder::open(&link).unwrap().unwrap();
        assert_eq!(out.path(), link);
        out.write_atomic("a.md", b"a", WriteMode::New, None)
            .unwrap();
        assert_eq!(std::fs::read(real.join("a.md")).unwrap(), b"a");
        let out = Folder::create(&link).unwrap();
        out.sub("a.parts", true)
            .unwrap()
            .write_atomic("b.md", b"b", WriteMode::New, None)
            .unwrap();
        assert_eq!(std::fs::read(real.join("a.parts/b.md")).unwrap(), b"b");
        // A missing folder is no handle; one under a file is an error, not a missing one.
        assert!(Folder::open(&root.path().join("none")).unwrap().is_none());
        std::fs::write(root.path().join("file"), "mine").unwrap();
        let err = Folder::open(&root.path().join("file/out")).err().unwrap();
        assert_ne!(err.kind(), ErrorKind::NotFound, "{err}");
        assert!(Folder::create(&root.path().join("file/out")).is_err());
    }

    #[test]
    fn a_name_with_a_separator_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let out = Folder::create(root.path()).unwrap();
        // Each of these would reach an existing entry if it were taken as a path.
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/b/c"), "keep").unwrap();
        let refused = |result: std::io::Result<()>, name: &str, what: &str| {
            let err = result.unwrap_err();
            assert_eq!(
                err.kind(),
                ErrorKind::InvalidInput,
                "{what} {name:?}: {err}"
            );
        };
        for name in ["a/b", "a/b/c", "..", ".", "", "a\\b", "/a"] {
            let os = OsStr::new(name);
            refused(out.kind(os).map(drop), name, "kind");
            refused(out.sub(name, false).map(drop), name, "sub");
            refused(out.sub(name, true).map(drop), name, "sub create");
            refused(out.open_file(os).map(drop), name, "open_file");
            refused(
                out.write_atomic(name, b"x", WriteMode::New, None).map(drop),
                name,
                "write_atomic",
            );
            refused(out.remove_file(os), name, "remove_file");
            refused(out.remove_dir(name), name, "remove_dir");
        }
        assert_eq!(std::fs::read(root.path().join("a/b/c")).unwrap(), b"keep");
        let names: Vec<_> = out.entries().unwrap().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["a"]);
    }

    /// Where hard links fail, `New` renames after a no-follow check, and still never replaces.
    #[test]
    fn new_falls_back_to_rename_where_hard_links_fail() {
        let dir = tempfile::tempdir().unwrap();
        let f = Folder::create(dir.path()).unwrap();
        let force = |errno| super::unix::FORCED_LINK_ERRNO.with(|c| c.set(errno));
        let mut expected = Vec::new();
        // Named by position, not by number: on Linux `ENOTSUP` and `EOPNOTSUPP` are one value,
        // so a name from the number would be written twice and the second `New` refused.
        for (i, errno) in [libc::ENOTSUP, libc::EPERM, libc::EMLINK, libc::EOPNOTSUPP]
            .into_iter()
            .enumerate()
        {
            force(Some(errno));
            let name = format!("{i}-{errno}.md");
            assert_eq!(
                f.write_atomic(&name, b"one", WriteMode::New, None).unwrap(),
                super::Written::Created
            );
            assert!(f.write_atomic(&name, b"two", WriteMode::New, None).is_err());
            // A symlink there is an entry too, and stays.
            symlink("nowhere", root_path(&dir, "l")).unwrap();
            assert!(f.write_atomic("l", b"two", WriteMode::New, None).is_err());
            std::fs::remove_file(root_path(&dir, "l")).unwrap();
            assert_eq!(std::fs::read(root_path(&dir, &name)).unwrap(), b"one");
            expected.push(name);
        }
        // Another error is not a reason to fall back.
        force(Some(libc::EIO));
        assert!(f.write_atomic("io.md", b"x", WriteMode::New, None).is_err());
        force(None);
        expected.sort();
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, expected);
    }

    fn root_path(dir: &tempfile::TempDir, name: &str) -> std::path::PathBuf {
        dir.path().join(name)
    }

    /// A FIFO swapped in for a file is not opened in a way that waits for a writer.
    #[test]
    fn a_fifo_is_never_waited_for() {
        let root = tempfile::tempdir().unwrap();
        let out = Folder::create(root.path()).unwrap();
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(root.path().join("a.md").as_os_str().as_bytes());
        // SAFETY: a valid NUL-terminated path; mkfifo only reads it.
        assert_eq!(unsafe { libc::mkfifo(path.unwrap().as_ptr(), 0o600) }, 0);
        assert_eq!(
            out.kind(OsStr::new("a.md")).unwrap(),
            Some(EntryKind::Other)
        );
        assert!(out.open_file(OsStr::new("a.md")).unwrap().is_none());
    }

    #[test]
    fn entries_give_each_kind_without_following() {
        let root = tempfile::tempdir().unwrap();
        let out = Folder::create(root.path()).unwrap();
        out.write_atomic("file.md", b"x", WriteMode::New, None)
            .unwrap();
        out.sub("dir", true).unwrap();
        symlink(root.path().join("dir"), root.path().join("link")).unwrap();
        let mut entries = out.entries().unwrap();
        entries.sort();
        let expected = [
            ("dir", EntryKind::Dir),
            ("file.md", EntryKind::File),
            ("link", EntryKind::Other),
        ]
        .map(|(n, k)| (n.into(), k));
        assert_eq!(entries, expected);
        // A symlink is removed itself, never its target; an empty folder goes.
        out.remove_file(OsStr::new("link")).unwrap();
        assert!(root.path().join("dir").is_dir());
        out.remove_dir("dir").unwrap();
        out.remove_file(OsStr::new("file.md")).unwrap();
        assert!(out.entries().unwrap().is_empty());
        // A `New` write never replaces.
        out.write_atomic("a.md", b"first", WriteMode::New, None)
            .unwrap();
        let err = out
            .write_atomic("a.md", b"second", WriteMode::New, None)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "it appeared while Rezzer was writing and is not replaced"
        );
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut out.open_file(OsStr::new("a.md")).unwrap().unwrap(),
            &mut text,
        )
        .unwrap();
        assert_eq!(text, "first");
    }
}
