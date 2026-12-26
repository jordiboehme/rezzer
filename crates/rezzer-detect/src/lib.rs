// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Opens a file safely, hashes it and decides its format from the bytes.
//!
//! Detection order: empty, magic bytes, container listing (ZIP, OLE), pattern signatures
//! (PDF after a binary prefix, IGES, ASCII DXF, SolidWorks blocks, STL), text sniffing, a ZIP
//! after a stub, else unknown. The file name's extension and a declared MIME type are hints:
//! they only break ties between candidates with equal evidence (CSV, TSV or Markdown when
//! sniffing declines) and move the confidence of a text result, never override content
//! evidence. Every check reads a bounded prefix, so detection stays cheap on large files.

mod container;
mod magic;
mod source;
pub use source::{MimeRefused, check_declared_mime, declared_mime};
mod text;
mod zipwalk;

use std::path::Path;

use pictureinfo::Kind;
use rezzer_limits::Limits;
use rezzer_model::{Confidence, Detection, FormatId, Source};

pub use source::IN_MEMORY_MAX;
pub use text::{MAIL_HEAD_BYTES, SNIFF_BYTES};

/// Why a file could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("file not found: {0}")]
    NotFound(String),
    #[error("not a regular file: {0}")]
    NotAFile(String),
    #[error("file is too large: {size} bytes, the limit is {max} bytes")]
    TooLarge { size: u64, max: u64 },
    #[error("cannot read file: {0}")]
    Io(String),
    /// Rezzer stopped with an internal error (a panic) while opening; the text says where.
    #[error("{0}")]
    Internal(String),
}

/// Opens `path`: refuses directories and other non-files, refuses files larger than
/// `limits.max_file_bytes`, maps the file, hashes it (SHA-256, lowercase hex), records the
/// modification and birth time (RFC 3339, UTC), the download address and the file system
/// tags, and detects its format. A file system fact that cannot be read is left empty.
pub fn open(path: &Path, limits: &Limits) -> Result<Source, OpenError> {
    source::open(path, limits, &detect_with_hints)
}

/// A format detector: file name, declared MIME type and bytes in, format and evidence out.
/// [`detect_with_hints`] is the one Rezzer uses.
pub type Detector<'a> = dyn Fn(&str, Option<&str>, &[u8]) -> (FormatId, Detection) + 'a;

/// Like [`open`], with another detector, for example [`detect_with_hints`] wrapped in panic
/// containment by the pipeline, or a test double.
pub fn open_with_detector(
    path: &Path,
    limits: &Limits,
    detector: &Detector<'_>,
) -> Result<Source, OpenError> {
    source::open(path, limits, detector)
}

/// Like [`open_with_detector`], for a file the caller already opened (read-only, by a folder
/// handle for example), so the path is not opened again and cannot be swapped. Type, size,
/// times and attributes come from the handle. The one exception is Windows: the download
/// address is read from the `Zone.Identifier` stream at `path` (a metadata stream, read
/// only), so it can belong to a file swapped in at that path. `path` is the source's path;
/// `name` replaces the name taken from
/// `path` (the detection tie-break and the title).
pub fn open_file(
    file: std::fs::File,
    path: &Path,
    name: Option<&str>,
    limits: &Limits,
    detector: &Detector<'_>,
) -> Result<Source, OpenError> {
    source::open_file(file, path, name, limits, detector)
}

/// Reads and detects a file Rezzer unpacked itself, for example an archive member written to a
/// temporary file because it is larger than [`IN_MEMORY_MAX`]. The source is built as
/// [`from_bytes_with_detector`] builds it: `name` is its name, it has no path, and the file
/// system's facts (times, download address, tags) are left out, because they are the
/// temporary file's. A large file is mapped, not read into memory.
pub fn open_unpacked(
    file: std::fs::File,
    name: &str,
    limits: &Limits,
    detector: &Detector<'_>,
) -> Result<Source, OpenError> {
    source::open_unpacked(file, name, limits, detector)
}

/// Detects the format of the open `file` by content ([`detect_with_hints`] without a MIME
/// type), without hashing it and without a size limit. A file up to [`IN_MEMORY_MAX`] is read,
/// a larger one mapped, so detection touches only the bytes it looks at. For a caller that has
/// to know the format before it reads the file, for example to tell an archive that is a
/// collection of its own from a packaged document.
pub fn detect_file(file: &std::fs::File, name: &str) -> std::io::Result<(FormatId, Detection)> {
    source::detect_file(file, name, &detect_with_hints)
}

/// Like [`detect_file`], with another detector.
pub fn detect_file_with_detector(
    file: &std::fs::File,
    name: &str,
    detector: &Detector<'_>,
) -> std::io::Result<(FormatId, Detection)> {
    source::detect_file(file, name, detector)
}

/// Like [`from_bytes_with_hints`], with another detector. See [`open_with_detector`].
pub fn from_bytes_with_detector(
    name: &str,
    mime: Option<&str>,
    bytes: Vec<u8>,
    limits: &Limits,
    detector: &Detector<'_>,
) -> Result<Source, OpenError> {
    source::from_bytes(name, mime, bytes, limits, detector)
}

/// Builds a [`Source`] from bytes already in memory (an upload, a container member).
/// `name` is used for display and as the extension tie-breaker.
pub fn from_bytes(name: &str, bytes: Vec<u8>, limits: &Limits) -> Result<Source, OpenError> {
    source::from_bytes(name, None, bytes, limits, &detect_with_hints)
}

/// Like [`from_bytes`], with the MIME type the sender declared (for example the type of a
/// data: URI) as a further hint. See [`detect_with_hints`].
pub fn from_bytes_with_hints(
    name: &str,
    mime: Option<&str>,
    bytes: Vec<u8>,
    limits: &Limits,
) -> Result<Source, OpenError> {
    source::from_bytes(name, mime, bytes, limits, &detect_with_hints)
}

/// Formats a time as RFC 3339 in UTC with whole seconds, for example
/// `2026-10-19T08:30:00Z`. Times before 1970 give None.
pub fn rfc3339(t: std::time::SystemTime) -> Option<String> {
    source::rfc3339(t)
}

/// Detects the format of `bytes` by content. `name` only breaks ties.
pub fn detect(name: &str, bytes: &[u8]) -> (FormatId, Detection) {
    detect_with_hints(name, None, bytes)
}

/// Detects the format of `bytes` by content, with the file name and a declared MIME type as
/// hints. Hints are used after the content checks: a MIME type naming CSV, TSV or Markdown
/// decides when sniffing declines (before the extension) and raises or lowers the confidence
/// of a text result. Magic bytes, containers and other clear evidence always win: a PDF named
/// `.txt` and sent as `text/plain` stays a PDF. Parameters such as `; charset=utf-8` and case
/// are ignored.
pub fn detect_with_hints(name: &str, mime: Option<&str>, bytes: &[u8]) -> (FormatId, Detection) {
    let mime = mime.map(normalize_mime).filter(|m| !m.is_empty());
    let mime = mime.as_deref();
    if bytes.is_empty() {
        return found(FormatId::Empty, Confidence::Certain, "file is empty");
    }
    if let Some(f) = magic::detect(bytes) {
        return f;
    }
    if bytes.starts_with(magic::OLE_MAGIC) {
        return container::ole(name, bytes);
    }
    if bytes.starts_with(magic::ZIP_MAGIC) || bytes.starts_with(magic::ZIP_EMPTY_MAGIC) {
        return container::zip(bytes);
    }
    if let Some(f) = text::mhtml_head(bytes) {
        return f;
    }
    if let Some(f) = magic::detect_patterns(bytes) {
        return f;
    }
    if let Some(f) = text::detect(name, mime, bytes) {
        return f;
    }
    // Self-extracting archives: a program stub in front of a ZIP. Only the directory is
    // checked; the layout behind the stub is not inspected.
    if zipwalk::has_directory(bytes) {
        return found(
            FormatId::Zip,
            Confidence::Likely,
            "zip archive after a stub",
        );
    }
    found(
        FormatId::Unknown,
        Confidence::Likely,
        "no known signature and not text (binary or control bytes)",
    )
}

/// Every media type [`confirmed_media_type`] gives.
pub const CONFIRMED_MEDIA_TYPES: [&str; 13] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    "application/json",
    "text/plain",
];

/// The media type of an embedded file or picture when its bytes confirm it: a PNG, JPEG, GIF
/// or WebP header ([`confirmed_picture_type`]), or a PDF, DOCX, XLSX, PPTX, ODT, ODS or ODP that [`detect`] finds with
/// certainty. Then text: a JSON object or array is JSON, any other valid UTF-8 without a NUL
/// byte is plain text. The name and a declared type never count. `None` for anything else.
/// Always one of [`CONFIRMED_MEDIA_TYPES`].
pub fn confirmed_media_type(bytes: &[u8]) -> Option<&'static str> {
    let [
        _png,
        _jpeg,
        _gif,
        _webp,
        pdf,
        docx,
        xlsx,
        pptx,
        odt,
        ods,
        odp,
        json,
        plain,
    ] = CONFIRMED_MEDIA_TYPES;
    if let Some(picture) = confirmed_picture_type(bytes) {
        return Some(picture);
    }
    let (format, detection) = detect("", bytes);
    if detection.confidence != Confidence::Certain {
        return text_media_type(bytes, json, plain);
    }
    match format {
        FormatId::Pdf => Some(pdf),
        FormatId::Docx => Some(docx),
        FormatId::Xlsx => Some(xlsx),
        FormatId::Pptx => Some(pptx),
        FormatId::Odt => Some(odt),
        FormatId::Ods => Some(ods),
        FormatId::Odp => Some(odp),
        _ => text_media_type(bytes, json, plain),
    }
}

/// Bytes a GIF starts with: the 6-byte header and the 7-byte logical screen descriptor, which
/// every GIF has (GIF89a specification, sections 17 and 18).
const GIF_HEAD: usize = 13;

/// The picture type of `bytes` when they start as a PNG, JPEG, GIF or WebP
/// ([`pictureinfo::sniff`]), hold what must follow the signature and are not plain text: valid
/// UTF-8 without a NUL byte is text, also when it starts with `GIF89a`. No format is parsed,
/// so it is cheap for any bytes. One of [`CONFIRMED_MEDIA_TYPES`] or `None`; the other types
/// `sniff` knows count only when the file declares them ([`confirmed_declared_type`]).
pub fn confirmed_picture_type(bytes: &[u8]) -> Option<&'static str> {
    let kind = pictureinfo::sniff(bytes)?;
    let whole = match kind {
        // The first chunk of a PNG is `IHDR` (ISO/IEC 15948, 5.6).
        Kind::Png => bytes.get(12..16) == Some(b"IHDR"),
        // The start marker, then a marker: `FF` and a code from `C0` (ITU T.81, B.1.1.3).
        Kind::Jpeg => bytes.get(3).is_some_and(|code| *code >= 0xC0),
        Kind::Gif => bytes.len() >= GIF_HEAD,
        // The type of the first chunk (RFC 9649, section 2).
        Kind::WebP => matches!(bytes.get(12..16), Some(b"VP8 " | b"VP8L" | b"VP8X")),
        Kind::Avif | Kind::JpegXl | Kind::Bmp | Kind::Ico | Kind::Svg => false,
    };
    // The text check comes last: only bytes with a signature are scanned.
    (whole && !is_plain_text(bytes)).then(|| kind.mime())
}

/// Valid UTF-8 without a NUL byte: what [`confirmed_media_type`] calls plain text.
fn is_plain_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

/// Every media type [`confirms_media_type`] can confirm: pictures, audio, video and caption
/// files a reader types by their bytes that [`confirmed_media_type`] does not know.
pub const SIGNED_MEDIA_TYPES: [&str; 17] = [
    "image/svg+xml",
    "image/avif",
    "image/jxl",
    "image/bmp",
    "image/x-icon",
    "text/vtt",
    "video/mp4",
    "audio/mp4",
    "video/quicktime",
    "video/webm",
    "audio/webm",
    "video/ogg",
    "audio/ogg",
    "audio/flac",
    "audio/wav",
    "audio/mpeg",
    "audio/aac",
];

/// Whether the bytes carry the signature of `mime`, one of [`SIGNED_MEDIA_TYPES`] (any other
/// type is never confirmed). A reader that typed the bytes by their structure names the type;
/// this check only refuses a type the bytes contradict, such as a declared type of an
/// attachment, so the type never counts alone. Coarse on purpose: the readers check more.
pub fn confirms_media_type(mime: &str, bytes: &[u8]) -> bool {
    let at = |i: usize, sig: &[u8]| bytes.get(i..i + sig.len()) == Some(sig);
    let brand = pictureinfo::ftyp_brand(bytes);
    match mime {
        "image/svg+xml" => Kind::Svg.signs(bytes),
        "text/vtt" => {
            let rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            rest.strip_prefix(b"WEBVTT").is_some_and(|after| {
                matches!(after.first(), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
            })
        }
        "image/avif" => Kind::Avif.signs(bytes),
        "image/jxl" => Kind::JpegXl.signs(bytes),
        "image/bmp" => Kind::Bmp.signs(bytes),
        "image/x-icon" => Kind::Ico.signs(bytes),
        "video/quicktime" => brand == Some(b"qt  "),
        "video/mp4" | "audio/mp4" => {
            brand.is_some_and(|b| !matches!(b, b"avif" | b"avis" | b"qt  "))
        }
        "video/webm" | "audio/webm" => at(0, &[0x1a, 0x45, 0xdf, 0xa3]),
        "video/ogg" | "audio/ogg" => at(0, b"OggS\0"),
        "audio/flac" => at(0, b"fLaC"),
        "audio/wav" => at(0, b"RIFF") && at(8, b"WAVE"),
        // An ID3 tag, or an MPEG audio frame header: 11 sync bits, a layer that is not the
        // reserved 0, a bitrate index that is not the bad 15.
        "audio/mpeg" => {
            at(0, b"ID3")
                || (bytes.len() >= 3
                    && bytes[0] == 0xff
                    && bytes[1] & 0xe0 == 0xe0
                    && bytes[1] & 0x06 != 0
                    && bytes[2] & 0xf0 != 0xf0)
        }
        // An ADTS frame header: 12 sync bits, then layer 0.
        "audio/aac" => bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] & 0xf6 == 0xf0,
        _ => false,
    }
}

/// The type `declared` names when the bytes confirm it as one of [`SIGNED_MEDIA_TYPES`]: the
/// bytes carry its signature ([`confirms_media_type`]) and [`confirmed_media_type`] finds no
/// other type in them (none, or plain text, as SVG and WebVTT are). The one rule by which a
/// reader and the pipeline take such a declared type; `None` for any other type.
pub fn confirmed_declared_type(declared: &str, bytes: &[u8]) -> Option<&'static str> {
    let own = SIGNED_MEDIA_TYPES
        .iter()
        .copied()
        .find(|m| *m == declared)
        .filter(|m| confirms_media_type(m, bytes))?;
    matches!(confirmed_media_type(bytes), None | Some("text/plain")).then_some(own)
}

/// `json` for a JSON object or array, `plain` for other valid UTF-8 without a NUL byte.
fn text_media_type(bytes: &[u8], json: &'static str, plain: &'static str) -> Option<&'static str> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.contains('\0') {
        return None;
    }
    let structured = matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['))
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok();
    Some(if structured { json } else { plain })
}

/// `Text/CSV; charset=utf-8` -> `text/csv`.
fn normalize_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

pub(crate) type Found = (FormatId, Detection);

pub(crate) fn found(
    format: FormatId,
    confidence: Confidence,
    evidence: impl Into<String>,
) -> Found {
    (
        format,
        Detection {
            confidence,
            evidence: evidence.into(),
        },
    )
}

/// Lowercased extension of `name`, if any.
pub(crate) fn extension(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
}

/// Text taken from a file for evidence: control characters dropped, at most 100 characters.
pub(crate) fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(100).collect()
}
