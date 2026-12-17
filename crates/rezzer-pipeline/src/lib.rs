// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One run of Rezzer: open and detect, read (inside a [`Budget`], panics contained), enrich,
//! render and page, with a result cache in front of reading and enriching. The CLI and the
//! MCP server both drive this.
//!
//! What Rezzer cannot read is said in the output: a format without a reader and an unknown
//! format give a document with the source facts, one paragraph that says so and a loss with
//! reason `unsupported` (completeness partial). An empty file is complete and says it is
//! empty. A reader that panics gives a failed result whose loss names the reader.

mod cache;
mod config;
mod files;
mod folder;
mod names;
mod panics;

use std::cell::RefCell;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rezzer_detect::OpenError;
use rezzer_limits::Budget;
use rezzer_model::{
    Blob, Block, Completeness, Confidence, Detection, Document, FormatId, Inline, Loss, LossReason,
    ReadOptions, ReadOutcome, ReaderInfo, Registry, Severity, Source, VisionSelection,
    VisionTarget, source_info,
};
use rezzer_render::{RenderOptions, UnitMeta};

pub use config::{
    CacheOs, Config, ConfigError, DEFAULT_CACHE_MAX_BYTES, MailConfig, ReadDefaults,
    cache_dir_from, config_path_from,
};
pub use files::{
    bundle_name, folder_stem, has_bundle_suffix, main_name, parts_folder, with_name_hash,
    with_name_hash_bytes,
};
pub use folder::{
    EntryKind, Folder, Meta, WriteMode, Written, file_meta, is_plain_component, same_but_generated,
};
pub use panics::contained;
pub use rezzer_detect::MimeRefused;
pub use rezzer_limits::{CancelToken, Clock, check_part_size};
pub use rezzer_render::{NoteLevel, OutputSection, TableStyle};
pub use rezzer_vision::{ProgressFn, VisionConfig, VisionProgress, VisionService};

use crate::cache::Cache;
use crate::config::one_line;

/// The Rezzer version written into the output and the cache key.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Identifies the build in the cache key: the git commit (with a dirty marker and build time
/// for a changed checkout) or the build time. Set by build.rs.
pub const BUILD_ID: &str = env!("REZZER_BUILD_ID");

/// Environment variable that fixes `generated.at` when a request has none, for reproducible
/// output (tests, golden files).
pub const GENERATED_AT_ENV: &str = "REZZER_GENERATED_AT";

/// Text of the body paragraph for a format Rezzer detects but has no reader for.
pub const NO_READER_TEXT: &str = "Rezzer can't read this format yet.";
/// The answer to a path that is a web address: Rezzer never fetches one (no network request
/// is made), and says how to give the page instead.
pub const NO_FETCH_TEXT: &str = "Rezzer does not fetch web addresses. Save the page as HTML or MHTML and give the file, or pass its bytes as a data: URI";

/// True when a path as given starts with `http://` or `https://` (any case): a web address,
/// answered with [`NO_FETCH_TEXT`] before anything is opened. Bytes, so a path that is no
/// UTF-8 is simply no web address.
pub fn is_web_address(path: &[u8]) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        path.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme.as_bytes()))
    })
}
/// Text of the body paragraph for a format Rezzer does not know.
pub const UNKNOWN_TEXT: &str = "Rezzer doesn't know this format.";
/// Text of the body paragraph for an empty file.
pub const EMPTY_TEXT: &str = "The file is empty.";

/// What a run returns besides the Markdown pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputKind {
    #[default]
    Markdown,
    /// Also the model JSON (pretty-printed) in [`RunResult::json`].
    Json,
}

/// Options of one run. Debug hides the password.
#[derive(Clone)]
pub struct Request {
    pub output: OutputKind,
    /// The sections to render; `None` renders all.
    pub sections: Option<Vec<OutputSection>>,
    /// Show formulas also as LaTeX math. Default true. Only changes rendering, so it is not
    /// part of the cache key.
    pub math: bool,
    /// Used for encrypted files. A run with a password is never cached, so no decrypted
    /// content lands in the cache.
    pub password: Option<String>,
    /// Where the run writes its files (decision 8): `<main name>.md`, the parts of a large
    /// document in `<stem>.parts/`, `<main name>.json` for [`OutputKind::Json`] and the extracted
    /// assets (rendered pages, pictures) in `<stem>.assets/`; see [`main_name`] and
    /// [`folder_stem`]. When set, readers are asked to extract assets and the read neither
    /// looks up nor stores the cache (blobs are never cached).
    pub output_dir: Option<PathBuf>,
    /// The largest part in tokens when writing to `output_dir`; `None` takes the config's
    /// `[limits] part_size`. 0 writes one file. Without `output_dir` nothing is split. Only
    /// changes rendering, so it is not part of the cache key.
    pub part_size: Option<usize>,
    /// RFC 3339 time for `generated.at`. When None: [`GENERATED_AT_ENV`], else now.
    pub generated_at: Option<String>,
    /// Cancelling it stops the reader at its next budget check; the result is then partial
    /// with a limit loss and is not cached.
    pub cancel: CancelToken,
    /// How sheet tables are written; `None` takes the config's `[read] table_style`. Only
    /// changes rendering, so it is not part of the cache key.
    pub table_style: Option<TableStyle>,
    /// Which notes the Markdown shows; `None` takes the config's `[read] notes`. Only
    /// changes rendering, so it is not part of the cache key.
    pub notes: Option<NoteLevel>,
    /// The sheets to write, by name or `#n` (1-based position); empty writes all. Only
    /// changes rendering, so it is not part of the cache key.
    pub sheets: Vec<String>,
    /// Ask the reader for page geometry. Such a run neither looks up nor stores the cache,
    /// because the cache keeps the serialized model, which has no geometry.
    pub geometry: bool,
    /// The user's own addresses for the mail reader; `None` takes the config's
    /// `[mail] account_addresses`, `Some` replaces them (an empty list means none). See
    /// [`Pipeline::account_addresses`]. Personal data: never shown in Debug, logs or errors.
    pub account_addresses: Option<Vec<String>>,
    /// Read hidden members of an archive a mail brings (a path part that starts with a dot),
    /// as a folder run with hidden files on reads them. Default false: each is an Info loss.
    /// Only the mail writer looks at it; no reader does, so it is not part of the cache key.
    pub include_hidden: bool,
    /// Why the caller dropped the type the sender declared for bytes before it reached
    /// [`Pipeline::run_bytes`] (the `data:` URI parser drops a type with an unclosed quote or
    /// past [`rezzer_limits::MAX_MIME_BYTES`] without copying it). The read then names it in a
    /// note, as it names a type it refuses itself.
    pub refused_type: Option<MimeRefused>,
    /// Read these parts of the file with the local vision model, between the read and the
    /// enrich passes (see [`Pipeline::with_vision`]). Such a run neither looks up nor stores
    /// the result cache.
    pub vision: Option<VisionSelection>,
    /// Where the vision step reports its progress; `None` reports nowhere.
    pub progress: Option<ProgressFn>,
}

impl Default for Request {
    fn default() -> Request {
        Request {
            output: OutputKind::default(),
            sections: None,
            math: true,
            password: None,
            output_dir: None,
            part_size: None,
            generated_at: None,
            cancel: CancelToken::default(),
            table_style: None,
            notes: None,
            sheets: Vec::new(),
            geometry: false,
            account_addresses: None,
            include_hidden: false,
            refused_type: None,
            vision: None,
            progress: None,
        }
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("output", &self.output)
            .field("sections", &self.sections)
            .field("math", &self.math)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("output_dir", &self.output_dir)
            .field("part_size", &self.part_size)
            .field("generated_at", &self.generated_at)
            .field("cancelled", &self.cancel.is_cancelled())
            .field("table_style", &self.table_style)
            .field("notes", &self.notes)
            .field("sheets", &self.sheets)
            .field("geometry", &self.geometry)
            .field(
                "account_addresses",
                &self.account_addresses.as_ref().map(|a| a.len()),
            )
            .field("include_hidden", &self.include_hidden)
            .field("vision", &self.vision)
            .field("progress", &self.progress.is_some())
            .finish()
    }
}

/// The result of one run.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub completeness: Completeness,
    /// None only when the file could not be opened at all; `message` says why.
    pub document: Option<Document>,
    /// The rendered Markdown in pages; joined they are the whole output. With an output
    /// directory it is the main document. Empty when there is no document.
    pub markdown_pages: Vec<String>,
    /// The model JSON, for [`OutputKind::Json`].
    pub json: Option<String>,
    /// Why a run failed, in one line.
    pub message: Option<String>,
    /// The parts written next to the main document, in order; empty when the document fits
    /// in one file or nothing was written.
    pub parts: Vec<PartInfo>,
    /// The main document written to the output directory.
    pub main_file: Option<PathBuf>,
    /// Every Markdown, JSON and asset file of this read that is in the output folder,
    /// written or kept, in the order written. Also set on a failed run: it then lists what
    /// the read had placed in the folder before it failed. Filled by [`Pipeline::run_into`]
    /// and by a run
    /// with an output directory.
    pub written: Vec<WrittenFile>,
    /// A stop that depends on time cut the read short: the time limit, a reader's own share of
    /// it, a timeout of one call or a cancel. Such a result depends on the machine's load, so
    /// it is not cached, and a folder run reads the file again on its next run.
    pub time_cut: bool,
    /// Writing a file of this read into the output folder failed with an error of the operating
    /// system (a full disk, a folder without write permission), so the same write may work
    /// later: the first such error. A path held by another file is not such an error. The
    /// read itself may have worked; a picture that could not be written is also a loss in the
    /// document. Always `None` for a read without an output folder.
    pub write_error: Option<String>,
    /// Nothing of this read was written because a path it writes is held: by another
    /// source's output that the caller did not name as its own, or by a file Rezzer did not
    /// write. The same read may work once the path is free.
    pub held: bool,
}

/// One file a run put in, or found already in, the output folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenFile {
    /// Relative to the output folder, `/`-separated.
    pub path: String,
    /// SHA-256 of the bytes the file holds, lowercase hex.
    pub sha256: String,
    /// The number of bytes the file holds (the bytes `sha256` is of).
    pub size: u64,
    /// Whether the file was made, replaced or already held these bytes.
    pub written: Written,
}

/// A source that is open and detected, ready for [`Pipeline::run_into`]. It holds the
/// [`Source`] and the message of a detection that panicked.
#[derive(Debug)]
pub struct Opened {
    source: Source,
    detect_panic: Option<String>,
}

impl Opened {
    pub fn source(&self) -> &Source {
        &self.source
    }
}

/// One part file a run wrote.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PartInfo {
    /// Relative to the output directory: `<stem>.parts/<file>.md`.
    pub path: String,
    /// `<document title>: <unit title or location>`.
    pub title: String,
    /// Where it lies in the document, for example `pages 12 to 20`.
    pub location: String,
}

impl RunResult {
    fn failed(message: String) -> RunResult {
        RunResult {
            completeness: Completeness::Failed,
            document: None,
            markdown_pages: Vec::new(),
            json: None,
            message: Some(message),
            parts: Vec::new(),
            main_file: None,
            written: Vec::new(),
            time_cut: false,
            write_error: None,
            held: false,
        }
    }
}

/// What the detector says about a file, without reading it. Serializes with the model's
/// names (`format` in snake_case, `detection` with `confidence` and `evidence`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Inspection {
    pub name: String,
    pub format: FormatId,
    pub detection: Detection,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    /// Id of the reader that would read it, if one is enabled.
    pub reader: Option<String>,
    /// Where a format without a reader here is read instead
    /// ([`Registry::read_elsewhere`]). Left out of the JSON when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_elsewhere: Option<String>,
}

/// Detect, read, enrich, render and page, with the cache. Shareable between threads.
pub struct Pipeline {
    config: Config,
    registry: Registry,
    cache: Option<Cache>,
    detector: DetectFn,
    clock: Clock,
    vision: Option<Arc<VisionService>>,
}

/// A format detector as a plain function, see [`Pipeline::set_detector`].
pub type DetectFn = fn(&str, Option<&str>, &[u8]) -> (FormatId, Detection);

impl Pipeline {
    pub fn new(config: Config, registry: Registry) -> Pipeline {
        let cache = Cache::of(&config);
        Pipeline::with_cache(config, registry, cache)
    }

    /// A pipeline with `cache` in place of the one `config` names.
    pub(crate) fn with_cache(config: Config, registry: Registry, cache: Option<Cache>) -> Pipeline {
        Pipeline {
            config,
            registry,
            cache,
            detector: rezzer_detect::detect_with_hints,
            clock: Clock::Real,
            vision: None,
        }
    }

    /// The pipeline with every read's time limit measured by `clock` in place of the wall
    /// clock. Tests use a [`Clock::steps`] clock, so a time limit depends on the work done,
    /// not on the machine's load.
    pub fn with_clock(self, clock: Clock) -> Pipeline {
        Pipeline { clock, ..self }
    }

    /// The pipeline with a vision service: a request with [`Request::vision`] runs the vision
    /// step with it. Without one such a request fails with the install message.
    pub fn with_vision(self, service: Arc<VisionService>) -> Pipeline {
        Pipeline {
            vision: Some(service),
            ..self
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The user's own addresses for this run: the request's list when it has one, else the
    /// config's. Trimmed, lowercased, sorted and without doubles or empty entries.
    pub fn account_addresses(&self, req: &Request) -> Vec<String> {
        let list = req
            .account_addresses
            .as_ref()
            .unwrap_or(&self.config.mail.account_addresses);
        let mut out: Vec<String> = list
            .iter()
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Reads the file at `path`. A file that cannot be opened gives a failed result without
    /// a document. The source path is made canonical and absolute (see [`canonical_path`]).
    pub fn run_path(&self, path: &Path, req: &Request) -> RunResult {
        let path = canonical_path(path);
        match self.open(|d| rezzer_detect::open_with_detector(&path, &self.config.limits, d)) {
            Ok(opened) => self.run_source(&opened, req, Target::default()),
            Err(e) => RunResult::failed(e.to_string()),
        }
    }

    /// Opens and detects `file`, already open for reading, without reading it further. `path`
    /// is the source's path in the output; `name` replaces the name taken from `path` (the
    /// detection tie-break and the title). The path is not opened again.
    pub fn open_file(
        &self,
        file: File,
        path: &Path,
        name: Option<&str>,
    ) -> Result<Opened, OpenError> {
        self.open(|d| rezzer_detect::open_file(file, path, name, &self.config.limits, d))
    }

    /// [`Pipeline::open_file`] with the format already detected for this very file (by
    /// [`Pipeline::detect_file`], on the same handle's file): the bytes are read and hashed,
    /// but not detected again. `None` detects as `open_file` does.
    pub fn open_file_detected(
        &self,
        file: File,
        path: &Path,
        name: Option<&str>,
        detected: Option<(FormatId, Detection)>,
    ) -> Result<Opened, OpenError> {
        self.open(|d| {
            let known = |n: &str, m: Option<&str>, b: &[u8]| match &detected {
                Some(found) => found.clone(),
                None => d(n, m, b),
            };
            rezzer_detect::open_file(file, path, name, &self.config.limits, &known)
        })
    }

    /// Detects the format of the open `file` with this pipeline's detector (a panic in it
    /// gives `Unknown`), without hashing it: see [`rezzer_detect::detect_file`]. For a caller
    /// that must know the format before it reads the file.
    pub fn detect_file(&self, file: &File, name: &str) -> std::io::Result<(FormatId, Detection)> {
        let detector = self.detector;
        let contained = |n: &str, m: Option<&str>, b: &[u8]| {
            panics::contained(|| detector(n, m, b)).unwrap_or_else(|panic| {
                let detection = Detection {
                    confidence: Confidence::Guess,
                    evidence: format!(
                        "detection stopped with an internal error: {}",
                        one_line(&panic)
                    ),
                };
                (FormatId::Unknown, detection)
            })
        };
        rezzer_detect::detect_file_with_detector(file, name, &contained)
    }

    /// Detects the format of `bytes` named `name` with this pipeline's detector (a panic in it
    /// gives `Unknown`), without building a source. For a caller that must know the format
    /// before it reads the bytes as a document, for example an archive inside an archive.
    pub fn detect_bytes(&self, name: &str, bytes: &[u8]) -> (FormatId, Detection) {
        let detector = self.detector;
        panics::contained(|| detector(name, None, bytes)).unwrap_or_else(|panic| {
            let detection = Detection {
                confidence: Confidence::Guess,
                evidence: format!(
                    "detection stopped with an internal error: {}",
                    one_line(&panic)
                ),
            };
            (FormatId::Unknown, detection)
        })
    }

    /// Opens and detects a file Rezzer unpacked itself (an archive member spilled to a
    /// temporary file), read as [`Pipeline::open_bytes`] reads bytes: `name` is the member's
    /// name, and neither the temporary path nor its file system facts reach the output. See
    /// [`rezzer_detect::open_unpacked`].
    pub fn open_unpacked(&self, file: File, name: &str) -> Result<Opened, OpenError> {
        self.open(|d| rezzer_detect::open_unpacked(file, name, &self.config.limits, d))
    }

    /// Opens and detects bytes already in memory (a member of an archive). `mime` is the type
    /// the sender declared and goes to the detector as a hint, as for [`Pipeline::run_bytes`];
    /// a type [`rezzer_detect::check_declared_mime`] refuses is dropped, as there. Folder files
    /// and archive members pass `None`. The HTML reader plan adds `Source.mime`;
    /// this argument then reaches it through the detector with no change here.
    pub fn open_bytes(
        &self,
        name: &str,
        bytes: Vec<u8>,
        mime: Option<&str>,
    ) -> Result<Opened, OpenError> {
        // A declared type that is not used is no hint either, as in `run_bytes`: the content
        // alone decides.
        let mime = mime.filter(|m| rezzer_detect::check_declared_mime(m).is_ok());
        self.open(|d| {
            rezzer_detect::from_bytes_with_detector(name, mime, bytes, &self.config.limits, d)
        })
    }

    /// Reads `opened` and writes its files into `out`, as a run with an output directory
    /// does: pictures are extracted, the cache is neither read nor written and a large
    /// document is split by the part size. `req.output_dir` is ignored; `out` is the handle,
    /// so a path swapped after it was opened changes nothing. A temporary file is made in
    /// `tmp` when given, else in the folder it writes. With `unit`, the main name is
    /// `unit.leaf` (its stem is [`folder_stem`] of it), `unit.resource` is the source as the
    /// same-source check sees it, and the unit keys and relations are rendered.
    ///
    /// Files are synced, folders are not: the caller calls [`Folder::sync`] on `out` (and on
    /// `tmp`, and on the sub folders of [`RunResult::written`]) when it needs it.
    pub fn run_into(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        unit: Option<UnitMeta>,
    ) -> RunResult {
        self.run_into_owning(opened, req, out, tmp, unit, Vec::new())
    }

    /// [`Pipeline::run_into`], where `owned` names paths in `out` (relative, `/`-joined: the
    /// main file, the JSON, the parts) that the caller knows Rezzer wrote for this unit, for
    /// example from a folder run's journal. Such a path that holds Rezzer's output for another
    /// source is replaced instead of refused: the unit is the same, its source moved (an
    /// archive member that became a file of a folder with the archive's name).
    pub fn run_into_owning(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        unit: Option<UnitMeta>,
        owned: Vec<String>,
    ) -> RunResult {
        self.run_source(
            &opened,
            req,
            Target {
                out: Some((out, tmp)),
                unit,
                owned,
                ..Target::default()
            },
        )
    }

    /// [`Pipeline::run_into_owning`] with `read` in place of the registry's reader (a caller
    /// that adds to the registry's document calls [`Pipeline::read_registered`] in it). The
    /// unit and the owned paths are as there; the cache is neither read nor written.
    #[allow(clippy::too_many_arguments)]
    pub fn run_into_owning_read(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        unit: Option<UnitMeta>,
        owned: Vec<String>,
        read: ReadFn<'_>,
    ) -> RunResult {
        self.run_source(
            &opened,
            req,
            Target {
                out: Some((out, tmp)),
                unit,
                owned,
                read: Some(read),
                ..Target::default()
            },
        )
    }

    /// [`Pipeline::run_into_owning`] with `read` in place of the registry's reader: the same
    /// budget, panic guard, enrichment, rendering, split and writing, and the same time cut.
    /// The main file is `<place.main_name>.md`, the bundle names come from [`folder_stem`] of
    /// `place.main_name`, and `place.owned` is as in `run_into_owning`. The cache is neither
    /// read nor written. A caller that collects data from inside `read` uses a `Mutex`.
    ///
    /// `read` gets every source, also an empty one; [`Pipeline::read_registered`] gives the
    /// pipeline's answer for it. A `place.main_name` (or a part of an owned path) that
    /// [`main_name`] would change is refused before anything is written: it is empty, a dot
    /// name, `index` or `log`, too long, or holds a separator or a control character.
    pub fn run_into_with(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        place: Place,
        read: ReadFn<'_>,
    ) -> RunResult {
        self.run_into_place(opened, req, out, tmp, place, read, None)
    }

    /// [`Pipeline::run_into_with`], where `check` sees the read and enriched document before
    /// anything is rendered or written. `Err(message)` writes nothing: the result is failed,
    /// with that message and the document. For a caller that names the output before the read
    /// and must make sure the read agrees with that name (a mail written at its key).
    #[allow(clippy::too_many_arguments)]
    pub fn run_into_checked(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        place: Place,
        read: ReadFn<'_>,
        check: CheckFn<'_>,
    ) -> RunResult {
        self.run_into_place(opened, req, out, tmp, place, read, Some(check))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_into_place(
        &self,
        opened: Opened,
        req: &Request,
        out: &Folder,
        tmp: Option<&Folder>,
        place: Place,
        read: ReadFn<'_>,
        check: Option<CheckFn<'_>>,
    ) -> RunResult {
        let plain = |name: &str| main_name(name) == name;
        let bad = std::iter::once(place.main_name.as_str())
            .chain(place.owned.iter().flat_map(|path| path.split('/')))
            .find(|name| !plain(name));
        if let Some(bad) = bad {
            return RunResult::failed(format!(
                "{} is not a usable output name: it is empty, a dot name, reserved, too long or holds a separator or a control character",
                one_line(bad)
            ));
        }
        self.run_source(
            &opened,
            req,
            Target {
                out: Some((out, tmp)),
                unit: None,
                owned: place.owned,
                main: Some(place.main_name),
                read: Some(read),
                check,
                refused: None,
            },
        )
    }

    /// [`Pipeline::run_into_with`] without an output folder: the pages are returned inline.
    /// `req.output_dir` is ignored: nothing is written.
    pub fn run_with(&self, opened: Opened, req: &Request, read: ReadFn<'_>) -> RunResult {
        let req = Request {
            output_dir: None,
            ..req.clone()
        };
        self.run_source(
            &opened,
            &req,
            Target {
                read: Some(read),
                ..Target::default()
            },
        )
    }

    /// What a run calls when it has no reader of its own: the reader for `src.format`, the
    /// answer for an empty file or the unsupported answer.
    pub fn read_registered(
        &self,
        src: &Source,
        opts: &ReadOptions,
        budget: &Budget,
    ) -> ReadOutcome {
        if src.format == FormatId::Empty {
            let mut document = Document::new(source_info(src));
            document.body.push(paragraph(EMPTY_TEXT));
            return ReadOutcome {
                document,
                completeness: Completeness::Complete,
                blobs: Vec::new(),
                targets: Vec::new(),
            };
        }
        match self.registry.for_format(src.format) {
            Some(reader) => reader.read(src, opts, budget),
            None => ReadOutcome {
                document: unsupported(src, self.registry.read_elsewhere(src.format)),
                completeness: Completeness::Partial,
                blobs: Vec::new(),
                targets: Vec::new(),
            },
        }
    }

    /// Reads bytes already in memory (an upload, a data: URI). `name` and `mime` (the type
    /// the sender declared) are detection hints only; see [`rezzer_detect::detect_with_hints`].
    pub fn run_bytes(
        &self,
        name: &str,
        bytes: Vec<u8>,
        mime: Option<&str>,
        req: &Request,
    ) -> RunResult {
        // A declared type that is not used is named, never applied: the caller's reason, else
        // the detector's own.
        let refused = req
            .refused_type
            .or_else(|| mime.and_then(|m| rezzer_detect::check_declared_mime(m).err()));
        // Only a type that is used reaches the detector: a refused type is no hint either, the
        // content alone decides.
        let mime = if refused.is_some() { None } else { mime };
        match self.open_bytes(name, bytes, mime) {
            Ok(opened) => self.run_source(
                &opened,
                req,
                Target {
                    refused,
                    ..Target::default()
                },
            ),
            Err(e) => RunResult::failed(e.to_string()),
        }
    }

    /// Opens and detects `path` without reading it.
    pub fn inspect(&self, path: &Path) -> Result<Inspection, OpenError> {
        let path = canonical_path(path);
        let src = self
            .open(|d| rezzer_detect::open_with_detector(&path, &self.config.limits, d))?
            .source;
        Ok(Inspection {
            reader: self
                .registry
                .for_format(src.format)
                .map(|r| r.id().to_string()),
            read_elsewhere: self.registry.read_elsewhere(src.format).map(str::to_string),
            name: src.name,
            format: src.format,
            detection: src.detection,
            size: src.size,
            sha256: src.sha256,
        })
    }

    /// Replaces the format detector, for tests of the panic containment. The default is
    /// [`rezzer_detect::detect_with_hints`].
    #[doc(hidden)]
    pub fn set_detector(&mut self, detector: DetectFn) {
        self.detector = detector;
    }

    /// Opens a source with panic capture around opening and around detection. A detection
    /// panic gives the source (hash and size are known) with format unknown and the message;
    /// an open error is returned as it is, any other panic as [`OpenError::Internal`].
    fn open(
        &self,
        open: impl FnOnce(&rezzer_detect::Detector<'_>) -> Result<Source, OpenError>,
    ) -> Result<Opened, OpenError> {
        let detect_panic: RefCell<Option<String>> = RefCell::new(None);
        let detector = self.detector;
        let detect = |name: &str, mime: Option<&str>, bytes: &[u8]| match panics::contained(|| {
            detector(name, mime, bytes)
        }) {
            Ok(found) => found,
            Err(panic) => {
                let message = format!(
                    "detection stopped with an internal error: {}",
                    one_line(&panic)
                );
                *detect_panic.borrow_mut() = Some(message.clone());
                let detection = Detection {
                    confidence: Confidence::Guess,
                    evidence: message,
                };
                (FormatId::Unknown, detection)
            }
        };
        match panics::contained(|| open(&detect)) {
            Ok(Ok(source)) => Ok(Opened {
                source,
                detect_panic: detect_panic.into_inner(),
            }),
            Ok(Err(e)) => Err(e),
            Err(panic) => Err(OpenError::Internal(format!(
                "opening the file stopped with an internal error: {}",
                one_line(&panic)
            ))),
        }
    }

    fn run_source(&self, opened: &Opened, req: &Request, target: Target<'_>) -> RunResult {
        let src = &opened.source;
        let detect_panic = opened.detect_panic.clone();
        let Target {
            out: handle,
            unit,
            owned,
            main: main_leaf,
            read: custom,
            check,
            refused,
        } = target;
        // A run into a handle reads as if `output_dir` were set.
        let writes = req.output_dir.is_some() || handle.is_some();
        // The request's or the config's: a config built in code is checked here too.
        let part_size = req.part_size.unwrap_or(self.config.limits.part_size);
        if writes && let Err(message) = rezzer_limits::check_part_size(part_size) {
            return RunResult::failed(message);
        }
        let (mut document, mut completeness, message, planned, time_cut) = match detect_panic {
            Some(message) => {
                let mut document = Document::new(source_info(src));
                document.losses.push(Loss {
                    location: "document".into(),
                    what: format!("the whole file: {message}"),
                    why: LossReason::Internal,
                    severity: Severity::Error,
                });
                (
                    document,
                    Completeness::Failed,
                    Some(message),
                    Vec::new(),
                    false,
                )
            }
            None => match self.document(
                src,
                req,
                writes,
                &stem_of(src, unit.as_ref(), main_leaf.as_deref()),
                custom,
            ) {
                Ok(found) => found,
                Err(message) => return RunResult::failed(message),
            },
        };
        // Added after the cache: the cached read keeps no note about this request's type.
        if let Some(refused) = refused {
            document.losses.push(Loss {
                location: "document".into(),
                what: format!(
                    "the declared type was not used: {}; the format was found without it and \
                     no charset parameter was applied",
                    refused.says()
                ),
                why: LossReason::Damaged,
                severity: Severity::Info,
            });
        }
        // The caller's check: a refused document is not rendered or written.
        if let Some(check) = check
            && let Err(message) = check(&document)
        {
            return RunResult {
                completeness: Completeness::Failed,
                document: Some(document),
                markdown_pages: Vec::new(),
                json: None,
                message: Some(message),
                parts: Vec::new(),
                main_file: None,
                written: Vec::new(),
                time_cut,
                write_error: None,
                held: false,
            };
        }
        // Sheet selection is a render option over the full read: the names come from it.
        let sheets = if req.sheets.is_empty() {
            None
        } else {
            match rezzer_render::resolve_sheets(&document, &req.sheets) {
                Ok(titles) => Some(titles),
                // A failed read keeps its own output and reason.
                Err(_) if completeness == Completeness::Failed => None,
                Err(e) => return RunResult::failed(e),
            }
        };
        let opts = RenderOptions {
            sections: req.sections.clone(),
            generated_at: generated_at(req),
            rezzer_version: VERSION.to_string(),
            archive_ref: None,
            math: req.math,
            table_style: req.table_style.unwrap_or(self.config.read.table_style),
            notes: req.notes.unwrap_or(self.config.read.notes),
            sheets,
            part: None,
            unit: unit.clone(),
            parts: None,
        };
        let page_tokens = self.config.limits.page_tokens;
        let stem = stem_of(src, unit.as_ref(), main_leaf.as_deref());
        let names = writes.then(|| {
            (
                main_leaf.clone().unwrap_or_else(|| {
                    unit.as_ref()
                        .map_or_else(|| main_name(&src.name), |u| u.leaf.clone())
                }),
                parts_folder(&stem),
            )
        });
        let render = |document: &Document, completeness: Completeness| {
            panics::contained(|| match &names {
                Some((main, folder)) => {
                    let main_file = format!("{main}.md");
                    let output = rezzer_render::render_output(
                        document,
                        completeness,
                        &opts,
                        part_size,
                        &main_file,
                        folder,
                    );
                    let pages = rezzer_render::paginate(&output.main, page_tokens);
                    (pages, output.parts, output.main)
                }
                None => {
                    let markdown = rezzer_render::render(document, completeness, &opts);
                    (
                        rezzer_render::paginate(&markdown, page_tokens),
                        Vec::new(),
                        String::new(),
                    )
                }
            })
            .map_err(|panic| {
                format!(
                    "rendering stopped with an internal error: {}",
                    one_line(&panic)
                )
            })
        };
        let json_of = |document: &Document| match req.output {
            OutputKind::Json => {
                Some(serde_json::to_string_pretty(document).expect("the model serializes"))
            }
            OutputKind::Markdown => None,
        };
        let mut rendered = render(&document, completeness);
        let mut main_file = None;
        let mut list = Vec::new();
        let mut write_error = None;
        if let (Some((main, folder)), Ok(first)) = (&names, &rendered) {
            // The source as the frontmatter's `resource` names it.
            let source = unit
                .as_ref()
                .and_then(|u| u.resource.clone())
                .or_else(|| document.source.path.clone())
                .unwrap_or_else(|| document.source.name.clone());
            let sha256 = document.source.sha256.clone();
            // Writes the rendered files; the paths are checked first.
            let write = |output: &Folder,
                         (_, parts, main_markdown): &Rendered,
                         json: Option<&str>,
                         tmp: Option<&Folder>,
                         list: &mut Vec<WrittenFile>| {
                let files = files::Files {
                    source: &source,
                    sha256: &sha256,
                    main,
                    folder,
                    main_markdown,
                    parts: parts
                        .iter()
                        .map(|p| (p.path.as_str(), p.markdown.as_str()))
                        .collect(),
                    json,
                    owned: &owned,
                };
                files::write_files(output, &files, tmp, list)
            };
            // A path held by anything but Rezzer's output for this source fails the run
            // before a picture is written.
            let check = files::Files {
                source: &source,
                sha256: &sha256,
                main,
                folder,
                main_markdown: "",
                parts: first.1.iter().map(|p| (p.path.as_str(), "")).collect(),
                json: (req.output == OutputKind::Json).then_some(""),
                owned: &owned,
            };
            // One handle of the output folder for the whole run: opened before the check and
            // made after it when missing, so a failed check makes no folder.
            let opened_here;
            let (output, dir, tmp): (Result<&Folder, String>, PathBuf, Option<&Folder>) =
                match handle {
                    Some((out, tmp)) => (
                        files::check_paths(Some(out), &check).map(|()| out),
                        out.path().to_path_buf(),
                        tmp,
                    ),
                    None => {
                        let dir = req.output_dir.clone().unwrap_or_default();
                        let cannot = |e: std::io::Error| {
                            format!(
                                "cannot write {}: {}",
                                dir.display(),
                                one_line(&e.to_string())
                            )
                        };
                        opened_here = Folder::open(&dir).map_err(cannot).and_then(|found| {
                            files::check_paths(found.as_ref(), &check)?;
                            found.map_or_else(|| Folder::create(&dir).map_err(cannot), Ok)
                        });
                        (opened_here.as_ref().map_err(String::clone), dir, None)
                    }
                };
            // A path held by something else stops this read before anything is written.
            let held = output.is_err();
            let mut outcome = output
                .as_ref()
                .map(drop)
                .map_err(|e| files::WriteFail::from(e.clone()));
            if let Ok(output) = output {
                let (written, lost, assets, os) =
                    files::write_assets(&mut document, planned, output, &stem, tmp, &mut list);
                write_error = os;
                if lost {
                    // A picture without a file: the Markdown says so.
                    completeness = at_most_partial(completeness);
                    rendered = render(&document, completeness);
                }
                outcome = match &rendered {
                    Ok(r) => write(output, r, json_of(&document).as_deref(), tmp, &mut list),
                    Err(e) => Err(e.clone().into()),
                };
                // A failed read keeps the old pictures.
                if outcome.is_ok()
                    && completeness != Completeness::Failed
                    && let Err(fail) = files::clean_assets(output, assets.as_ref(), &stem, &written)
                {
                    if fail.os && write_error.is_none() {
                        write_error = Some(fail.message.clone());
                    }
                    document.losses.push(Loss {
                        location: "assets".into(),
                        what: fail.message,
                        why: LossReason::Internal,
                        severity: Severity::Warning,
                    });
                    completeness = at_most_partial(completeness);
                    rendered = render(&document, completeness);
                    outcome = match &rendered {
                        Ok(r) => write(output, r, json_of(&document).as_deref(), tmp, &mut list),
                        Err(e) => Err(e.clone().into()),
                    };
                }
            }
            if let Err(fail) = outcome {
                if fail.os && write_error.is_none() {
                    write_error = Some(fail.message.clone());
                }
                let message = fail.message;
                // The read worked: its document (losses, pictures) stays in the result.
                return RunResult {
                    completeness: Completeness::Failed,
                    document: Some(document),
                    markdown_pages: Vec::new(),
                    json: None,
                    message: Some(message),
                    parts: Vec::new(),
                    main_file: None,
                    // What this read already placed in the folder.
                    written: std::mem::take(&mut list),
                    time_cut,
                    held: held && write_error.is_none(),
                    write_error,
                };
            }
            main_file = Some(dir.join(format!("{main}.md")));
        }
        let (markdown_pages, part_files, _) = match rendered {
            Ok(rendered) => rendered,
            Err(message) => {
                return RunResult {
                    completeness: Completeness::Failed,
                    document: Some(document),
                    markdown_pages: Vec::new(),
                    json: None,
                    message: Some(message),
                    parts: Vec::new(),
                    main_file: None,
                    written: list,
                    time_cut,
                    write_error,
                    held: false,
                };
            }
        };
        let json = json_of(&document);
        let parts = part_files
            .into_iter()
            .map(|p| PartInfo {
                path: p.path,
                title: p.title,
                location: p.location,
            })
            .collect();
        RunResult {
            completeness,
            document: Some(document),
            markdown_pages,
            json,
            message,
            parts,
            main_file,
            written: list,
            time_cut,
            write_error,
            held: false,
        }
    }

    /// The enriched document, from the cache or freshly read.
    /// With an output directory the pictures are planned, not written yet (see
    /// [`files::plan_assets`]). Fails only when a vision run cannot get its engine.
    fn document(
        &self,
        src: &Source,
        req: &Request,
        writes: bool,
        stem: &str,
        custom: Option<ReadFn<'_>>,
    ) -> Result<DocumentResult, String> {
        let reader = self
            .registry
            .for_format(src.format)
            .map(|r| (r.id(), r.version()));
        // A vision run is not cached: its readings depend on the model, and the vision cache
        // keeps them per call.
        let cache = self.cache.as_ref().filter(|_| {
            req.password.is_none()
                && !writes
                && !req.geometry
                && custom.is_none()
                && req.vision.is_none()
        });
        let key = cache.map(|_| cache::key(src, reader, &self.config, None));
        if let (Some(cache), Some(key)) = (cache, &key)
            && let Some((mut document, completeness)) = cache.get(key, src)
        {
            // The same bytes and name under another path: the facts of this source count.
            let fresh = source_info(src);
            document.source.path = fresh.path;
            document.source.modified = fresh.modified;
            document.source.created = fresh.created;
            document.source.downloaded_from = fresh.downloaded_from;
            document.source.file_tags = fresh.file_tags;
            document.source.detection = fresh.detection;
            return Ok((document, completeness, None, Vec::new(), false));
        }
        let (mut document, mut completeness, message, cacheable, blobs, time_cut, targets) =
            self.read(src, req, writes, custom);
        if let Some(selection) = &req.vision
            && completeness != Completeness::Failed
        {
            // A panic in the step (an engine, the merge) is a bug in Rezzer: the read stays
            // and the loss says so, as for the enrich passes.
            match panics::contained(|| self.see(&mut document, targets, selection, req)) {
                Ok(Ok(false)) => {}
                Ok(Ok(true)) => completeness = at_most_partial(completeness),
                Ok(Err(message)) => return Err(message),
                Err(panic) => {
                    document.losses.push(Loss {
                        location: "document".into(),
                        what: format!(
                            "the vision step stopped with an internal error: {}",
                            one_line(&panic)
                        ),
                        why: LossReason::Internal,
                        severity: Severity::Warning,
                    });
                    completeness = at_most_partial(completeness);
                }
            }
        }
        let enriched =
            panics::contained(|| rezzer_enrich::enrich(&mut document, &self.config.enrich));
        if let Err(panic) = enriched {
            // The document stays usable (a pass may have stopped half way); say so.
            document.losses.push(Loss {
                location: "document".into(),
                what: format!(
                    "enrichment (overview, language, anchor check) stopped with an internal error: {}",
                    one_line(&panic)
                ),
                why: LossReason::Internal,
                severity: Severity::Warning,
            });
            if completeness == Completeness::Complete {
                completeness = Completeness::Partial;
            }
        } else if cacheable && let (Some(cache), Some(key)) = (cache, &key) {
            cache.put(key, &document, completeness);
        }
        let mut planned = Vec::new();
        if writes {
            let before = document.losses.len();
            planned = files::plan_assets(&mut document, blobs, stem);
            // A picture that is not written makes the read partial; an Info loss about the
            // type of a file that is written does not (every byte is in a file).
            if document.losses[before..]
                .iter()
                .any(|l| l.severity > Severity::Info)
            {
                completeness = at_most_partial(completeness);
            }
        }
        Ok((document, completeness, message, planned, time_cut))
    }

    /// The vision step: the targets `selection` asks for read by the engine, their readings
    /// put into `document`. True when a target was not read. Fails when there is no service
    /// or it cannot give its engine.
    fn see(
        &self,
        document: &mut Document,
        targets: Vec<VisionTarget>,
        selection: &VisionSelection,
        req: &Request,
    ) -> Result<bool, String> {
        let Some(service) = &self.vision else {
            return Err(rezzer_vision::NOT_INSTALLED.to_string());
        };
        // A run that asks for every picture notes the ones the model has no part of.
        let targeted: Option<std::collections::HashSet<String>> = match selection {
            VisionSelection::Needs | VisionSelection::All => {
                Some(targets.iter().map(|t| t.id.clone()).collect())
            }
            VisionSelection::Ids(_) => None,
        };
        let note = |document: &mut Document| {
            if let Some(targeted) = &targeted {
                rezzer_vision::note_unreachable(document, targeted);
            }
        };
        let selected = rezzer_vision::select(targets, selection);
        if selected.read.is_empty() {
            // Nothing for the model: the install is checked, but no model is loaded, so a
            // file without pictures costs no load and no memory. No model ran, so none is named.
            service.check().map_err(|e| e.to_string())?;
            let report = rezzer_vision::StepReport {
                model: String::new(),
                outcomes: Vec::new(),
                skipped: selected.skipped,
                unknown: selected.unknown,
                needed: selected.needed,
            };
            let warned = rezzer_vision::apply(document, report);
            note(document);
            return Ok(warned);
        }
        let progress: ProgressFn = req.progress.clone().unwrap_or_else(|| Arc::new(|_| {}));
        // The read is done; the model calls (or the wait for another job) begin.
        progress(rezzer_vision::VisionProgress {
            progress: 0.0,
            total: selected.read.len(),
            message: rezzer_vision::READ_DONE.to_string(),
        });
        let opts = service.step_options(req.cancel.clone());
        // The model readings are cached per call unless caching is off. A run with a password
        // works on decrypted content, which is never cached.
        let cache = self.cache.as_ref().filter(|_| req.password.is_none());
        let readings = cache.map(Cache::vision);
        let report = service
            .run(&req.cancel, &progress, |engine| {
                rezzer_vision::run_step(selected, engine, &opts, readings.as_ref(), &progress)
            })
            .map_err(|e| e.to_string());
        // The step wrote entries of its own: keep the cache under its cap.
        if let Some(cache) = cache {
            cache.trim();
        }
        let report = report?;
        let warned = rezzer_vision::apply(document, report);
        note(document);
        Ok(warned)
    }

    /// Reads `src`. The fourth value says whether the result may be cached: not when a time
    /// stop cut the read short (the time limit, a reader's own share of it or a timeout of
    /// one call), because a time cut depends on the machine's load.
    fn read(
        &self,
        src: &Source,
        req: &Request,
        writes: bool,
        custom: Option<ReadFn<'_>>,
    ) -> ReadResult {
        let budget = Budget::with_clock(
            self.config.limits.clone(),
            req.cancel.clone(),
            self.clock.clone(),
        );
        let opts = ReadOptions {
            extract_assets: writes,
            password: req.password.clone(),
            geometry: req.geometry,
            vision: req.vision.clone(),
        };
        // The registry's reader, named in a panic message; none for a caller's function.
        let reader = match custom {
            Some(_) => None,
            None => self.registry.for_format(src.format),
        };
        let read = || match custom {
            Some(read) => read(src, &opts, &budget),
            None => self.read_registered(src, &opts, &budget),
        };
        match panics::contained(read) {
            Ok(outcome) => (
                outcome.document,
                outcome.completeness,
                None,
                !budget.time_stopped(),
                outcome.blobs,
                budget.time_stopped(),
                outcome.targets,
            ),
            Err(panic) => {
                let message = format!(
                    "the {}reader stopped with an internal error: {}",
                    reader.map_or_else(String::new, |r| format!("{} ", r.id())),
                    one_line(&panic)
                );
                let mut info = source_info(src);
                info.reader = reader.map(|r| ReaderInfo {
                    id: r.id().to_string(),
                    version: r.version().to_string(),
                });
                let mut document = Document::new(info);
                document.losses.push(Loss {
                    location: "document".into(),
                    what: format!("the whole file: {message}"),
                    why: LossReason::Internal,
                    severity: Severity::Error,
                });
                (
                    document,
                    Completeness::Failed,
                    Some(message),
                    false,
                    Vec::new(),
                    budget.time_stopped(),
                    Vec::new(),
                )
            }
        }
    }
}

/// Where a run writes besides the request's output directory: into a folder handle and its
/// temporary folder ([`Pipeline::run_into`]), with the unit it is. The default writes
/// nowhere extra.
#[derive(Default)]
struct Target<'a> {
    out: Option<(&'a Folder, Option<&'a Folder>)>,
    unit: Option<UnitMeta>,
    /// Paths in `out` the caller knows are Rezzer's (see [`Pipeline::run_into_owning`]).
    owned: Vec<String>,
    /// The main file's name without `.md`, instead of the unit's leaf or the source's name
    /// ([`Pipeline::run_into_with`]).
    main: Option<String>,
    /// The caller's read in place of the registry's reader.
    read: Option<ReadFn<'a>>,
    /// The caller's check of the document before anything is written
    /// ([`Pipeline::run_into_checked`]).
    check: Option<CheckFn<'a>>,
    /// Why the declared type of the bytes was not used ([`Pipeline::run_bytes`]): named in a
    /// note after the cache.
    refused: Option<MimeRefused>,
}

/// Where [`Pipeline::run_into_with`] writes: the main file is `<main_name>.md`, `owned` as in
/// [`Pipeline::run_into_owning`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub main_name: String,
    pub owned: Vec<String>,
}

/// A caller's read function, run in place of the registry's reader. `Sync`, so data it
/// collects goes into a `Mutex`.
pub type ReadFn<'a> = &'a (dyn Fn(&Source, &ReadOptions, &Budget) -> ReadOutcome + Sync);

/// A caller's check of a read's document before it is written ([`Pipeline::run_into_checked`]):
/// `Err(message)` writes nothing.
pub type CheckFn<'a> = &'a (dyn Fn(&Document) -> Result<(), String> + Sync);

/// The stem of the names a run writes: of the unit's leaf, else of the source's name.
fn stem_of(src: &Source, unit: Option<&UnitMeta>, main: Option<&str>) -> String {
    folder_stem(main.unwrap_or_else(|| unit.map_or(src.name.as_str(), |u| u.leaf.as_str())))
}

/// What a read gives: the document, its completeness, a failure message, whether the result
/// may be cached, the asset blobs, whether a time stop cut it (see [`RunResult::time_cut`]) and
/// the vision targets.
type ReadResult = (
    Document,
    Completeness,
    Option<String>,
    bool,
    Vec<Blob>,
    bool,
    Vec<VisionTarget>,
);

/// The enriched document, its completeness, a failure message, the pictures to write and
/// whether a time stop cut the read.
type DocumentResult = (
    Document,
    Completeness,
    Option<String>,
    Vec<files::Planned>,
    bool,
);

/// A complete result becomes partial; partial and failed stay.
fn at_most_partial(completeness: Completeness) -> Completeness {
    match completeness {
        Completeness::Complete => Completeness::Partial,
        other => other,
    }
}

/// The rendered pages, the part files and the whole main document.
type Rendered = (Vec<String>, Vec<rezzer_render::PartFile>, String);

/// The canonical absolute form of `path`, so the same file read from two working directories
/// has one `resource`. The directory is canonicalized and the file name kept: a symlink keeps
/// its own name (the name is a detection hint and shown as the title). On Windows the
/// verbatim prefix is removed where that is safe (see [`strip_verbatim`]). On any error the
/// path is returned as given.
pub fn canonical_path(path: &Path) -> PathBuf {
    let canonical = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => {
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            std::fs::canonicalize(parent).map(|p| p.join(name))
        }
        _ => std::fs::canonicalize(path),
    };
    canonical.map_or_else(|_| path.to_path_buf(), strip_verbatim)
}

/// `path` without the verbatim prefix that `fs::canonicalize` puts in front on Windows:
/// `\\?\C:\x` gives `C:\x` and `\\?\UNC\server\share\x` gives `\\server\share\x`, so a
/// `resource` reads as the user wrote it. Anything else is returned unchanged.
///
/// The prefix is removed only when the plain form names the same file: shorter than 260
/// UTF-16 units (Windows' `MAX_PATH` with its closing NUL, counted on the result), every
/// component non-empty (but for a trailing separator) and without `/`, none a device name
/// (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0` to `COM9`, `LPT0` to `LPT9`, also
/// with the superscript digits ¹ ² ³, in any case, with or without an extension or a `:`
/// suffix) and none ending in
/// `.` or a space (which also covers `.` and `..`). Otherwise the verbatim form is kept,
/// which stays a valid path. A path that is not valid Unicode (a lone UTF-16 surrogate on
/// Windows, bytes that are not UTF-8 on Unix) is returned unchanged.
///
/// The work is on the string only, so it gives the same answer on every OS; on Unix such a
/// path never comes from `fs::canonicalize`.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        let mut parts = rest.split('\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if server.is_empty() || share.is_empty() || !plain_components(rest) {
            return path;
        }
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
            return path;
        }
        if !plain_components(&rest[3..]) {
            return path;
        }
        rest.to_string()
    } else {
        return path;
    };
    if plain.encode_utf16().count() >= 260 {
        return path;
    }
    PathBuf::from(plain)
}

/// Whether the `\`-separated components keep their meaning without the verbatim prefix.
fn plain_components(rest: &str) -> bool {
    if rest.contains('/') {
        return false;
    }
    let rest = rest.strip_suffix('\\').unwrap_or(rest);
    if rest.is_empty() {
        return true;
    }
    rest.split('\\')
        .all(|c| !c.is_empty() && !c.ends_with('.') && !c.ends_with(' ') && !is_device_name(c))
}

/// Whether a path component names a Windows device: the part before the first `.` or `:`,
/// without trailing spaces, in any case.
fn is_device_name(component: &str) -> bool {
    let stem = component
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let number = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .map(|d| {
            let mut c = d.chars();
            (c.next(), c.next())
        });
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        number,
        Some((Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
    )
}

/// A document for a format without a reader or an unknown format: the source facts, one
/// paragraph and an unsupported loss. `elsewhere` is where a reader of this build reads the
/// format instead ([`Registry::read_elsewhere`]): the paragraph and the loss say that.
fn unsupported(src: &Source, elsewhere: Option<&str>) -> Document {
    let mut document = Document::new(source_info(src));
    let (text, what) = if src.format == FormatId::Unknown {
        (UNKNOWN_TEXT, "files of an unknown format".to_string())
    } else if let Some(why) = elsewhere {
        (why, why.to_string())
    } else {
        (
            NO_READER_TEXT,
            format!("{} files", rezzer_render::format_name(src.format)),
        )
    };
    document.body.push(paragraph(text));
    document.losses.push(Loss {
        location: "document".into(),
        what,
        why: LossReason::Unsupported,
        severity: Severity::Error,
    });
    document
}

fn paragraph(text: &str) -> Block {
    Block::paragraph(vec![Inline::plain(text)])
}

/// The request's time, else [`GENERATED_AT_ENV`], else now.
fn generated_at(req: &Request) -> String {
    req.generated_at
        .clone()
        .or_else(|| {
            std::env::var(GENERATED_AT_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .or_else(|| rezzer_detect::rfc3339(SystemTime::now()))
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// The folder under the output root that holds one document per mail, `mail/<key>.md`.
pub const MAIL_DIR: &str = "mail";
/// The folder under the output root that holds one document per attachment,
/// `attachment/<key>.md`.
pub const ATTACHMENT_DIR: &str = "attachment";
/// Output folder names that are refused: the import of an output folder strips a leading
/// permalink segment equal to the folder's name, so an output folder named like one of the
/// folders inside it would lose that segment.
pub const REFUSED_OUTPUT_NAMES: [&str; 2] = [MAIL_DIR, ATTACHMENT_DIR];

/// The one message that refuses the output folder `name` (as the caller shows it, a path or
/// a name) because it is named `mail` or `attachment`. One line: control characters in `name`
/// become spaces.
pub fn refused_output_message(name: &str) -> String {
    let shown: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!(
        "the output folder {shown} cannot be named mail or attachment: those names are kept \
         for the mails and attachments inside it; give another output folder"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(path: &str) -> PathBuf {
        strip_verbatim(PathBuf::from(path))
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        assert_eq!(strip(r"\\?\C:\x"), PathBuf::from(r"C:\x"));
        assert_eq!(strip(r"\\?\c:\a\b.txt"), PathBuf::from(r"c:\a\b.txt"));
        assert_eq!(strip(r"\\?\C:\"), PathBuf::from(r"C:\"));
        assert_eq!(
            strip(r"\\?\UNC\server\share\x"),
            PathBuf::from(r"\\server\share\x")
        );
        // Not verbatim: unchanged.
        assert_eq!(strip(r"C:\x"), PathBuf::from(r"C:\x"));
        assert_eq!(strip("/tmp/x"), PathBuf::from("/tmp/x"));
        assert_eq!(
            strip(r"\\server\share\x"),
            PathBuf::from(r"\\server\share\x")
        );
        // Kept with the prefix: the plain form would name another file or none.
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(strip(&long), PathBuf::from(&long));
        for kept in [
            r"\\?\C:\a\nul.txt",
            r"\\?\C:\a\NUL",
            r"\\?\C:\a\com1",
            r"\\?\C:\a\Lpt9.log",
            r"\\?\C:\a\x.",
            r"\\?\C:\a\x ",
            r"\\?\C:\a\..\b",
            r"\\?\C:\a\\b",
            r"\\?\C:\a/b",
            r"\\?\UNC\server",
            r"\\?\UNC\\share\x",
            r"\\?\Volume{0b1c}\x",
            r"\\?\C:",
        ] {
            assert_eq!(strip(kept), PathBuf::from(kept), "{kept}");
        }
        let superscript = "\\\\?\\C:\\a\\com\u{b9}.txt";
        assert_eq!(strip(superscript), PathBuf::from(superscript));
        for kept in [
            r"\\?\C:\a\com0",
            r"\\?\C:\a\LPT0.txt",
            r"\\?\C:\a\conin$",
            r"\\?\C:\a\CONOUT$.log",
            r"\\?\C:\a\nul:x",
            r"\\?\C:\a\con:",
            r"\\?\C:\a\aux :x",
        ] {
            assert_eq!(strip(kept), PathBuf::from(kept), "{kept}");
        }
        // Not device names.
        assert_eq!(strip(r"\\?\C:\a\com10"), PathBuf::from(r"C:\a\com10"));
        assert_eq!(strip(r"\\?\C:\a\conin"), PathBuf::from(r"C:\a\conin"));
        assert_eq!(strip(r"\\?\C:\a\x:nul"), PathBuf::from(r"C:\a\x:nul"));
        assert_eq!(strip(r"\\?\C:\a\nullx"), PathBuf::from(r"C:\a\nullx"));
        assert_eq!(strip(r"\\?\C:\a\con1.txt"), PathBuf::from(r"C:\a\con1.txt"));
    }

    #[test]
    fn verbatim_limit_counts_utf16_units_of_the_result() {
        // `C:\` and 256 more units: 259 units, one under the limit.
        let fits = format!(r"\\?\C:\{}", "a".repeat(256));
        assert_eq!(strip(&fits), PathBuf::from(&fits[4..]));
        let over = format!(r"\\?\C:\{}", "a".repeat(257));
        assert_eq!(strip(&over), PathBuf::from(&over));
        // U+1F600 is 2 UTF-16 units (4 UTF-8 bytes): 3 + 2 * 128 = 259 units.
        let wide = format!(r"\\?\C:\{}", "\u{1F600}".repeat(128));
        assert_eq!(strip(&wide), PathBuf::from(&wide[4..]));
        let wide_over = format!(r"\\?\C:\{}a", "\u{1F600}".repeat(128));
        assert_eq!(strip(&wide_over), PathBuf::from(&wide_over));
        // U+00E9 is 1 UTF-16 unit (2 UTF-8 bytes): 3 + 256 = 259 units.
        let accents = format!(r"\\?\C:\{}", "\u{e9}".repeat(256));
        assert_eq!(strip(&accents), PathBuf::from(&accents[4..]));
    }

    #[test]
    fn a_verbatim_path_that_is_not_unicode_is_kept() {
        let path = not_unicode();
        assert!(path.to_str().is_none());
        assert_eq!(strip_verbatim(path.clone()), path);
    }

    /// `\\?\C:\a` followed by bytes that are not UTF-8.
    #[cfg(unix)]
    fn not_unicode() -> PathBuf {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = br"\\?\C:\a".to_vec();
        bytes.push(0xff);
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    }

    /// `\\?\C:\a` followed by a lone UTF-16 surrogate.
    #[cfg(windows)]
    fn not_unicode() -> PathBuf {
        use std::os::windows::ffi::OsStringExt;
        let mut wide: Vec<u16> = r"\\?\C:\a".encode_utf16().collect();
        wide.push(0xd800);
        PathBuf::from(std::ffi::OsString::from_wide(&wide))
    }
}
