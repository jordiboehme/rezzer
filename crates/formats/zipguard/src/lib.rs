// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded access to untrusted ZIP archives.
//!
//! Limits are enforced on the bytes that are really unpacked, not on the sizes the
//! archive declares.
//!
//! [`Archive`] holds a small archive in memory and fails on any unsafe entry name, for
//! readers of packaged formats. [`SeekArchive`] reads an archive through `Read + Seek`, for
//! example a file on disk, and reports an unsafe name per entry, for archives that are input
//! of their own.
//!
//! ```
//! use zipguard::{Archive, Limits};
//! assert!(Archive::open(b"not a zip", Limits::default()).is_err());
//! ```

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

use zip::read::{ArchiveOffset, Config};
use zip::result::ZipError as RawError;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, ZipArchive};

/// Bounds for one archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most entries the archive may list.
    pub max_entries: usize,
    /// Most unpacked bytes of one entry.
    pub max_entry_bytes: u64,
    /// Most unpacked bytes of the whole archive: the sum over its distinct entries. An
    /// entry read again counts once.
    pub max_total_bytes: u64,
    /// Most unpacked bytes per compressed byte of one entry.
    pub max_ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: 10_000,
            max_entry_bytes: 1 << 30,
            max_total_bytes: 4 << 30,
            max_ratio: 100,
        }
    }
}

/// Why an archive or an entry could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipError {
    /// The bytes are not a ZIP archive.
    NotZip,
    /// The archive is a ZIP but broken or unsafe; the text says how.
    Damaged(String),
    /// The entry is encrypted; the text is its name.
    Encrypted(String),
    /// No entry has this name.
    Missing(String),
    /// A limit was hit; `what` names it.
    Limit { what: String },
    /// The unpacked bytes could not be written; the text says where and why.
    Write(String),
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZipError::NotZip => write!(f, "not a ZIP archive"),
            ZipError::Damaged(why) => write!(f, "damaged ZIP archive: {why}"),
            ZipError::Encrypted(name) => write!(f, "entry {name} is encrypted"),
            ZipError::Missing(name) => write!(f, "entry {name} is not in the archive"),
            ZipError::Limit { what } => write!(f, "limit reached: {what}"),
            ZipError::Write(why) => write!(f, "could not write the unpacked entry: {why}"),
        }
    }
}

impl std::error::Error for ZipError {}

/// What [`Archive::rewrite`] asks for each entry: name and content to the new content, or `None`
/// to keep the entry.
pub type Edit<'e> = dyn FnMut(&str, Vec<u8>) -> Option<Vec<u8>> + 'e;

/// A ZIP archive held in memory, read within limits.
pub struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    names: Vec<String>,
    index: HashSet<String>,
    limits: Limits,
    /// The sum of `seen`.
    unpacked: u64,
    /// The most bytes unpacked so far from each entry.
    seen: HashMap<String, u64>,
}

impl<'a> Archive<'a> {
    /// Opens the archive and checks the entry count, every entry name and that the archive
    /// can be read only one way: no two entries with one name (also when the names differ
    /// only in `\` for `/`, in empty or `.` parts), every local header naming the entry its
    /// central directory record names, no entries that overlap.
    pub fn open(bytes: &'a [u8], limits: Limits) -> Result<Archive<'a>, ZipError> {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(open_error)?;
        if zip.len() > limits.max_entries {
            return Err(ZipError::Limit {
                what: format!("{} entries, the limit is {}", zip.len(), limits.max_entries),
            });
        }
        zip.validate_header_consistency()
            .map_err(|e| ZipError::Damaged(e.to_string()))?;
        let mut names: Vec<String> = Vec::with_capacity(zip.len());
        let mut paths: HashMap<String, usize> = HashMap::with_capacity(zip.len());
        for name in zip.file_names() {
            let name = name.map_err(|e| ZipError::Damaged(format!("entry name: {e}")))?;
            if let Some(why) = unsafe_name(&name) {
                return Err(ZipError::Damaged(format!(
                    "entry name {} {why}",
                    name.escape_debug()
                )));
            }
            let path = path_of(&name);
            if let Some(&first) = paths.get(&path) {
                return Err(ZipError::Damaged(format!(
                    "entries {} and {} have the same name",
                    names[first].escape_debug(),
                    name.escape_debug()
                )));
            }
            paths.insert(path, names.len());
            names.push(name.into_owned());
        }
        let index = names.iter().cloned().collect();
        Ok(Archive {
            zip,
            names,
            index,
            limits,
            unpacked: 0,
            seen: HashMap::new(),
        })
    }

    /// Entry names in archive order (directories included).
    pub fn names(&self) -> Vec<&str> {
        self.names.iter().map(String::as_str).collect()
    }

    /// Whether an entry has exactly this name.
    pub fn contains(&self, name: &str) -> bool {
        self.index.contains(name)
    }

    /// Unpacks one entry into memory.
    pub fn read(&mut self, name: &str) -> Result<Vec<u8>, ZipError> {
        let mut out = Vec::new();
        self.pump(name, &mut |chunk| out.extend_from_slice(chunk))?;
        Ok(out)
    }

    /// Unpacks one entry into a counter and returns its real size.
    pub fn measure(&mut self, name: &str) -> Result<u64, ZipError> {
        self.pump(name, &mut |_| {})
    }

    /// Like [`Archive::measure`], and shows `look` the unpacked bytes piece by piece. The
    /// pieces have no fixed size.
    pub fn measure_with(
        &mut self,
        name: &str,
        look: &mut dyn FnMut(&[u8]),
    ) -> Result<u64, ZipError> {
        self.pump(name, look)
    }

    /// A new archive with the same entries in the same order. `edit` gets the name and the
    /// content of each entry in `names`, one after the other, and returns the new content or
    /// `None` to keep the entry. New content above `max_entry_bytes` is an error, as for an
    /// entry that is read. The other entries are copied as they are packed.
    pub fn rewrite(
        &mut self,
        names: &HashSet<&str>,
        edit: &mut Edit<'_>,
    ) -> Result<Vec<u8>, ZipError> {
        let failed = |e: RawError| ZipError::Write(e.to_string());
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..self.names.len() {
            let name = self.names[index].clone();
            let new = if names.contains(name.as_str()) {
                let old = self.read(&name)?;
                edit(&name, old)
            } else {
                None
            };
            if let Some(content) = new {
                let max = self.limits.max_entry_bytes;
                if content.len() as u64 > max {
                    return Err(ZipError::Limit {
                        what: format!(
                            "the new content of {name} has {} bytes, the limit is {max}",
                            content.len()
                        ),
                    });
                }
                // The archive stays in this process, so it is packed for speed.
                let options = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .compression_level(Some(1))
                    .large_file(content.len() as u64 >= u64::from(u32::MAX));
                out.start_file(name.as_str(), options).map_err(failed)?;
                out.write_all(&content)
                    .map_err(|e| ZipError::Write(e.to_string()))?;
            } else {
                let entry = self
                    .zip
                    .by_index_raw(index)
                    .map_err(|e| entry_error(&name, e))?;
                out.raw_copy_file(entry).map_err(failed)?;
            }
        }
        Ok(out.finish().map_err(failed)?.into_inner())
    }

    /// Bytes unpacked so far by `read` and `measure`, each entry counted once: a second
    /// read of an entry adds only what it unpacks beyond the first, normally nothing.
    pub fn unpacked(&self) -> u64 {
        self.unpacked
    }

    fn pump(&mut self, name: &str, sink: &mut dyn FnMut(&[u8])) -> Result<u64, ZipError> {
        if !self.contains(name) {
            return Err(ZipError::Missing(name.to_string()));
        }
        let limits = self.limits;
        // What this entry unpacked before is already counted, so a re-read may use it again.
        let before = self.seen.get(name).copied().unwrap_or(0);
        let remaining = limits
            .max_total_bytes
            .saturating_sub(self.unpacked - before);
        let mut file = self.zip.by_name(name).map_err(|e| match e {
            RawError::FileNotFound => ZipError::Missing(name.to_string()),
            other => entry_error(name, other),
        })?;
        if file.encrypted() {
            return Err(ZipError::Encrypted(name.to_string()));
        }
        let caps = three_caps(
            limits.max_entry_bytes,
            file.compressed_size(),
            limits.max_ratio,
            remaining,
        );
        let (count, failure) = copy_capped(&mut file, name, caps, &mut |chunk| {
            sink(chunk);
            Ok(())
        });
        if count > before {
            self.unpacked = self.unpacked.saturating_add(count - before);
            self.seen.insert(name.to_string(), count);
        }
        match failure {
            Some(err) => Err(err),
            None => Ok(count),
        }
    }
}

/// The three caps on one entry, the smallest first decides: the entry size, the compression
/// ratio over the entry's compressed size, and what is left of the total.
fn three_caps(
    max_entry_bytes: u64,
    compressed: u64,
    max_ratio: u64,
    remaining_total: u64,
) -> [(u64, &'static str); 3] {
    [
        (max_entry_bytes, "entry size"),
        (
            compressed.max(1).saturating_mul(max_ratio),
            "compression ratio",
        ),
        (remaining_total, "total unpacked size"),
    ]
}

/// Unpacks `file` into `sink` up to the smallest of `caps`, and returns the bytes given to
/// `sink` with the reason it stopped early. Each cap allows its limit plus one byte, so a
/// stream that exceeds it is seen; that one byte proves the limit and is neither given to
/// `sink` nor counted.
fn copy_capped(
    file: &mut dyn Read,
    name: &str,
    caps: [(u64, &'static str); 3],
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> (u64, Option<ZipError>) {
    let (cap, what) = caps
        .iter()
        .min_by_key(|(cap, _)| *cap)
        .copied()
        .unwrap_or((0, "entry size"));
    let mut count: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let want = (cap.saturating_add(1) - count).min(buf.len() as u64) as usize;
        let n = match file.read(&mut buf[..want]) {
            Ok(0) => return (count, None),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.to_string().contains("larger than its declared") => {
                // The zip crate stops an entry that outgrows its header; that is a size lie.
                let what = format!("{name} is larger than its declared size");
                return (count, Some(ZipError::Limit { what }));
            }
            Err(e) => return (count, Some(ZipError::Damaged(format!("entry {name}: {e}")))),
        };
        // `want` is at most `cap + 1 - count`, so `keep` is `n` or `n - 1`.
        let keep = (n as u64).min(cap - count) as usize;
        if let Err(e) = sink(&buf[..keep]) {
            return (count, Some(ZipError::Write(format!("entry {name}: {e}"))));
        }
        count += keep as u64;
        if keep < n {
            let what = format!("{name} exceeds the {what} limit");
            return (count, Some(ZipError::Limit { what }));
        }
    }
}

/// Facts about one entry of a [`SeekArchive`], all from the central directory: nothing is
/// unpacked to learn them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    /// The name. Valid UTF-8 is read as UTF-8; other bytes without the UTF-8 flag (bit 11)
    /// are read as code page 437, the ZIP default. A name flagged as UTF-8 with bytes that
    /// are not UTF-8 is shown with U+FFFD for the bad bytes.
    pub name: String,
    /// The path parts of the name (`\` is a separator as `/` is; empty and `.` parts are left
    /// out), or why the name is not safe to use as a path: an absolute path or a drive letter,
    /// a `..` part, bytes that are not UTF-8 although the name is flagged as
    /// UTF-8, or no parts at all.
    pub parts: Result<Vec<String>, &'static str>,
    /// Whether the name was read as code page 437: its bytes are not UTF-8 and the UTF-8 flag
    /// (bit 11) is clear. The letters are then those of the ZIP default code page, which an
    /// archive from a system with another code page does not use.
    pub name_cp437: bool,
    /// Whether the entry is a directory (its name ends in a separator, or its Unix mode says
    /// so).
    pub is_dir: bool,
    /// Whether the Unix mode marks the entry as a symbolic link. Its data is the link target.
    pub is_symlink: bool,
    /// Whether the entry is encrypted. [`SeekArchive::copy_to`] never reads such an entry.
    pub encrypted: bool,
    /// The unpacked size the archive declares. Not trusted: `copy_to` counts real bytes.
    pub size: u64,
    /// The compressed size the archive declares.
    pub compressed: u64,
    /// The CRC-32 the archive declares for the unpacked bytes.
    pub crc32: u32,
}

/// Caps for one [`SeekArchive::copy_to`] call, each on the bytes really unpacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Most unpacked bytes of this entry.
    pub max_entry_bytes: u64,
    /// Most unpacked bytes per compressed byte of this entry.
    pub max_ratio: u64,
    /// What is left of the caller's budget for all entries together.
    pub remaining_total: u64,
}

/// Bytes at the end of an archive searched for end of central directory records before the
/// directory is read. A record is 22 bytes and its comment at most 65535, so every record a
/// ZIP reader may take starts in the last 65557 bytes (zip 9.10.1 searches the last
/// 65572). The window is twice that, so it holds them all with room to spare, and it is a
/// fixed size: reading it costs the same for every archive.
const END_RECORD_WINDOW: u64 = 1 << 17;

/// A ZIP archive read through `Read + Seek`, for example a file on disk, within limits.
///
/// [`SeekArchive::open`] fails the whole archive when it can be read two ways (two entries
/// with one path, a local header naming another entry than the central directory, an entry the
/// directory does not list, entries that overlap), when a name holds a NUL byte or when it lists
/// more entries than allowed. Any other unsafe entry name does not fail it:
/// [`EntryInfo::parts`] says why that entry is not safe, so the caller can name it and go on
/// with the others.
pub struct SeekArchive<R: Read + Seek> {
    zip: ZipArchive<R>,
    entries: Vec<EntryInfo>,
    /// Bytes written by every `copy_to` call so far, failed calls included.
    unpacked: u64,
}

impl<R: Read + Seek> SeekArchive<R> {
    /// Opens the archive. The entry count the end records claim is checked against
    /// `max_entries` before the central directory is read, so nothing is allocated for the
    /// claimed entries beyond that limit; the count really listed is checked again after.
    pub fn open(mut reader: R, max_entries: usize) -> Result<SeekArchive<R>, ZipError> {
        let tail = claimed_entries(&mut reader)?;
        let claimed = tail.claimed;
        if claimed > max_entries as u64 {
            return Err(ZipError::Limit {
                what: format!("the archive claims {claimed} entries, the limit is {max_entries}"),
            });
        }
        // The archive starts at offset 0. With a found offset, the zip crate would search the
        // file for a ZIP64 end record anywhere before its locator, and that record's claim
        // could not be checked first. So bytes in front of the archive (a self-extracting
        // program) make it fail to open.
        let config = Config {
            archive_offset: ArchiveOffset::Known(0),
        };
        let mut zip = ZipArchive::with_config(config, reader).map_err(|e| tail.open_error(e))?;
        if zip.len() > max_entries {
            return Err(ZipError::Limit {
                what: format!("{} entries, the limit is {max_entries}", zip.len()),
            });
        }
        // Also refuses the whole archive for a NUL byte in a name. Checking only the other entries
        // would drop the search for files the directory does not list, so it stays that way.
        zip.validate_header_consistency()
            .map_err(|e| ZipError::Damaged(e.to_string()))?;
        let mut entries: Vec<EntryInfo> = Vec::with_capacity(zip.len());
        let mut paths: HashMap<String, usize> = HashMap::with_capacity(zip.len());
        for index in 0..zip.len() {
            let entry = zip
                .by_index_data(index)
                .map_err(|e| ZipError::Damaged(format!("entry {index}: {e}")))?;
            let raw = entry.name_raw();
            // General purpose bit 11: the name is UTF-8.
            let utf8_flag = entry.flags().as_u16() & 0x0800 != 0;
            let name_cp437 = !utf8_flag && std::str::from_utf8(raw).is_err();
            let (name, parts) = match (std::str::from_utf8(raw), utf8_flag, entry.name()) {
                // Valid UTF-8 is taken as UTF-8, with or without the flag, as the zip crate
                // and Unix zippers do. An Info-ZIP Unicode path field (0x7075) with a matching
                // CRC has already replaced the raw name here.
                (Ok(name), _, _) => (name.to_string(), parts_of(name)),
                (Err(_), true, _) => (
                    String::from_utf8_lossy(raw).into_owned(),
                    Err("is not valid UTF-8"),
                ),
                // Without bit 11 the name is in code page 437, the encoding the ZIP
                // specification defines (APPNOTE appendix D.2). Every byte has a character
                // there, so two different names stay two names.
                (Err(_), false, Ok(name)) => (name.to_string(), parts_of(&name)),
                (Err(_), false, Err(_)) => (
                    String::from_utf8_lossy(raw).into_owned(),
                    Err("could not be read as code page 437"),
                ),
            };
            let mode = entry.unix_mode();
            // The file type bits of a Unix mode: 0o040000 is a directory, 0o120000 a link.
            let file_type = mode.map(|m| m & 0o170_000);
            let info = EntryInfo {
                is_dir: entry.is_dir() || file_type == Some(0o040_000),
                is_symlink: file_type == Some(0o120_000),
                encrypted: entry.encrypted(),
                size: entry.size(),
                compressed: entry.compressed_size(),
                crc32: entry.crc32(),
                name,
                parts,
                name_cp437,
            };
            // Only safe names can be unpacked, so only they can stand for one path twice. A
            // file and a directory with the same parts are one path too: `a` and `a/` cannot
            // both be unpacked.
            if let Ok(parts) = &info.parts {
                let path = parts.join("/");
                if let Some(&first) = paths.get(&path) {
                    return Err(ZipError::Damaged(format!(
                        "{} and {} have the same name (path {})",
                        entry_label(first, &entries[first]),
                        entry_label(entries.len(), &info),
                        path.escape_debug()
                    )));
                }
                paths.insert(path, entries.len());
            }
            entries.push(info);
        }
        file_used_as_folder(&entries)?;
        Ok(SeekArchive {
            zip,
            entries,
            unpacked: 0,
        })
    }

    /// Facts about every entry, in archive order (directories included).
    pub fn entries(&self) -> &[EntryInfo] {
        &self.entries
    }

    /// Bytes written by every [`SeekArchive::copy_to`] call so far, also by calls that
    /// stopped at a limit or an error. The same entry copied twice counts twice.
    pub fn unpacked(&self) -> u64 {
        self.unpacked
    }

    /// Unpacks entry `index` into `out` and returns the bytes written. A limit stops the copy
    /// after exactly the allowed bytes; what was written so far stays in `out` and counts in
    /// [`SeekArchive::unpacked`]. An encrypted entry is refused before any byte is read.
    pub fn copy_to(
        &mut self,
        index: usize,
        out: &mut dyn Write,
        caps: Caps,
    ) -> Result<u64, ZipError> {
        let Some(info) = self.entries.get(index) else {
            return Err(ZipError::Missing(format!("number {index}")));
        };
        let name = info.name.clone();
        if info.encrypted {
            return Err(ZipError::Encrypted(name));
        }
        let mut file = self
            .zip
            .by_index(index)
            .map_err(|e| entry_error(&name, e))?;
        if file.encrypted() {
            return Err(ZipError::Encrypted(name));
        }
        let caps = three_caps(
            caps.max_entry_bytes,
            file.compressed_size(),
            caps.max_ratio,
            caps.remaining_total,
        );
        let (count, failure) =
            copy_capped(&mut file, &name, caps, &mut |chunk| out.write_all(chunk));
        self.unpacked = self.unpacked.saturating_add(count);
        match failure {
            Some(err) => Err(err),
            None => Ok(count),
        }
    }
}

/// What [`listable_members`] says of one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed<'a> {
    /// The entry may be unpacked (a directory is listed as a member too; its
    /// [`EntryInfo::is_dir`] tells it apart). [`EntryInfo::name_cp437`] says whether its name
    /// was read as code page 437, which the caller shows with the name.
    Member(&'a EntryInfo),
    /// The entry is not unpacked: `name` as the archive gives it, `why` in words.
    Refused { name: String, why: String },
}

/// The rules for which entries of a [`SeekArchive`] may be unpacked, one [`Listed`] per entry
/// of `entries`, in their order (so a caller zips the result with the entry indexes).
///
/// Refused, in this order: a name that is not safe as a path ([`EntryInfo::parts`]), a
/// symbolic link, an encrypted entry, an entry that declares more than
/// `caps.max_entry_bytes`, or one that declares more than what is left of
/// `caps.remaining_total` after the members before it. A directory with a safe name is a
/// member and spends nothing. The total is spent in archive order by the members only (a
/// refused entry spends nothing), and once an entry passes it every later entry is refused
/// too, so the same archive is cut at the same place on every run. `caps.max_ratio` is not
/// judged here: a declared size says nothing about the ratio the bytes really unpack to,
/// which [`SeekArchive::copy_to`] holds, as it holds each entry to the bytes really unpacked.
/// A refused entry whose name was read as code page 437 says so. `u64::MAX` in
/// `caps.remaining_total` means no total, so declared sizes that add up past it refuse
/// nothing.
pub fn listable_members<'a>(entries: &'a [EntryInfo], caps: &Caps) -> Vec<Listed<'a>> {
    let mut left = caps.remaining_total;
    let mut over = false;
    entries
        .iter()
        .map(|e| {
            let why = if let Err(why) = &e.parts {
                Some(format!("its name {why}"))
            } else if e.is_dir {
                // A folder holds no bytes to unpack: listed, spends nothing.
                None
            } else if e.is_symlink {
                Some("it is a symbolic link, not followed".to_string())
            } else if e.encrypted {
                Some("it is encrypted".to_string())
            } else if e.size > caps.max_entry_bytes {
                Some(format!(
                    "it declares {} bytes, more than the {} bytes allowed for one member",
                    e.size, caps.max_entry_bytes
                ))
            } else if caps.remaining_total != u64::MAX && (over || e.size > left) {
                over = true;
                Some(format!(
                    "with it the members declare more than the {} bytes allowed in all",
                    caps.remaining_total
                ))
            } else {
                left = left.saturating_sub(e.size);
                None
            };
            match why {
                None => Listed::Member(e),
                Some(why) => {
                    let why = if e.name_cp437 {
                        format!("{why} (name read as CP437)")
                    } else {
                        why
                    };
                    Listed::Refused {
                        name: e.name.clone(),
                        why,
                    }
                }
            }
        })
        .collect()
}

/// Fails when a file entry's path is also a folder of another entry (`a` and `a/b`): the
/// archive unpacks two ways then. The safe paths are sorted, so every path below `P/` follows
/// the lower bound of `P/` directly; the work is a sort and one search per file.
fn file_used_as_folder(entries: &[EntryInfo]) -> Result<(), ZipError> {
    let mut paths: Vec<(String, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.parts.as_ref().ok().map(|p| (p.join("/"), i)))
        .collect();
    paths.sort_unstable();
    for (path, file) in &paths {
        if entries[*file].is_dir {
            continue;
        }
        let folder = format!("{path}/");
        let at = paths.partition_point(|(p, _)| p.as_str() < folder.as_str());
        if let Some((_, below)) = paths.get(at).filter(|(p, _)| p.starts_with(&folder)) {
            return Err(ZipError::Damaged(format!(
                "{} and {} use path {} as a file and a folder",
                entry_label(*file, &entries[*file]),
                entry_label(*below, &entries[*below]),
                path.escape_debug()
            )));
        }
    }
    Ok(())
}

/// An entry as a reason names it: its number in archive order and its name, and how the name
/// was read when that was CP437, so two entries whose names look the same stay apart.
fn entry_label(index: usize, info: &EntryInfo) -> String {
    let cp437 = if info.name_cp437 {
        " (name read as CP437)"
    } else {
        ""
    };
    format!("entry {index} {}{cp437}", info.name.escape_debug())
}

/// The path parts of a safe name, or why it is not safe.
fn parts_of(name: &str) -> Result<Vec<String>, &'static str> {
    if let Some(why) = unsafe_name(name) {
        return Err(why);
    }
    let parts: Vec<String> = name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
        .collect();
    if parts.is_empty() {
        return Err("has no name");
    }
    Ok(parts)
}

/// The largest entry count claimed by an end of central directory record near the end of
/// the archive that the zip crate may take, ZIP64 records included. The zip crate tries one
/// record after another, from the end, and reads the directory of each it takes, so every
/// such record is a claim, not only the last one.
///
/// With the archive at offset 0 (see [`SeekArchive::open`]), the zip crate takes a 32-bit
/// record only when a central header starts exactly at its directory offset, and a ZIP64
/// record only where its locator points. A record inside a stored inner archive normally
/// fails the first test, so its claim does not count. Reads at most [`END_RECORD_WINDOW`]
/// bytes, and for each record a central header signature, a locator and one ZIP64 record.
fn claimed_entries<R: Read + Seek>(reader: &mut R) -> Result<Tail, ZipError> {
    const END: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const CENTRAL: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
    let len = reader.seek(SeekFrom::End(0)).map_err(end_error)?;
    let start = len.saturating_sub(END_RECORD_WINDOW);
    let mut tail = Vec::new();
    reader.seek(SeekFrom::Start(start)).map_err(end_error)?;
    reader
        .by_ref()
        .take(len - start)
        .read_to_end(&mut tail)
        .map_err(end_error)?;
    let u16_at = |at: usize| u16::from_le_bytes([tail[at], tail[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([tail[at], tail[at + 1], tail[at + 2], tail[at + 3]]);
    let mut claimed = 0u64;
    let mut last = None;
    for at in 0..tail.len().saturating_sub(21) {
        if tail[at..at + 4] != END {
            continue;
        }
        let end_at = start + at as u64;
        // A record whose comment runs past the end of the file is no record to a reader.
        if end_at + 22 + u64::from(u16_at(at + 20)) > len {
            continue;
        }
        let (on_disk, total) = (u16_at(at + 8), u16_at(at + 10));
        let (cd_size, cd_offset) = (u32_at(at + 12), u32_at(at + 16));
        let may_be_zip64 = on_disk == u16::MAX
            || total == u16::MAX
            || cd_size == u32::MAX
            || cd_offset == u32::MAX;
        if may_be_zip64 && let Some(claim) = claimed_by_zip64(reader, end_at)? {
            claimed = claimed.max(claim);
            last = Some(EndFacts {
                cd_end: None,
                prefixed: false,
            });
            continue;
        }
        // Without a ZIP64 record, 0xFFFF is a count like any other.
        let cd_offset = u64::from(cd_offset);
        // A directory that ends right at the end record but starts later than the record
        // says has bytes in front of the archive.
        let mut signature = [0u8; 4];
        let prefixed = match end_at.checked_sub(u64::from(cd_size)) {
            Some(cd_at) if cd_at > cd_offset => {
                read_at(reader, cd_at, &mut signature)? && signature == CENTRAL
            }
            _ => false,
        };
        last = Some(EndFacts {
            cd_end: Some(cd_offset + u64::from(cd_size)),
            prefixed,
        });
        if cd_offset + 4 <= end_at
            && read_at(reader, cd_offset, &mut signature)?
            && signature == CENTRAL
        {
            claimed = claimed.max(u64::from(on_disk.max(total)));
        }
    }
    reader.seek(SeekFrom::Start(0)).map_err(end_error)?;
    Ok(Tail { claimed, len, last })
}

/// What the end of an archive says, read before the zip crate opens it.
struct Tail {
    /// The largest entry count claimed by a record the zip crate may take.
    claimed: u64,
    /// The file length.
    len: u64,
    /// The end record nearest to the end of the file, or None when there is none.
    last: Option<EndFacts>,
}

/// Facts about one end of central directory record.
struct EndFacts {
    /// Where the directory of a 32-bit record ends by its own offset and size; None for a
    /// ZIP64 record.
    cd_end: Option<u64>,
    /// Whether the directory sits where it would with bytes in front of the archive.
    prefixed: bool,
}

impl Tail {
    /// Names why the zip crate could not open the archive, in the words of what the end
    /// records show, before the crate's own message.
    fn open_error(&self, err: RawError) -> ZipError {
        let Some(last) = &self.last else {
            return ZipError::NotZip;
        };
        if last.prefixed {
            return ZipError::Damaged(
                "has data before the archive (for example a self-extracting program); \
                 only archives that start at the first byte are read"
                    .to_string(),
            );
        }
        if last.cd_end.is_some_and(|end| end > self.len) {
            return ZipError::Damaged("its directory points past the end of the file".to_string());
        }
        match open_error(err) {
            // There is an end record, so the bytes are a ZIP, a broken one.
            ZipError::NotZip => ZipError::Damaged("its end record cannot be used".to_string()),
            other => other,
        }
    }
}

/// The largest entry count the ZIP64 record claims that the locator in front of the end
/// record at `end_at` points to, or None when there is no locator or no record there.
fn claimed_by_zip64<R: Read + Seek>(reader: &mut R, end_at: u64) -> Result<Option<u64>, ZipError> {
    const LOCATOR: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    const END64: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
    let Some(locator_at) = end_at.checked_sub(20) else {
        return Ok(None);
    };
    let mut locator = [0u8; 20];
    if !read_at(reader, locator_at, &mut locator)? || locator[..4] != LOCATOR {
        return Ok(None);
    }
    let u64_in = |b: &[u8], at: usize| {
        let mut word = [0u8; 8];
        word.copy_from_slice(&b[at..at + 8]);
        u64::from_le_bytes(word)
    };
    let record_at = u64_in(&locator, 8);
    let mut record = [0u8; 56];
    // Any record at the pointer counts, also one that a reader would then find too long or
    // too short for the space before the locator: counting more claims is the safe side.
    if record_at < locator_at && read_at(reader, record_at, &mut record)? && record[..4] == END64 {
        return Ok(Some(u64_in(&record, 24).max(u64_in(&record, 32))));
    }
    Ok(None)
}

fn end_error(e: io::Error) -> ZipError {
    ZipError::Damaged(format!("reading the end record: {e}"))
}

/// Reads `buf.len()` bytes at `at`; false when the file ends before.
fn read_at<R: Read + Seek>(reader: &mut R, at: u64, buf: &mut [u8]) -> Result<bool, ZipError> {
    reader.seek(SeekFrom::Start(at)).map_err(end_error)?;
    match reader.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(end_error(e)),
    }
}

fn open_error(err: RawError) -> ZipError {
    match err {
        RawError::InvalidArchive(msg)
            if msg.contains("EOCD") || msg.contains("central directory end") =>
        {
            ZipError::NotZip
        }
        RawError::InvalidArchive(msg) => ZipError::Damaged(msg.into_owned()),
        RawError::UnsupportedArchive(msg) => ZipError::Damaged(msg.to_string()),
        RawError::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof => ZipError::NotZip,
        other => ZipError::Damaged(other.to_string()),
    }
}

fn entry_error(name: &str, err: RawError) -> ZipError {
    match err {
        RawError::UnsupportedArchive(msg) if msg.to_ascii_lowercase().contains("password") => {
            ZipError::Encrypted(name.to_string())
        }
        RawError::InvalidPassword => ZipError::Encrypted(name.to_string()),
        other => ZipError::Damaged(format!("entry {name}: {other}")),
    }
}

/// The path an entry name stands for, as an unpacker sees it: `\` is a separator as in
/// `unsafe_name`, and empty and `.` parts are left out. Letter case is kept, because ZIP names
/// differ by case.
fn path_of(name: &str) -> String {
    let mut path = name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/");
    // A directory entry keeps its trailing separator, so `a/` and the file `a` stay apart.
    if name.ends_with(['/', '\\']) {
        path.push('/');
    }
    path
}

/// Why a name is not safe to use, or None.
fn unsafe_name(name: &str) -> Option<&'static str> {
    if name.contains('\0') {
        return Some("contains a NUL byte");
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Some("is an absolute path");
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some("is an absolute path");
    }
    if name.split(['/', '\\']).any(|part| part == "..") {
        return Some("climbs out with ..");
    }
    None
}
