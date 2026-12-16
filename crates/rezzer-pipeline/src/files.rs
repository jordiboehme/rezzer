// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a run with an output directory writes, and the names it writes under (decision 8).
//!
//! For a source named `<name>`:
//! - `<dir>/<main name>.md`, the main document (or the whole document when it fits);
//! - `<dir>/<main name>.json` with the model JSON;
//! - `<dir>/<stem>.parts/` with the parts of a split document;
//! - `<dir>/<stem>.assets/` with the pictures.
//!
//! The suffixes keep both folders off the source's own name, so a source can be written into
//! its own folder (`notes.txt` next to `notes.txt.md`, `notes.txt.parts/` and
//! `notes.txt.assets/`).
//!
//! Every name comes from the last path component of the source name in Unicode NFC,
//! so a name that macOS gives in NFD gets the same files and links as its NFC form.
//! The name hash is the first 8 hex of the SHA-256 of that NFC name, not of the content, so
//! an edited file keeps its addresses. No name starts with `.`: Crystalline
//! skips hidden files.
//!
//! On Windows the main name and the folder stem are made legal there ([`legal_name`], Jordi,
//! 2026-10-27): each of `: < > " | ? *` and the control characters, each trailing dot or
//! space, and a device name before the first `.` (`CON`, `PRN`, `AUX`, `NUL`, `COM0` to
//! `COM9`, `LPT0` to `LPT9`, any case) become `_`, and a changed name gets the name hash of
//! the original name, so `a:b.txt` and `a?b.txt` never share a file. On Unix and macOS the
//! names stay as they are. The frontmatter's `resource` keeps the original name either way.
//!
//! Every file is written atomically (a temporary file, then a rename; see `folder.rs`), and a
//! file Rezzer replaces whose content is the same stays untouched: for a Markdown file the
//! `generated:` line of the frontmatter is ignored in that comparison, so a second identical
//! run keeps the old `generated.at` and the old modification time (Q6).
//!
//! Rezzer replaces a Markdown file or JSON only when it wrote it for the same source:
//! its frontmatter has `generated: { by: rezzer/` (a part also its `part:` key), or
//! the JSON starts with `model_version`; and it names the same source. The same source is the
//! same `resource`, the same canonical path (symlinks, `..` and letter case resolved by
//! `fs::canonicalize`), or the same `source_sha256` (a moved folder, unchanged content). A
//! main document, JSON or part path held by anything else, a file of the user's or the
//! output of another source with other content (`a/report.pdf` and `b/report.pdf`, or
//! `Note.md` and `note.md` on a file system that ignores case), fails the run before a file
//! of it is written. The message names the file and, for another
//! source, both sources.
//!
//! Files an earlier run left that this run does not write are removed, but only files
//! Rezzer names itself: in the assets folder regular files
//! named as Rezzer names pictures and attachments ([`is_asset_name`]), in the parts folder
//! Markdown parts that Rezzer wrote for this source ([`holder`]). A file a user put there
//! stays. An empty parts folder is removed, also one Rezzer did not make. Symlinks and
//! folders inside are never followed or removed.
//!
//! Each Markdown and JSON path is looked at again right before its write, and a path that
//! was free is created exclusively without removing anything: a file that appears after the
//! check (a parallel run, a file of the user's) fails the write and stays.
//!
//! On Unix every write, read and removal under the output folder goes through a handle of
//! the folder opened once, without following a symlink ([`Folder`]): the output folder is
//! opened once per run, and each write, decision and removal in the parts or assets folder
//! goes through one handle of that folder. Someone who can write to the output folder and
//! swaps the parts or assets folder for a symlink or another folder after it was opened
//! redirects nothing: the run writes into the folder it opened, and the cleanup removes only
//! there. The output folder itself may be a symlink the user chose. Known Windows limit: on
//! other systems each call still opens its path by name, so such a swap between the check
//! and a call can redirect it there.
//!
//! The assets folder is found by its name only, not by its source, so a name that looks
//! like a hashed stem (it ends in `-` and 8 hex digits, in any case) gets its own name hash
//! too ([`folder_stem`]): `a_b.pdf-<hash>` next to `a b.pdf` gets `a_b.pdf-<hash>-<hash>`,
//! and neither run removes the other one's pictures as stale, also with the hash in upper
//! case on a file system that ignores case. Two sources still share a folder when their
//! names give the same 32-bit name hash, which takes a collision made on purpose, as for
//! every hashed name. That is accepted.
//!
//! Order: the pictures are planned while the document is read, because the Markdown links
//! name them. After the render the part paths are checked, so a run that fails there has
//! written and removed nothing. Then the pictures, the parts, the main document and the
//! JSON are written; the stale parts and the stale pictures go last. A write error on the
//! way leaves the new files written so far and keeps every old file, so the old links of an
//! earlier run still resolve; the next run that works cleans up. A failed read removes no
//! old picture. When a picture cannot be written, the Markdown is rendered again; should
//! the new render name a part path that the check then refuses, the run fails with the
//! pictures already written: only pictures of the same name were replaced, nothing is lost.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;

use rezzer_model::{Asset, Blob, Document, Loss, LossReason, Severity};
use rezzer_render::MAIN_NAME_MAX;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::WrittenFile;
use crate::config::{CacheOs, one_line};
use crate::folder::{EntryKind, Folder, WriteMode, Written};
use crate::names::legal_name;

/// The longest bundle name, in bytes.
const BUNDLE_NAME_MAX: usize = 120;

/// `-` and 8 hex.
const HASH_LEN: usize = 9;

/// The last path component of `source_name` (split at `/` and a backslash) in NFC.
fn last_component(source_name: &str) -> String {
    source_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .nfc()
        .collect()
}

/// The first 8 hex of the SHA-256 of `name`.
fn name_hash(name: &str) -> String {
    rezzer_model::text::hex(&Sha256::digest(name.as_bytes())[..4])
}

/// `<leaf>-<first 8 hex of the SHA-256 of the NFC form of `original`>`: the hash [`main_name`]
/// adds. `original` is normalised to NFC here, so one name spelled in NFD (macOS) and in NFC
/// (Linux) gets the same hash.
pub fn with_name_hash(leaf: &str, original: &str) -> String {
    let nfc: String = original.nfc().collect();
    format!("{leaf}-{}", name_hash(&nfc))
}

/// `<leaf>-<first 8 hex of the SHA-256 of the raw bytes of `original`>`, with no NFC, for a
/// name that is not UTF-8.
pub fn with_name_hash_bytes(leaf: &str, original: &[u8]) -> String {
    format!(
        "{leaf}-{}",
        rezzer_model::text::hex(&Sha256::digest(original)[..4])
    )
}

/// Whether `name` ends in `.md`, `.json`, `.assets` or `.parts` in any ASCII case: a name a
/// bundle file or folder could take, so [`folder_stem`] adds the name hash.
pub fn has_bundle_suffix(name: &str) -> bool {
    [".md", ".json", ".assets", ".parts"]
        .iter()
        .any(|suffix| ends_with_ignore_case(name, suffix))
}

/// The directory name stem for the assets of `source_name`: the last path component (split at
/// `/` and a backslash), every char outside `[A-Za-z0-9._-]` replaced by `_`, a leading `.`
/// replaced by `_`, `file` when empty, at most 120 bytes. It never holds a separator, so the bundle
/// stays inside the output directory.
pub fn bundle_name(source_name: &str) -> String {
    let last = source_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(BUNDLE_NAME_MAX)
        .collect();
    if name.starts_with('.') {
        name.replace_range(..1, "_");
    }
    if name.is_empty() {
        name.push_str("file");
    }
    name
}

/// Whether `name` ends in `suffix`, ignoring ASCII case.
fn ends_with_ignore_case(name: &str, suffix: &str) -> bool {
    name.len() >= suffix.len()
        && name.is_char_boundary(name.len() - suffix.len())
        && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Whether `name` looks like a hashed stem: it ends in `-` and 8 ASCII hex digits, in any
/// case.
fn looks_hashed(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= HASH_LEN
        && bytes[bytes.len() - HASH_LEN] == b'-'
        && bytes[bytes.len() - HASH_LEN + 1..]
            .iter()
            .all(u8::is_ascii_hexdigit)
}

/// The stem of the parts folder `<stem>.parts/` and the assets folder `<stem>.assets/` of
/// `source_name` (decision 8): [`bundle_name`] of the NFC name, plus `-<name hash>` when
/// `bundle_name` changed the name (also a leading `.`), when the name ends in `.md`,
/// `.json`, `.assets` or `.parts` (any case), or when it looks like a hashed stem (ends in
/// `-` and 8 hex digits, any case), or, on Windows, when the stem had to be made legal there
/// (a trailing dot or a device name such as `con` became `_`). So `a b.pdf` and `a_b.pdf`
/// never share a folder, nor `a b.pdf` and a source named after its stem `a_b.pdf-<hash>`,
/// and the folders of one source never land on a file or folder of another (`x` and
/// `x.assets`, `x` and `x.parts`, `a` with its JSON and `a.json`).
pub fn folder_stem(source_name: &str) -> String {
    folder_stem_on(source_name, CacheOs::current())
}

/// [`folder_stem`] as written on `os`: on Windows the stem is made legal there first
/// ([`legal_name`]), and a stem that changed gets the name hash too.
pub(crate) fn folder_stem_on(source_name: &str, os: CacheOs) -> String {
    let name = last_component(source_name);
    let stem = legal_name(&bundle_name(&name), os).into_owned();
    let clash = has_bundle_suffix(&name);
    if stem != name || clash || looks_hashed(&name) {
        format!("{stem}-{}", name_hash(&name))
    } else {
        stem
    }
}

/// The parts folder for a [`folder_stem`]: `<stem>.parts`.
pub fn parts_folder(stem: &str) -> String {
    format!("{stem}.parts")
}

/// Whether Crystalline would read `name` as one of its reserved names: `index` or `log`
/// before the first `.`, in any case.
fn reserved(name: &str) -> bool {
    let first = name.split('.').next().unwrap_or_default();
    first.eq_ignore_ascii_case("index") || first.eq_ignore_ascii_case("log")
}

/// The name of the main document without `.md` (decision 8): the last path component of
/// `source_name` in NFC, so `budget.xlsx` gives `budget.xlsx.md`. `.`, `..` or an empty name
/// become `file`. `-<name hash>` is added once when the name holds no ASCII letter or digit,
/// when it is `index` or `log` before the first `.` (any case), when a control character or
/// a leading `.` was replaced by `_` (so Crystalline does not skip it as hidden), when the
/// name was cut, or, on Windows, when it had to be made legal there (a character Windows
/// refuses, a trailing dot or space, or a device name such as `CON` became `_`).
///
/// A name is cut to [`MAIN_NAME_MAX`] bytes with the hash, and to the char count of the
/// source's last component (at least 4), so it never holds more than that count plus 9
/// chars: the bound the splitter counts with.
pub fn main_name(source_name: &str) -> String {
    main_name_on(source_name, CacheOs::current())
}

/// [`main_name`] as written on `os`: on Windows the name is made legal there
/// ([`legal_name`]), and a name that changed gets the name hash.
pub(crate) fn main_name_on(source_name: &str, os: CacheOs) -> String {
    let given = source_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let nfc = last_component(source_name);
    let mut hashed = false;
    let mut name: String = nfc
        .chars()
        .map(|c| {
            if c.is_control() {
                hashed = true;
                '_'
            } else {
                c
            }
        })
        .collect();
    if matches!(name.as_str(), "" | "." | "..") {
        name = "file".to_string();
    }
    if name.starts_with('.') {
        name.replace_range(..1, "_");
        hashed = true;
    }
    if let Cow::Owned(legal) = legal_name(&name, os) {
        name = legal;
        hashed = true;
    }
    if !name.bytes().any(|b| b.is_ascii_alphanumeric()) || reserved(&name) {
        hashed = true;
    }
    let max_chars = given.chars().count().max(4);
    let max_bytes = if hashed {
        MAIN_NAME_MAX - HASH_LEN
    } else {
        MAIN_NAME_MAX
    };
    if name.chars().count() > max_chars || name.len() > max_bytes {
        let max_bytes = MAIN_NAME_MAX - HASH_LEN;
        let mut end = 0;
        for (count, (i, c)) in name.char_indices().enumerate() {
            if count == max_chars || i + c.len_utf8() > max_bytes {
                break;
            }
            end = i + c.len_utf8();
        }
        name.truncate(end);
        hashed = true;
    }
    if hashed {
        name.push('-');
        name.push_str(&name_hash(&nfc));
    }
    name
}

/// Whether `id` is safe as a file name stem: `^[a-z0-9-]{1,64}$`.
fn safe_asset_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The media types whose files Rezzer writes under their own extension, each
/// one Crystalline 0.29.1 copies on import (its `attachment_mime` list). Any other picture
/// or attachment is written as [`OTHER_EXTENSION`].
const ASSET_TYPES: [(&str, &str); 13] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("application/pdf", "pdf"),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "docx",
    ),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xlsx",
    ),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "pptx",
    ),
    ("application/vnd.oasis.opendocument.text", "odt"),
    ("application/vnd.oasis.opendocument.spreadsheet", "ods"),
    ("application/vnd.oasis.opendocument.presentation", "odp"),
    ("application/json", "json"),
    ("text/plain", "txt"),
];

/// The media types a reader confirmed by the bytes that Rezzer writes under their own
/// extension, though Crystalline 0.29.1 does not import them: an agent picks a picture, audio
/// or video tool by the extension, and `.txt` for an SVG or `.bin` for a video says nothing.
/// The type counts only when [`rezzer_detect::confirms_media_type`] finds its signature.
const SIGNED_TYPES: [(&str, &str); 17] = [
    ("image/svg+xml", "svg"),
    ("image/avif", "avif"),
    ("image/jxl", "jxl"),
    ("image/bmp", "bmp"),
    ("image/x-icon", "ico"),
    ("text/vtt", "vtt"),
    ("video/mp4", "mp4"),
    ("audio/mp4", "m4a"),
    ("video/quicktime", "mov"),
    ("video/webm", "webm"),
    ("audio/webm", "webm"),
    ("video/ogg", "ogg"),
    ("audio/ogg", "ogg"),
    ("audio/flac", "flac"),
    ("audio/wav", "wav"),
    ("audio/mpeg", "mp3"),
    ("audio/aac", "aac"),
];

/// The extension of a picture or attachment whose type its bytes do not confirm. The renderer
/// names such a file in code and never links it (no Crystalline import takes it).
const OTHER_EXTENSION: &str = rezzer_model::UNTYPED_ASSET_EXTENSION;

/// Whether `name` is a name Rezzer gives a picture or attachment: an id of a
/// shape the readers make, `page-<n>`, `page-<n>-pic-<m>`, `page-<n>-code-<m>`,
/// `attachment-<n>`, or the HTML reader's `pic<n>` and `media<n>`, then `.` and an extension
/// [`asset_extension`] gives. Only such files are removed as stale, so a user's `logo.png` in
/// the folder stays.
fn is_asset_name(name: &str) -> bool {
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let own_id = |id: &str| {
        if let Some(n) = id
            .strip_prefix("attachment-")
            .or_else(|| id.strip_prefix("pic"))
            .or_else(|| id.strip_prefix("media"))
        {
            return number(n);
        }
        let Some(rest) = id.strip_prefix("page-") else {
            return false;
        };
        match rest.split_once('-') {
            None => number(rest),
            Some((n, inner)) => {
                number(n)
                    && ["pic-", "code-"]
                        .iter()
                        .any(|p| inner.strip_prefix(p).is_some_and(number))
            }
        }
    };
    name.rsplit_once('.').is_some_and(|(id, ext)| {
        own_id(id)
            && (ext == OTHER_EXTENSION
                || ASSET_TYPES
                    .iter()
                    .chain(&SIGNED_TYPES)
                    .any(|(_, e)| *e == ext))
    })
}

/// The extension of a picture or attachment, from what its bytes confirm:
/// a PNG attachment named `image.png` gets `png`, a file named `x.png` with other bytes
/// gets `bin`. Neither the name nor a type alone counts: `mime`, the asset's type, gives the
/// extension of [`SIGNED_TYPES`] only when the bytes carry its signature and confirm no
/// other picture or file type (they are text, as SVG and WebVTT are, or unknown).
/// [`plan_assets`] names files by [`confirmed_asset_type`]; this is its extension alone, for
/// the tests.
#[cfg(test)]
fn asset_extension(bytes: &[u8], mime: &str) -> &'static str {
    confirmed_asset_type(bytes, mime).map_or(OTHER_EXTENSION, |(_, ext)| ext)
}

/// The media type and extension the bytes confirm, `None` for bytes of no type Rezzer can
/// tell: a type of [`ASSET_TYPES`] the bytes show, else `mime` with its extension of
/// [`SIGNED_TYPES`] when the bytes carry its signature and confirm no other type.
fn confirmed_asset_type(bytes: &[u8], mime: &str) -> Option<(&'static str, &'static str)> {
    let confirmed = rezzer_detect::confirmed_media_type(bytes);
    let own = || {
        SIGNED_TYPES
            .iter()
            .find(|(m, _)| *m == mime)
            .filter(|_| rezzer_detect::confirms_media_type(mime, bytes))
            .copied()
    };
    match confirmed {
        None | Some("text/plain") => own(),
        _ => None,
    }
    .or_else(|| {
        confirmed
            .and_then(|c| ASSET_TYPES.iter().find(|(m, _)| *m == c))
            .copied()
    })
}

/// The names writers give JPEG besides `image/jpeg`: `image/jpg` (no registered type, but
/// common in mail) and `image/pjpeg` (progressive JPEG, from old Internet Explorer). A picture
/// declared so whose bytes are a JPEG is what it says.
const JPEG_ALIASES: [&str; 2] = ["image/jpg", "image/pjpeg"];

/// The declared type `declared` (lowercase, as a reader gives it) said in the canonical name
/// [`ASSET_TYPES`] uses.
fn canonical_type(declared: &str) -> &str {
    if JPEG_ALIASES.contains(&declared) {
        "image/jpeg"
    } else {
        declared
    }
}

/// What the written file of `asset` says against its declared type, after
/// [`plan_assets`] named the file after the type its bytes confirm (`confirmed`): an Info loss
/// when the bytes show no type Rezzer can tell (the file is `.bin`, named and not linked),
/// when they confirm a type no import takes (an SVG keeps `.svg`, named and not linked), or
/// when a picture's bytes are another type than declared (the asset takes the type of its
/// bytes, so the renderer shows it as a picture only when it is one). A file of a document
/// (`attachment-<n>`) brings the type its document declares, which is often a loose one
/// (`application/octet-stream`, a PDF's `text/csv`): only a picture's type is checked.
fn type_loss(
    asset: &mut Asset,
    confirmed: Option<(&'static str, &'static str)>,
    file: &str,
) -> Option<Loss> {
    let what = if asset.id.starts_with("attachment-") {
        "the file"
    } else {
        "the picture"
    };
    let declared = one_line(&asset.mime);
    let loss = |what: String, why| Loss {
        location: format!("asset {}", one_line(&asset.id)),
        what,
        why,
        severity: Severity::Info,
    };
    match confirmed {
        None => Some(loss(
            format!(
                "{what} is declared {declared}, but its bytes show no type Rezzer can tell: it \
                 is written as {file} and not linked, since an import into Crystalline takes \
                 no file of an unknown type"
            ),
            LossReason::Unsupported,
        )),
        // A type the bytes confirm that is off the import list (SVG, audio, video, captions):
        // the file keeps its own extension, but the renderer does not link it.
        Some((mime, ext)) if !rezzer_model::IMPORTED_ASSET_EXTENSIONS.contains(&ext) => Some(loss(
            format!(
                "{what} is written as {file} and not linked, since an import into Crystalline \
                 takes no {mime} file"
            ),
            LossReason::Unsupported,
        )),
        Some((mime, _))
            if asset.mime.starts_with("image/") && canonical_type(&asset.mime) != mime =>
        {
            let loss = loss(
                format!(
                    "{what} is declared {declared}, but its bytes are {mime}: it is written and \
                     typed as {mime}"
                ),
                LossReason::Damaged,
            );
            asset.mime = mime.to_string();
            Some(loss)
        }
        Some(_) => None,
    }
}

/// A picture to write: its file name in `<stem>.assets/` and its bytes.
pub(crate) struct Planned {
    asset: usize,
    file: String,
    bytes: Vec<u8>,
}

/// Plans the pictures of a run without writing them: each blob of a known asset with a safe
/// id gets the path `<stem>.assets/<asset id>.<ext>` (relative to the output directory),
/// so the Markdown can link it. A bad asset id is a loss and keeps no path; a blob without
/// an asset is dropped. [`write_assets`] writes them once the part paths are checked.
pub(crate) fn plan_assets(document: &mut Document, blobs: Vec<Blob>, stem: &str) -> Vec<Planned> {
    let folder = format!("{stem}.assets");
    let mut planned = Vec::new();
    for blob in blobs {
        let Some(index) = document.assets.iter().position(|a| a.id == blob.asset) else {
            continue;
        };
        let asset = &mut document.assets[index];
        if !safe_asset_id(&asset.id) {
            let location = format!("asset {}", one_line(&asset.id));
            document.losses.push(Loss {
                location,
                what: "the picture was not written: its id is not a safe file name".into(),
                why: LossReason::Internal,
                severity: Severity::Warning,
            });
            continue;
        }
        let confirmed = confirmed_asset_type(&blob.bytes, &asset.mime);
        let file = format!(
            "{}.{}",
            asset.id,
            confirmed.map_or(OTHER_EXTENSION, |(_, ext)| ext)
        );
        let path = format!("{folder}/{file}");
        if let Some(loss) = type_loss(asset, confirmed, &path) {
            document.losses.push(loss);
        }
        let asset = &mut document.assets[index];
        asset.path = Some(path);
        planned.push(Planned {
            asset: index,
            file,
            bytes: blob.bytes,
        });
    }
    planned
}

/// Writes the planned pictures to `<dir>/<stem>.assets/`, made when missing (a symlink or a
/// file there is refused). A picture that cannot be written loses its path and is a loss,
/// never a failed read. Returns the names written and the assets folder it opened, for
/// [`clean_assets`], whether a loss was added (the Markdown must then be rendered again) and
/// the first picture write that failed with an error of the operating system ([`from_os`]).
pub(crate) fn write_assets(
    document: &mut Document,
    planned: Vec<Planned>,
    dir: &Folder,
    stem: &str,
    tmp: Option<&Folder>,
    list: &mut Vec<WrittenFile>,
) -> (HashSet<OsString>, bool, Option<Folder>, Option<String>) {
    let mut written = HashSet::new();
    let mut lost = false;
    let mut os = None;
    if planned.is_empty() {
        return (written, lost, None, os);
    }
    let assets = dir.sub(&format!("{stem}.assets"), true);
    for p in planned {
        let result = match &assets {
            // Pictures are replaced by name.
            Ok(assets) => write_new(assets, &p.file, &p.bytes, true, tmp),
            // The error number stays, so a folder the system refuses to make is a write error.
            Err(e) => Err(e.raw_os_error().map_or_else(
                || std::io::Error::new(e.kind(), e.to_string()),
                std::io::Error::from_raw_os_error,
            )),
        };
        match result {
            Ok((how, hash, size)) => {
                record(list, format!("{stem}.assets/{}", p.file), (hash, size), how);
                written.insert(OsString::from(&p.file));
            }
            Err(e) => {
                if os.is_none() && from_os(&e) {
                    os = Some(format!(
                        "cannot write {}: {}",
                        dir.path()
                            .join(format!("{stem}.assets"))
                            .join(&p.file)
                            .display(),
                        one_line(&e.to_string())
                    ));
                }
                let asset = &mut document.assets[p.asset];
                asset.path = None;
                let location = format!("asset {}", one_line(&asset.id));
                document.losses.push(Loss {
                    location,
                    what: format!("the picture was not written: {}", one_line(&e.to_string())),
                    why: LossReason::Internal,
                    severity: Severity::Warning,
                });
                lost = true;
            }
        }
    }
    (written, lost, assets.ok(), os)
}

/// Why writing the files of a run stopped: the message, and whether the operating system
/// refused the write ([`from_os`]: a full disk, a folder without write permission), so the
/// same write may work later. A path held by another file, or a check of Rezzer's own, is not
/// such an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WriteFail {
    pub message: String,
    pub os: bool,
}

impl From<String> for WriteFail {
    fn from(message: String) -> WriteFail {
        WriteFail { message, os: false }
    }
}

/// Whether `e` came from the operating system (it carries an error number) rather than from
/// a check of Rezzer's own, such as a directory in the way of a file.
pub(crate) fn from_os(e: &std::io::Error) -> bool {
    e.raw_os_error().is_some()
}

/// Removes the pictures an earlier run left in `<dir>/<stem>.assets/` that this run did not
/// write ([`remove_stale`]), through `assets`, the folder [`write_assets`] opened. When the
/// run wrote no picture the folder is opened here; a missing one, or one that is not a plain
/// directory, is left as it is. Runs last, after every file of the run is written, so a run
/// that fails earlier leaves the old output whole.
pub(crate) fn clean_assets(
    dir: &Folder,
    assets: Option<&Folder>,
    stem: &str,
    written: &HashSet<OsString>,
) -> Result<(), WriteFail> {
    let folder = format!("{stem}.assets");
    let shown = |e: std::io::Error| WriteFail {
        message: format!(
            "files of an earlier run in {} were not all removed: {}",
            one_line(&folder),
            one_line(&e.to_string())
        ),
        os: from_os(&e),
    };
    let opened;
    let assets = match assets {
        Some(assets) => assets,
        None => match dir.sub(&folder, false) {
            Ok(found) => {
                opened = found;
                &opened
            }
            Err(e) if is_absent(&e) => return Ok(()),
            Err(e) => return Err(shown(e)),
        },
    };
    remove_stale(assets, written, Stale::Assets).map_err(shown)
}

/// Whether `e`, from [`Folder::sub`] without `create`, says there is no plain folder to clean:
/// it is missing, or a symlink or a file is there.
fn is_absent(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// What the files of one run are: the main document, its parts and the JSON.
pub(crate) struct Files<'a> {
    /// The source as the frontmatter's `resource` names it, unquoted: its path, else its
    /// name.
    pub source: &'a str,
    /// The source's SHA-256 in hex, as `source_sha256` holds it.
    pub sha256: &'a str,
    /// The main document's name without `.md` ([`main_name`]).
    pub main: &'a str,
    /// The parts folder ([`parts_folder`]).
    pub folder: &'a str,
    pub main_markdown: &'a str,
    /// `(<folder>/<file>.md, markdown)` in order ([`part_file`] cuts the file name).
    pub parts: Vec<(&'a str, &'a str)>,
    pub json: Option<&'a str>,
    /// Paths relative to the output folder that the caller knows Rezzer wrote at this place
    /// (a folder run's journal names them): one that holds Rezzer's output for another source
    /// is replaced, not refused, and an owned part the read no longer writes is removed. It is
    /// the same unit, whose source moved (a member of an archive that became a file of a folder
    /// of the same name), or the same mail read from another file.
    pub owned: &'a [String],
}

/// The file name of the part path `path` (`<folder>/<file>.md`): the one component the parts
/// folder handle takes.
fn part_file<'a>(files: &Files<'_>, path: &'a str) -> Result<&'a str, String> {
    path.strip_prefix(files.folder)
        .and_then(|rest| rest.strip_prefix('/'))
        .ok_or_else(|| {
            format!(
                "cannot write the parts: {} is not in {}",
                one_line(path),
                one_line(files.folder)
            )
        })
}

/// Writes the files of one run into `dir`: the parts into `<folder>/` (made when missing,
/// opened once), then the main document and the JSON. Parts of an earlier run that this one
/// does not write are removed, and the parts folder too when it is empty then. A symlink is
/// never written through. Before anything is written, every path is checked
/// ([`check_paths`]).
pub(crate) fn write_files(
    dir: &Folder,
    files: &Files<'_>,
    tmp: Option<&Folder>,
    list: &mut Vec<WrittenFile>,
) -> Result<(), WriteFail> {
    let shown = |path: &Path, e: std::io::Error| WriteFail {
        message: format!(
            "cannot write {}: {}",
            path.display(),
            one_line(&e.to_string())
        ),
        os: from_os(&e),
    };
    let folder = dir.path().join(files.folder);
    check_paths(Some(dir), files)?;
    let source = SourceId::of(files);
    let parts = if files.parts.is_empty() {
        // Nothing to write: only an existing plain folder is cleaned.
        match dir.sub(files.folder, false) {
            Ok(parts) => Some(parts),
            Err(e) if is_absent(&e) => None,
            Err(e) => return Err(shown(&folder, e)),
        }
    } else {
        Some(dir.sub(files.folder, true).map_err(|e| shown(&folder, e))?)
    };
    // Each path is looked at again right before its write: only Rezzer's own output for
    // this source is replaced. A file that appeared since the check (another run at the same
    // time, a file of the user's) makes the exclusive create fail instead of being replaced.
    let mut put = |at: &Folder,
                   shown_path: String,
                   name: &str,
                   bytes: &[u8],
                   what: Target|
     -> Result<(), WriteFail> {
        let owned = files.owned.contains(&shown_path);
        let replace = decide(at, OsStr::new(name), &source, what, owned)?;
        let (how, hash, size) = write_new(at, name, bytes, replace, tmp)
            .map_err(|e| shown(&at.path().join(name), e))?;
        record(list, shown_path, (hash, size), how);
        Ok(())
    };
    let mut keep: HashSet<OsString> = HashSet::new();
    if let Some(parts) = &parts {
        for (path, markdown) in &files.parts {
            let name = part_file(files, path)?;
            put(
                parts,
                format!("{}/{name}", files.folder),
                name,
                markdown.as_bytes(),
                Target::Part,
            )?;
            keep.insert(OsString::from(name));
        }
    }
    let main = format!("{}.md", files.main);
    put(
        dir,
        main.clone(),
        &main,
        files.main_markdown.as_bytes(),
        Target::Main,
    )?;
    if let Some(json) = files.json {
        let mut text = json.to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let json_name = format!("{}.json", files.main);
        put(
            dir,
            json_name.clone(),
            &json_name,
            text.as_bytes(),
            Target::Json,
        )?;
    }
    if let Some(parts) = &parts {
        let which = Stale::Parts {
            source: &source,
            folder: files.folder,
            owned: files.owned,
        };
        remove_stale(parts, &keep, which).map_err(|e| WriteFail {
            message: format!(
                "cannot remove the parts of an earlier run in {}: {}",
                folder.display(),
                one_line(&e.to_string())
            ),
            os: from_os(&e),
        })?;
    }
    // Parts a first write of this run listed and this one removed are gone.
    let prefix = format!("{}/", files.folder);
    list.retain(|f| {
        f.path
            .strip_prefix(&prefix)
            .is_none_or(|name| keep.contains(OsStr::new(name)))
    });
    if keep.is_empty() {
        remove_if_empty(dir, files.folder);
    }
    Ok(())
}

/// Checks every path of a run before anything is written: the
/// main document, the JSON when the run writes one, the parts folder (missing or a plain
/// directory) and each part path. Each must be missing or a file Rezzer wrote for this
/// source. `dir` is `None` when the output folder is missing: then every path is free.
pub(crate) fn check_paths(dir: Option<&Folder>, files: &Files<'_>) -> Result<(), String> {
    let Some(dir) = dir else {
        return Ok(());
    };
    let source = SourceId::of(files);
    let main = format!("{}.md", files.main);
    let owned = files.owned.contains(&main);
    decide(dir, OsStr::new(&main), &source, Target::Main, owned)?;
    if files.json.is_some() {
        let json = format!("{}.json", files.main);
        let owned = files.owned.contains(&json);
        decide(dir, OsStr::new(&json), &source, Target::Json, owned)?;
    }
    if files.parts.is_empty() {
        return Ok(());
    }
    let folder = dir.path().join(files.folder);
    let parts = match dir.sub(files.folder, false) {
        Ok(parts) => parts,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => {
            return Err(format!(
                "cannot write the parts: {} exists and is not a plain directory",
                folder.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "cannot write the parts: {}: {}",
                folder.display(),
                one_line(&e.to_string())
            ));
        }
    };
    for (path, _) in &files.parts {
        let name = part_file(files, path)?;
        let owned = files.owned.iter().any(|o| o == path);
        decide(&parts, OsStr::new(name), &source, Target::Part, owned)?;
    }
    Ok(())
}

/// What a path of a run is: the main document, the JSON or a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Main,
    Json,
    Part,
}

/// Whether Rezzer may write `name` in `folder` for `source` now: `Ok(false)` when nothing is
/// there, `Ok(true)` when it holds Rezzer's own output for this source, or for another source
/// when the caller names the path as its own (`owned`), so it is replaced; else the message
/// that stops the run.
fn decide(
    folder: &Folder,
    name: &OsStr,
    source: &SourceId,
    what: Target,
    owned: bool,
) -> Result<bool, String> {
    let found = match what {
        Target::Main => holder(folder, name, source, Kind::Main),
        Target::Part => holder(folder, name, source, Kind::Part),
        Target::Json => json_holder(folder, name, source),
    };
    let target = folder.path().join(name);
    match found {
        Holder::Free => Ok(false),
        Holder::Same => Ok(true),
        Holder::Other(_) if owned => Ok(true),
        Holder::Foreign if what == Target::Part => Err(format!(
            "cannot write the parts: {} is in the way and is not a part Rezzer wrote",
            target.display()
        )),
        Holder::Foreign => Err(format!(
            "cannot write {}: it is in the way and is not a file Rezzer wrote",
            target.display()
        )),
        Holder::Other(other) => Err(format!(
            "cannot write {}: it holds Rezzer's output for {other}, and this read is of \
             {}. Sources with the same name, or names that differ only in letter case on a \
             file system that ignores case, need different output folders",
            target.display(),
            source.resource
        )),
    }
}

/// Removes the folder `name` in `dir` when it is a plain directory and empty. Anything else
/// stays: removing a folder fails for a symlink or a folder with entries, also one that a
/// file lands in right now, which is right.
fn remove_if_empty(dir: &Folder, name: &str) {
    let _ = dir.remove_dir(name);
}

/// Which files [`remove_stale`] may remove.
#[derive(Debug, Clone, Copy)]
enum Stale<'a> {
    /// An assets folder: only files named as Rezzer names pictures, never Markdown (a parts
    /// folder of another source may have the same name) or a file a user put there.
    Assets,
    /// A parts folder `folder`: only Markdown parts Rezzer wrote for this source, or for another
    /// source at a path the caller owns (`owned`, as in [`Files::owned`]: the same mail or unit
    /// read from another file), so a folder of the user's own notes, or the parts of a source
    /// the caller does not own, lose nothing.
    Parts {
        source: &'a SourceId,
        folder: &'a str,
        owned: &'a [String],
    },
}

/// The most bytes read to find the frontmatter keys of a Markdown file, or the source of a
/// JSON file. Rezzer's own frontmatter can be long (keyword tags, file tags), so this is
/// generous; it only bounds a hostile file.
const HEAD_MAX: u64 = 16 * 1024 * 1024;

/// What tells one source from another in a file Rezzer wrote.
#[derive(Debug)]
pub(crate) struct SourceId {
    /// The quoted `resource` value, as the frontmatter writes it.
    resource: String,
    /// The canonical form of an absolute source path; `None` for a name (bytes, a `data:`
    /// URI) or a path that cannot be resolved.
    canonical: Option<std::path::PathBuf>,
    /// The SHA-256 in hex.
    sha256: String,
}

impl SourceId {
    fn of(files: &Files<'_>) -> SourceId {
        SourceId {
            resource: rezzer_render::frontmatter_value(files.source),
            canonical: canonical(files.source),
            sha256: files.sha256.to_string(),
        }
    }

    /// Whether a file written for the unquoted `resource` with `sha256` is of this source:
    /// the same resource, the same canonical path or the same content.
    fn same(&self, resource: &str, sha256: Option<&str>) -> bool {
        rezzer_render::frontmatter_value(resource) == self.resource
            || (self.canonical.is_some() && canonical(resource) == self.canonical)
            || sha256.is_some_and(|h| !h.is_empty() && h == self.sha256)
    }
}

/// `fs::canonicalize` of an absolute path; `None` for a relative name, which must not be
/// resolved against the working directory, or when it fails (a file that is gone). Like
/// [`crate::canonical_path`], without the Windows verbatim prefix where that is safe.
fn canonical(resource: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(resource);
    if !path.is_absolute() {
        return None;
    }
    std::fs::canonicalize(path).ok().map(crate::strip_verbatim)
}

/// A frontmatter value as Rezzer quotes it, unquoted again; `None` for any other shape.
fn unquoted(value: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(value).ok()?;
    if !text.starts_with('"') {
        return None;
    }
    serde_json::from_str(text).ok()
}

/// Who holds a path Rezzer wants to write.
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    /// Nothing is there.
    Free,
    /// A file Rezzer wrote for the same source.
    Same,
    /// A file Rezzer wrote for another source, named by its quoted `resource`.
    Other(String),
    /// Anything else: a file of the user's, a symlink, a folder.
    Foreign,
}

/// Which Markdown file [`holder`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A main document: no `part:` key.
    Main,
    /// A part: a `part:` key.
    Part,
}

/// The regular file `name` in `folder`, opened without following a symlink, else who holds
/// the path: [`Holder::Free`] when nothing is there, [`Holder::Foreign`] for anything else.
fn regular(folder: &Folder, name: &OsStr) -> Result<std::fs::File, Holder> {
    match folder.kind(name) {
        Ok(None) => return Err(Holder::Free),
        Ok(Some(EntryKind::File)) => {}
        Ok(Some(_)) | Err(_) => return Err(Holder::Foreign),
    }
    match folder.open_file(name) {
        Ok(Some(file)) => Ok(file),
        Ok(None) | Err(_) => Err(Holder::Foreign),
    }
}

/// Who holds the Markdown file `name` in `folder`, for `source`. The frontmatter is read line
/// by line up to the closing `---`, without following a symlink: a symlink, a folder or a
/// file without Rezzer's `generated` line is [`Holder::Foreign`].
fn holder(folder: &Folder, name: &OsStr, source: &SourceId, kind: Kind) -> Holder {
    use std::io::BufRead;
    let file = match regular(folder, name) {
        Ok(file) => file,
        Err(found) => return found,
    };
    let mut lines = std::io::BufReader::new(file.take(HEAD_MAX)).split(b'\n');
    if !matches!(lines.next(), Some(Ok(first)) if first == b"---") {
        return Holder::Foreign;
    }
    let (mut part, mut generated) = (false, false);
    let (mut written_for, mut sha256): (Option<Vec<u8>>, Option<String>) = (None, None);
    for line in lines {
        let Ok(line) = line else {
            return Holder::Foreign;
        };
        if line == b"---" {
            break;
        }
        part |= line.starts_with(b"part: ");
        generated |= line.starts_with(b"generated: { by: rezzer/");
        if written_for.is_none()
            && let Some(value) = line.strip_prefix(b"resource: ")
        {
            written_for = Some(value.to_vec());
        }
        if sha256.is_none()
            && let Some(value) = line.strip_prefix(b"source_sha256: ")
        {
            sha256 = unquoted(value);
        }
    }
    match written_for {
        Some(value) if generated && part == (kind == Kind::Part) => {
            let same = match unquoted(&value) {
                Some(resource) => source.same(&resource, sha256.as_deref()),
                None => false,
            };
            if same {
                Holder::Same
            } else {
                Holder::Other(String::from_utf8_lossy(&value).into_owned())
            }
        }
        _ => Holder::Foreign,
    }
}

/// Who holds the JSON file `name` in `folder`, for `source`. Rezzer's JSON is pretty-printed
/// and starts with `"model_version"`, then the `"source"` object with its `"path"` (when
/// there is one), `"name"` and `"sha256"`; only that shape counts as Rezzer's.
fn json_holder(folder: &Folder, name: &OsStr, source: &SourceId) -> Holder {
    use std::io::BufRead;
    let file = match regular(folder, name) {
        Ok(file) => file,
        Err(found) => return found,
    };
    let mut lines = std::io::BufReader::new(file.take(HEAD_MAX)).lines();
    let mut next = || lines.next().and_then(Result::ok);
    if next().as_deref() != Some("{")
        || !next().is_some_and(|l| l.starts_with("  \"model_version\": "))
        || next().as_deref() != Some("  \"source\": {")
    {
        return Holder::Foreign;
    }
    // A JSON string value of a `"key": value,` line inside the source object.
    let value = |line: &str, key: &str| -> Option<String> {
        let rest = line.strip_prefix(&format!("    \"{key}\": "))?;
        serde_json::from_str::<String>(rest.strip_suffix(',').unwrap_or(rest)).ok()
    };
    let (mut path_value, mut name_value, mut sha256) = (None, None, None);
    while let Some(line) = next() {
        if !line.starts_with("    ") {
            break;
        }
        if path_value.is_none() && name_value.is_none() {
            path_value = value(&line, "path");
        }
        if name_value.is_none() {
            name_value = value(&line, "name");
        }
        if sha256.is_none() {
            sha256 = value(&line, "sha256");
        }
    }
    match path_value.or(name_value) {
        Some(written_for) if source.same(&written_for, sha256.as_deref()) => Holder::Same,
        Some(written_for) => Holder::Other(rezzer_render::frontmatter_value(&written_for)),
        None => Holder::Foreign,
    }
}

/// Removes the regular files in `folder` whose names are not in `keep` and that `which`
/// allows: what an earlier run wrote there and this one does not. Symlinks and folders
/// inside are left alone and never followed.
fn remove_stale(folder: &Folder, keep: &HashSet<OsString>, which: Stale) -> std::io::Result<()> {
    for (name, kind) in folder.entries()? {
        // The entry's own kind: a symlink is a symlink here, never what it points at.
        if kind != EntryKind::File || keep.contains(&name) {
            continue;
        }
        let remove = match which {
            Stale::Assets => name.to_str().is_some_and(is_asset_name),
            Stale::Parts {
                source,
                folder: shown,
                owned,
            } => {
                let markdown = Path::new(&name)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"));
                let is_owned = || {
                    name.to_str()
                        .is_some_and(|n| owned.iter().any(|o| *o == format!("{shown}/{n}")))
                };
                markdown
                    && match holder(folder, &name, source, Kind::Part) {
                        Holder::Same => true,
                        Holder::Other(_) => is_owned(),
                        Holder::Free | Holder::Foreign => false,
                    }
            }
        };
        if remove {
            folder.remove_file(&name)?;
        }
    }
    Ok(())
}

/// Writes the file `name` in `folder` atomically ([`Folder::write_atomic`]), so a symlink is
/// never written through. With `replace` an existing file (or a symlink itself) is replaced,
/// and one with the same content stays untouched ([`WriteMode::ReplaceIfChanged`]); without it
/// nothing is replaced, and an entry that is there makes the write fail ("it appeared while
/// Rezzer was writing"). A directory in the way fails both.
fn write_new(
    folder: &Folder,
    name: &str,
    bytes: &[u8],
    replace: bool,
    tmp: Option<&Folder>,
) -> std::io::Result<(Written, String, u64)> {
    match folder.kind(OsStr::new(name))? {
        Some(EntryKind::Dir) => {
            return Err(std::io::Error::other("a directory is in the way"));
        }
        Some(_) if !replace => {
            return Err(std::io::Error::other(
                "it appeared while Rezzer was writing and is not replaced",
            ));
        }
        _ => {}
    }
    let mode = if replace {
        WriteMode::ReplaceIfChanged
    } else {
        WriteMode::New
    };
    let how = folder.write_atomic(name, bytes, mode, tmp)?;
    // A Markdown file kept for a changed `generated:` line holds the old bytes: the hash
    // and the size are of what is on disk.
    let (hash, size) = if how == Written::Unchanged && name.ends_with(".md") {
        let mut kept = folder
            .open_file(OsStr::new(name))?
            .ok_or_else(|| std::io::Error::other("the kept file is gone"))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 8192];
        let mut size: u64 = 0;
        loop {
            let n = kept.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            size += n as u64;
        }
        (rezzer_model::text::hex(&hasher.finalize()), size)
    } else {
        (
            rezzer_model::text::hex(&Sha256::digest(bytes)),
            bytes.len() as u64,
        )
    };
    Ok((how, hash, size))
}

/// Notes a file of this run: `path` relative to the output folder, with the SHA-256 and the
/// size of the bytes the file holds now. A file written again in the same run (the Markdown
/// after a late loss) replaces its first entry, so every path is listed once; a file this run
/// made stays `Created`.
fn record(
    list: &mut Vec<WrittenFile>,
    path: String,
    (sha256, size): (String, u64),
    written: Written,
) {
    let mut entry = WrittenFile {
        path,
        sha256,
        size,
        written,
    };
    match list.iter_mut().find(|f| f.path == entry.path) {
        Some(old) => {
            if old.written == Written::Created {
                entry.written = Written::Created;
            }
            *old = entry;
        }
        None => list.push(entry),
    }
}

#[cfg(test)]
mod tests;
