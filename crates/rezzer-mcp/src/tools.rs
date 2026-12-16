// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The work behind the tools, synchronous and free of MCP types: parameters in, an
//! [`Answer`] out. Bad input is an answer with status `failed` and a message that names
//! the rule, never an error.

mod file_uri;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rezzer_collection::{ConvertOptions, ConvertSource, ProgressCell, default_workers};
use rezzer_model::{Completeness, Confidence, FormatId, VisionSelection};
use rezzer_pipeline::{
    CancelToken, NoteLevel, OutputKind, OutputSection, Pipeline, ProgressFn, Request, RunResult,
    TableStyle,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub use file_uri::{FileData, parse_file_uri};

use crate::jobs::{JobStarted, JobStatus, Jobs, status_text};

/// Message for a `source` reference, until the source archive exists.
pub const SOURCE_NOT_AVAILABLE: &str = "The source archive is not available yet";
/// Message for an `mcp-file:` reference.
pub const MCP_FILE_NOT_SUPPORTED: &str = "mcp-file references are not supported yet";
/// Message when not exactly one input is given.
pub const EXACTLY_ONE_INPUT: &str = "Give exactly one of path, file or source";
/// The name of a ZIP archive sent inline without a name: its run folder is named after it.
pub const UPLOAD_NAME: &str = "upload.zip";

// Parameters of the `rez` tool, and the tool's input schema (the doc comment below is its
// description). The arguments are read by hand ([`RezParams::from_arguments`]) and
// leniently, so a wrong value or type becomes a failed result with structured content and a
// message, never a protocol error.
/// Read a file: give exactly one of path, file or source.
#[derive(Default, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct RezParams {
    /// Path of a local file, a folder or a ZIP archive, absolute or relative to the server's
    /// working directory. A folder or a ZIP archive needs output_dir: rez then starts a job
    /// that converts it into a folder of its own in output_dir and answers at once with the
    /// job_id. Follow the job with the job tool. A later rez of the same source into the same
    /// output_dir resumes a stopped run and converts only what changed. A folder that holds
    /// mail (a Maildir or Apple Mail store, mbox files) is a job too. One mbox file is a mail
    /// file: see output_dir.
    #[serde(default)]
    pub path: Option<String>,
    /// The file itself as a data: URI, for example
    /// `data:text/csv;name=budget.csv;base64,<data>`. The type and the name are optional;
    /// the name is percent-encoded. The file may be up to maxSize bytes (32 MiB by default);
    /// give a larger file by path. A plain ZIP archive (not an office file) sent this way with
    /// output_dir starts a job, as a ZIP archive given by path does; its run folder is named
    /// after the name in the URI, else upload.zip. Any other file sent with output_dir is
    /// read as one document and written there as for a path.
    #[serde(default)]
    #[schemars(extend("format" = "uri"))]
    pub file: Option<String>,
    /// A rezzer:// reference to a file in the source archive (not available yet).
    #[serde(default)]
    pub source: Option<String>,
    /// The page to return, starting at 1. Default 1. The result says how many pages there are.
    #[serde(default)]
    pub page: Option<i64>,
    /// Only these sections: overview, properties, content, logic, annotations, changes,
    /// embedded, not_read. Default all.
    #[serde(default)]
    pub sections: Option<Vec<String>>,
    /// Show formulas also as LaTeX math in the Logic section. Default true.
    #[serde(default)]
    #[schemars(extend("default" = true))]
    pub math: Option<bool>,
    /// `markdown` (default) or `json` (the document model, one page).
    #[serde(default)]
    #[schemars(schema_with = "format_schema", extend("default" = "markdown"))]
    pub format: Option<String>,
    #[allow(rustdoc::invalid_html_tags)]
    /// Absolute path of an existing directory. The Markdown is written there too, as
    /// <file name>.md. Some names get a short hash added. A document over part_size is
    /// written as <file name>.md plus parts in a folder next to it, <file name>.parts.
    /// Pictures (for example rendered PDF pages) go to a folder next to it,
    /// <file name>.assets, and the Markdown links to them. In these folder names every
    /// character other than A to Z, a to z, 0 to 9, '.', '_' and '-' becomes '_', and the
    /// name then gets a short hash: 'Q3 report.pdf' gives Q3_report.pdf-6f38fa03.parts.
    /// On Windows a character that Windows does not allow in a file name becomes '_' in all
    /// these names, and so does a device name like CON. The dots and spaces at the end of a
    /// name become '_' too. Such a name also gets a short hash.
    /// Older files that Rezzer wrote there and this read does not write are removed. Rezzer
    /// only replaces or removes files it wrote for the same source. Anything else in the way
    /// stops the read. This includes the output of another file with the same name and
    /// other content. It also includes a name that differs only in case, on a file system
    /// that ignores case. Without it nothing is written.
    /// A mail file (.eml, .emlx, mbox) given as path is not written like this: its mails go to
    /// output_dir/mail/<key>.md and their attachments to output_dir/attachment/<key>.md, the
    /// answer lists the mail files, and an output_dir named mail or attachment is refused. A
    /// mail given as file is read as any file: its attachments and forwarded mails are listed
    /// but not written, and nothing links to them.
    /// For a folder or a ZIP archive output_dir is required: the run folder is made in it,
    /// named after the source, and the answer names it as address. A plain ZIP archive sent
    /// as file with output_dir is converted as a job too.
    #[serde(default)]
    pub output_dir: Option<String>,
    /// Largest part in tokens when output_dir is set. A larger document is written as a main
    /// document plus parts, and the main document is returned. 0 writes one file. Default
    /// 10000.
    #[serde(default)]
    #[schemars(range(min = 0), extend("default" = 10000))]
    pub part_size: Option<i64>,
    /// The password of an encrypted file. It is never stored or cached.
    #[serde(default)]
    pub password: Option<String>,
    /// How sheet tables are written: `table` (default) as Markdown tables, or `records` as
    /// one list item per row with the column header of each value. Markdown only: `json`
    /// gives the full model.
    #[serde(default)]
    #[schemars(schema_with = "table_style_schema", extend("default" = "table"))]
    pub table_style: Option<String>,
    /// Which notes the Markdown shows: `full`, `brief` or `none`. Default from the config
    /// file, else `brief`. Markdown only: `json` gives every note.
    #[serde(default)]
    #[schemars(schema_with = "notes_schema", extend("default" = "brief"))]
    pub notes: Option<String>,
    /// Only these sheets, by name or by position as `#1`, `#2` and so on. Default all.
    /// Markdown only: `json` gives all sheets.
    #[serde(default)]
    pub sheets: Option<Vec<String>>,
    /// For a folder or a ZIP archive: also convert files and folders whose name starts with
    /// '.'. Default false: they are listed as not read.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub include_hidden: Option<bool>,
    /// Addresses of your own mailbox, to tell sent mail from received mail. Used for a mail
    /// file (.eml, .emlx, mbox) given as path. Default: the config key
    /// mail.account_addresses. An empty list means none.
    #[serde(default)]
    pub account_addresses: Option<Vec<String>>,
    /// Read these parts with the local vision model: `needs`, `all` or a list of IDs. Read by
    /// hand ([`RezParams::from_arguments`]); the schema property is added only while the model
    /// is installed (see [`crate::vision::vision_property`]).
    #[serde(skip)]
    #[schemars(skip)]
    pub vision: Option<VisionSelection>,
}

fn table_style_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "description": "How sheet tables are written: `table` (default) as Markdown tables, or `records` as one list item per row with the column header of each value.",
        "type": "string",
        "enum": ["table", "records"],
        "default": "table",
    })
}

fn notes_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "description": "Which notes the Markdown shows. Notes cost tokens, and many only say how something was read. `full` shows all notes. `brief` (default) leaves those out and keeps the notes that touch a value or say that something is missing. Where it leaves out rows of \"Not read\", one line there says how many. `none` shows no notes and says so in one line where it leaves something out.",
        "type": "string",
        "enum": ["full", "brief", "none"],
        "default": "brief",
    })
}

fn format_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "description": "`markdown` (default) or `json` (the document model, one page).",
        "type": "string",
        "enum": ["markdown", "json"],
        "default": "markdown",
    })
}

// Debug hides the password.
impl std::fmt::Debug for RezParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RezParams")
            .field("path", &self.path)
            .field("file", &self.file.as_ref().map(|_| "<data>"))
            .field("source", &self.source)
            .field("page", &self.page)
            .field("sections", &self.sections)
            .field("math", &self.math)
            .field("format", &self.format)
            .field("output_dir", &self.output_dir)
            .field("part_size", &self.part_size)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("table_style", &self.table_style)
            .field("notes", &self.notes)
            .field("sheets", &self.sheets)
            .field("include_hidden", &self.include_hidden)
            // Only the count: the addresses are never shown.
            .field(
                "account_addresses",
                &self.account_addresses.as_ref().map(Vec::len),
            )
            .field("vision", &self.vision)
            .finish()
    }
}

impl RezParams {
    /// Reads the tool arguments. A missing or null field is absent. `page` takes an integer,
    /// an integral number (`2.0`) or a numeric string (`"2"`); unknown keys are ignored.
    pub fn from_arguments(mut args: Map<String, Value>) -> Result<RezParams, String> {
        let page = match take(&mut args, "page") {
            None => None,
            Some(value) => Some(integer(&value).ok_or_else(|| {
                format!(
                    "page must be an integer (1 or higher), not {}",
                    shown(&value)
                )
            })?),
        };
        let sections = match take(&mut args, "sections") {
            None => None,
            Some(Value::Array(items)) => Some(
                items
                    .into_iter()
                    .map(|item| match item {
                        Value::String(name) => Ok(name),
                        other => Err(format!(
                            "sections must be a list of section names, but it holds {}",
                            shown(&other)
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(other) => {
                return Err(format!(
                    "sections must be a list of section names, not {}",
                    shown(&other)
                ));
            }
        };
        let sheets = match take(&mut args, "sheets") {
            None => None,
            Some(Value::Array(items)) => Some(
                items
                    .into_iter()
                    .map(|item| match item {
                        Value::String(name) => Ok(name),
                        other => Err(format!(
                            "sheets must be a list of sheet names, but it holds {}",
                            shown(&other)
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(other) => {
                return Err(format!(
                    "sheets must be a list of sheet names, not {}",
                    shown(&other)
                ));
            }
        };
        // The error names the key and the type only, never a value: they are addresses.
        let account_addresses = match take(&mut args, "account_addresses") {
            None => None,
            Some(Value::Array(items)) => Some(
                items
                    .into_iter()
                    .map(|item| match item {
                        Value::String(address) => Ok(address),
                        _ => Err("account_addresses must be a list of strings".to_string()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => return Err("account_addresses must be a list of strings".to_string()),
        };
        let part_size = match take(&mut args, "part_size") {
            None => None,
            Some(value) => Some(integer(&value).filter(|n| *n >= 0).ok_or_else(|| {
                format!(
                    "part_size must be an integer (0 or higher), not {}",
                    shown(&value)
                )
            })?),
        };
        let math = boolean(&mut args, "math")?;
        let include_hidden = boolean(&mut args, "include_hidden")?;
        let vision = match take(&mut args, "vision") {
            None => None,
            Some(value) => Some(vision_selection(value)?),
        };
        Ok(RezParams {
            path: string(&mut args, "path")?,
            file: string(&mut args, "file")?,
            source: string(&mut args, "source")?,
            page,
            sections,
            math,
            format: string(&mut args, "format")?,
            output_dir: string(&mut args, "output_dir")?,
            part_size,
            password: string(&mut args, "password")?,
            table_style: string(&mut args, "table_style")?,
            notes: string(&mut args, "notes")?,
            sheets,
            include_hidden,
            account_addresses,
            vision,
        })
    }
}

/// The rule for the `vision` value, as a failed result says it.
pub const VISION_RULE: &str = "vision must be needs, all or a list of IDs";

/// The `vision` value: `needs`, `all` or a non-empty list of non-empty ID strings.
fn vision_selection(value: Value) -> Result<VisionSelection, String> {
    match value {
        Value::String(s) if s.trim() == "needs" => Ok(VisionSelection::Needs),
        Value::String(s) if s.trim() == "all" => Ok(VisionSelection::All),
        Value::Array(items) if !items.is_empty() => items
            .into_iter()
            .map(|item| match item {
                Value::String(id) if !id.trim().is_empty() => Ok(id.trim().to_string()),
                other => Err(format!(
                    "{VISION_RULE}, but the list holds {}",
                    shown(&other)
                )),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(VisionSelection::Ids),
        other => Err(format!("{VISION_RULE}, not {}", shown(&other))),
    }
}

// Parameters of the `inspect` tool, and its input schema.
/// Inspect a local file.
#[derive(Debug, Default, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct InspectParams {
    /// Path of a local file, absolute or relative to the server's working directory.
    #[serde(default)]
    pub path: Option<String>,
}

impl InspectParams {
    /// Reads the tool arguments, like [`RezParams::from_arguments`].
    pub fn from_arguments(mut args: Map<String, Value>) -> Result<InspectParams, String> {
        Ok(InspectParams {
            path: string(&mut args, "path")?,
        })
    }
}

/// The value of `key`, with null as absent. The value is moved out, never copied.
pub(crate) fn take(args: &mut Map<String, Value>, key: &str) -> Option<Value> {
    args.remove(key).filter(|value| !value.is_null())
}

/// A boolean from `true`, `false` or the strings `"true"` and `"false"`.
fn boolean(args: &mut Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match take(args, key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(b)),
        Some(Value::String(s)) if s.trim() == "true" => Ok(Some(true)),
        Some(Value::String(s)) if s.trim() == "false" => Ok(Some(false)),
        Some(other) => Err(format!(
            "{key} must be true or false, not {}",
            shown(&other)
        )),
    }
}

pub(crate) fn string(args: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match take(args, key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        // The value of a password is never echoed.
        Some(_) if key == "password" => Err("password must be a string".to_string()),
        Some(other) => Err(format!("{key} must be a string, not {}", shown(&other))),
    }
}

/// An integer from a JSON integer, an integral number or a numeric string. Values beyond
/// the i64 range saturate (a page that large does not exist anyway).
pub(crate) fn integer(value: &Value) -> Option<i64> {
    fn from_f64(f: f64) -> Option<i64> {
        // `as` saturates, which is what a page number wants.
        (f.is_finite() && f.fract() == 0.0).then_some(f as i64)
    }
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|_| i64::MAX))
            .or_else(|| n.as_f64().and_then(from_f64)),
        Value::String(s) => {
            let s = s.trim();
            s.parse::<i64>()
                .ok()
                .or_else(|| s.parse::<f64>().ok().and_then(from_f64))
        }
        _ => None,
    }
}

/// A short description of a wrong value for a message: its JSON type, and the value when
/// it is short.
pub(crate) fn shown(value: &Value) -> String {
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    };
    let text = value.to_string();
    if text.chars().count() <= 40 && !matches!(value, Value::Array(_) | Value::Object(_)) {
        format!("{kind} ({text})")
    } else {
        kind.to_string()
    }
}

/// What a tool call returns: the text block, the structured content (a JSON object) and
/// whether the call failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub text: String,
    pub structured: Value,
    pub failed: bool,
}

/// The `rez` tool. `cancel` stops a running read at its next budget check (and a vision job
/// at its next model call or token); `progress` gets the progress of a vision run. A folder or
/// a ZIP archive starts a job in `jobs` instead; the job has a cancel of its own.
pub fn rez(
    pipeline: &Arc<Pipeline>,
    jobs: &Jobs,
    args: Map<String, Value>,
    cancel: CancelToken,
    progress: Option<ProgressFn>,
) -> Answer {
    match RezParams::from_arguments(args) {
        Ok(params) => rez_with(pipeline, jobs, params, cancel, progress),
        Err(message) => rez_failed(message),
    }
}

/// The `rez` tool with its arguments read.
pub fn rez_with(
    pipeline: &Arc<Pipeline>,
    jobs: &Jobs,
    mut params: RezParams,
    cancel: CancelToken,
    progress: Option<ProgressFn>,
) -> Answer {
    let inputs = [&params.path, &params.file, &params.source]
        .iter()
        .filter(|input| input.is_some())
        .count();
    if inputs != 1 {
        return rez_failed(EXACTLY_ONE_INPUT.to_string());
    }
    let container = params.path.as_deref().and_then(container_kind);
    // A file sent inline with output_dir is decoded here, once: a plain ZIP archive (detected
    // as the engine and `container_kind` detect it) is converted as a job (Q12); any other
    // file, an office file too, is read as one document and written as a bundle, as before.
    let mut inline = None;
    if params.output_dir.is_some()
        && let Some(file) = params.file.take()
    {
        match parse_file_uri(file, pipeline.config().limits.inline_bytes()) {
            Ok(data) => inline = Some(data),
            Err(message) => return rez_failed(message),
        }
    }
    let inline_zip = inline
        .as_ref()
        .is_some_and(|d| rezzer_detect::detect(&d.name, &d.bytes).0 == FormatId::Zip);
    if container.is_none() && !inline_zip && params.include_hidden == Some(true) {
        return rez_failed("include_hidden applies to a folder or a ZIP archive only".to_string());
    }
    if inline_zip && params.page.is_some() {
        return rez_failed(
            "page does not apply to a ZIP archive sent with output_dir: use overview, list and \
             read once it is converted"
                .to_string(),
        );
    }
    if let (Some(kind), Some(path)) = (container, &params.path) {
        if params.output_dir.is_none() {
            return rez_failed(format!(
                "{path} is {}: give output_dir to convert it, then use overview, list and read",
                kind.noun()
            ));
        }
        if params.page.is_some() {
            return rez_failed(format!(
                "page does not apply to {}: use overview, list and read once it is converted",
                kind.noun()
            ));
        }
    }
    // A job outlives the call, and the vision step reports to the call: a job runs without it.
    if (container.is_some() || inline_zip) && params.vision.is_some() {
        return rez_failed(
            "vision applies to one file, not to a folder or a ZIP archive that is converted as a \
             job"
            .to_string(),
        );
    }
    let output = match params.format.as_deref().map(str::trim) {
        None | Some("markdown") => OutputKind::Markdown,
        Some("json") => OutputKind::Json,
        Some(other) => {
            return rez_failed(format!("format must be markdown or json, not {other:?}"));
        }
    };
    let page = match params.page {
        None => 1,
        Some(n) if n >= 1 => usize::try_from(n).unwrap_or(usize::MAX),
        Some(n) => return rez_failed(format!("page must be 1 or higher, not {n}")),
    };
    let sections = match params.sections.take() {
        None => None,
        Some(names) => match names
            .iter()
            .map(|name| name.parse::<OutputSection>())
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(sections) => Some(sections),
            Err(message) => return rez_failed(message),
        },
    };
    let table_style = match params.table_style.as_deref() {
        None => None,
        Some(text) => match text.parse::<TableStyle>() {
            Ok(style) => Some(style),
            Err(e) => return rez_failed(format!("table_style: {e}")),
        },
    };
    let notes = match params.notes.as_deref() {
        None => None,
        Some(text) => match text.parse::<NoteLevel>() {
            Ok(level) => Some(level),
            Err(e) => return rez_failed(format!("notes: {e}")),
        },
    };
    let output_dir = match params.output_dir.take() {
        None => None,
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if !dir.is_absolute() || !dir.is_dir() {
                return rez_failed(
                    "output_dir must be an absolute path of an existing directory".to_string(),
                );
            }
            Some(dir)
        }
    };
    let part_size = match params.part_size {
        None => None,
        Some(_) if output_dir.is_none() => {
            return rez_failed("part_size needs output_dir".to_string());
        }
        Some(n) => {
            let n = usize::try_from(n).unwrap_or(usize::MAX);
            if let Err(message) = rezzer_pipeline::check_part_size(n) {
                return rez_failed(message);
            }
            Some(n)
        }
    };
    let mut request = Request {
        output,
        sections,
        math: params.math.unwrap_or(true),
        password: params.password.take(),
        output_dir,
        part_size,
        cancel,
        table_style,
        notes,
        sheets: params.sheets.take().unwrap_or_default(),
        account_addresses: params.account_addresses.take(),
        vision: params.vision.take(),
        progress,
        ..Request::default()
    };
    let job_source = match (container, &params.path) {
        (Some(_), Some(path)) => Some((ConvertSource::Path(PathBuf::from(path)), path.clone())),
        _ if inline_zip => inline.take().map(|data| {
            let name = if data.named {
                data.name
            } else {
                UPLOAD_NAME.to_string()
            };
            let label = format!("{name} (sent inline)");
            let source = ConvertSource::Bytes {
                name,
                bytes: data.bytes,
            };
            (source, label)
        }),
        _ => None,
    };
    if let Some((source, label)) = job_source
        && let Some(output) = request.output_dir.take()
    {
        // The job outlives this call: it gets a cancel of its own, which `job` and the end
        // of the connection set.
        request.cancel = CancelToken::default();
        let opts = ConvertOptions {
            source,
            output,
            request,
            workers: default_workers(),
            include_hidden: params.include_hidden.unwrap_or(false),
            progress: Arc::new(ProgressCell::new()),
            hooks: Default::default(),
        };
        let output_dir = opts.output.to_string_lossy().into_owned();
        return match jobs.start(Arc::clone(pipeline), opts) {
            Ok(started) => job_started(&label, &output_dir, started),
            Err(e) => rez_failed(e.to_string()),
        };
    }
    // A mail given by path gets the mail layout; a mail sent as file is read as any file.
    #[cfg(feature = "mail")]
    if let Some(path) = &params.path
        && rezzer_mail::is_mail_file(pipeline, Path::new(path))
    {
        return rez_mail(pipeline, Path::new(path), request, output, page);
    }
    #[cfg(feature = "mail")]
    let inline_mail = inline.as_ref().is_some_and(|d| {
        matches!(
            rezzer_detect::detect(&d.name, &d.bytes).0,
            FormatId::Eml | FormatId::Emlx | FormatId::Mbox
        )
    });
    #[cfg(not(feature = "mail"))]
    let inline_mail = false;
    let result = if let Some(path) = &params.path {
        // Never a request: the page is given as a file or as bytes.
        if rezzer_pipeline::is_web_address(path.trim_start().as_bytes()) {
            return rez_failed(rezzer_pipeline::NO_FETCH_TEXT.to_string());
        }
        pipeline.run_path(Path::new(path), &request)
    } else if let Some(data) = inline {
        run_file_data(pipeline, data, request)
    } else if let Some(file) = params.file.take() {
        let max = pipeline.config().limits.inline_bytes();
        // The encoded text is consumed here, so it is gone before the pipeline runs.
        match parse_file_uri(file, max) {
            Ok(data) => run_file_data(pipeline, data, request),
            Err(message) => return rez_failed(message),
        }
    } else {
        return rez_failed(SOURCE_NOT_AVAILABLE.to_string());
    };
    let mut answer = rez_answer(result, output, page);
    if inline_mail {
        answer.text.push_str(&format!("\n\n{MAIL_AS_FILE}\n"));
        if let Some(object) = answer.structured.as_object_mut() {
            let message = match object.get("message").and_then(Value::as_str) {
                Some(message) => format!("{message} {MAIL_AS_FILE}"),
                None => MAIL_AS_FILE.to_string(),
            };
            object.insert("message".to_string(), Value::String(message));
        }
    }
    answer
}

/// The line added to the answer for a mail sent as file with output_dir.
const MAIL_AS_FILE: &str =
    "a mail given as file is not written in the mail layout: give it as path";

/// Reads the bytes of a `file` input with its name, its declared type and why the `data:`
/// parser dropped a type: the one place a `FileData` becomes a run, so every branch names a
/// dropped type in its note.
fn run_file_data(pipeline: &Pipeline, data: FileData, request: Request) -> RunResult {
    let request = Request {
        refused_type: data.refused,
        ..request
    };
    pipeline.run_bytes(&data.name, data.bytes, data.mime.as_deref(), &request)
}

/// A mail file given by path. With output_dir it is written into the mail layout and the
/// answer names each `mail/<key>.md`; without it the mail is read with its attachments as
/// sections (or as the mail's own model for format json).
#[cfg(feature = "mail")]
fn rez_mail(
    pipeline: &Pipeline,
    path: &Path,
    mut request: Request,
    output: OutputKind,
    page: usize,
) -> Answer {
    let Some(dir) = request.output_dir.take() else {
        let merge = output == OutputKind::Markdown;
        let result =
            rezzer_mail::read_inline_for(pipeline, path, &request, merge, rezzer_mail::Caller::Mcp);
        return rez_answer(result, output, page);
    };
    let report = match rezzer_mail::convert_file(pipeline, path, &request, &dir) {
        Ok(report) => report,
        Err(e) => return rez_failed(e.to_string()),
    };
    let mut text = String::new();
    for key in &report.mails {
        text.push_str(&format!("mail/{key}.md\n"));
    }
    if let Some(message) = &report.message {
        text = format!("{message}\n{text}");
    }
    let main_file = report
        .mails
        .first()
        .map(|key| dir.join("mail").join(format!("{key}.md")))
        .map(|p| p.to_string_lossy().into_owned());
    let structured = RezOutput {
        status: status(report.completeness),
        page: None,
        pages: 0,
        format: None,
        sha256: None,
        losses: usize::try_from(report.losses).unwrap_or(usize::MAX),
        assets: report.assets,
        needs_vision: report.needs_vision.clone(),
        vision_read: Vec::new(),
        vision_failed: Vec::new(),
        message: report.message.clone(),
        parts: Vec::new(),
        main_file,
        job_id: None,
        output_dir: Some(dir.to_string_lossy().into_owned()),
        address: None,
    };
    Answer {
        text,
        structured: to_value(&structured),
        failed: report.completeness == Completeness::Failed,
    }
}

/// What a `path` names that `rez` converts as a job, not as one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Folder,
    Zip,
}

impl Container {
    fn noun(self) -> &'static str {
        match self {
            Container::Folder => "a folder",
            Container::Zip => "a ZIP archive",
        }
    }
}

/// The first bytes of a ZIP archive: a local file header, or the end record of an empty
/// archive.
const ZIP_HEADS: [&[u8; 4]; 2] = [b"PK\x03\x04", b"PK\x05\x06"];

/// Whether `path` is a folder or a file detected as a plain ZIP archive by its content (an
/// office file, an EPUB and the like are ZIP files too, but detect as their own format and
/// stay one document). Only a file that starts like a ZIP archive is detected, since
/// detection reads up to 64 MiB of it. Anything that cannot be opened is no container: the
/// file read then says why.
fn container_kind(path: &str) -> Option<Container> {
    let path = Path::new(path);
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_dir() {
        return Some(Container::Folder);
    }
    if !meta.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 4];
    std::io::Read::read_exact(&mut file, &mut head).ok()?;
    if !ZIP_HEADS.contains(&&head) {
        return None;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (format, _) = rezzer_detect::detect_file(&file, &name).ok()?;
    (format == FormatId::Zip).then_some(Container::Zip)
}

/// The answer of a `rez` that started a job.
fn job_started(path: &str, output_dir: &str, started: JobStarted) -> Answer {
    let JobStarted { id, address } = started;
    let text = format!(
        "Started {id}: converting {path} into {address} in {output_dir}. Call job with job_id \
         {id} to follow it (wait_seconds up to 50); once it is done, use overview, list and \
         read.\n"
    );
    let structured = RezOutput {
        status: "started",
        page: None,
        pages: 0,
        format: None,
        sha256: None,
        losses: 0,
        assets: 0,
        needs_vision: Vec::new(),
        vision_read: Vec::new(),
        vision_failed: Vec::new(),
        message: None,
        parts: Vec::new(),
        main_file: None,
        job_id: Some(id),
        output_dir: Some(output_dir.to_string()),
        address: Some(address),
    };
    Answer {
        text,
        structured: to_value(&structured),
        failed: false,
    }
}

/// The structured content of a `rez` result. Also the tool's output schema.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RezOutput {
    /// complete, partial or failed; started when a folder or a ZIP archive became a job.
    #[schemars(extend("enum" = ["complete", "partial", "failed", "started"]))]
    pub status: &'static str,
    /// The page in the text, starting at 1; null when there is none.
    pub page: Option<usize>,
    /// How many pages the result has; 0 when nothing could be read.
    pub pages: usize,
    /// The detected format of the file, for example csv; null when nothing could be read.
    pub format: Option<String>,
    /// SHA-256 of the file, lowercase hex; null when nothing could be read.
    pub sha256: Option<String>,
    /// How many parts of the file could not be read fully.
    pub losses: usize,
    /// How many pictures the file has (extracted or not).
    pub assets: usize,
    /// Ids of the pictures Rezzer cannot interpret, for the calling agent to look at, and of
    /// the pictures of text it kept as laid out (`page-N-region-K`). With `output_dir` they
    /// are files in the bundle. A mail read with `path` and `output_dir` gives the path of each
    /// written picture relative to output_dir (`mail/<key>.assets/mail-2.gif`) instead of its
    /// id: the mails of one mbox file reuse the same picture ids, so an id alone would not say
    /// which mail's picture it is.
    pub needs_vision: Vec<String>,
    /// Ids of the pictures and pages the local vision model read in this call (`page-3`,
    /// `page-3-pic-1`): an id is read when every part of it in the file that needs vision was
    /// read in this call, so one part read on its own leaves its page out. A picture named by
    /// its own id counts even when it needs no vision. A table or figure Rezzer read itself is
    /// no picture: its reading adds no id here. A mail read with `path` and `output_dir` lists
    /// none: its readings are in the mail and attachment files.
    pub vision_read: Vec<String>,
    /// The parts the local vision model could not read in this call, with the reason. The id
    /// is the picture or page, or a part of a page (`page-3/table-1`); each id can be asked
    /// for again in `vision`. A mail read with `path` and `output_dir` lists none: see the mail
    /// and attachment files.
    pub vision_failed: Vec<RezVisionFailure>,
    /// Why the call failed or what went wrong, in one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The parts written next to the main document, in order, with their paths relative to
    /// output_dir. Empty when the document is one file or nothing was written.
    pub parts: Vec<RezPart>,
    /// Absolute path of the main document written to output_dir; null without output_dir.
    pub main_file: Option<String>,
    /// The job that converts a folder or a ZIP archive (status started). Follow it with the
    /// job tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    /// The output folder the job writes into (status started), or the folder a mail file was
    /// written into (the mail layout: mail/<key>.md and attachment/<key>.md lie in it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    /// The job's run address: the name of its run folder in output_dir (status started).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

/// A part the vision model could not read, in the `rez` structured content.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RezVisionFailure {
    /// The picture or page (`page-3-pic-1`), or a part of a page (`page-3/table-1`).
    pub id: String,
    /// Why it was not read, for example that the model call ran past its time limit.
    pub reason: String,
}

/// One part file in the `rez` structured content.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RezPart {
    /// Relative to output_dir, for example `report.pdf.parts/introduction.md`.
    pub path: String,
    /// The part's title.
    pub title: String,
    /// Where the part lies in the document, for example `pages 12 to 20`.
    pub location: String,
}

/// The parts and the main file of a run, for [`RezOutput`].
fn written(result: &RunResult) -> (Vec<RezPart>, Option<String>) {
    let parts = result
        .parts
        .iter()
        .map(|p| RezPart {
            path: p.path.clone(),
            title: p.title.clone(),
            location: p.location.clone(),
        })
        .collect();
    let main_file = result
        .main_file
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    (parts, main_file)
}

/// The answer for a run: the requested page (or the JSON), else the reason it failed.
fn rez_answer(result: RunResult, output: OutputKind, page: usize) -> Answer {
    let Some(document) = &result.document else {
        return rez_failed(
            result
                .message
                .unwrap_or_else(|| "The file could not be read".to_string()),
        );
    };
    let rendered = match output {
        OutputKind::Json => result.json.is_some(),
        OutputKind::Markdown => !result.markdown_pages.is_empty(),
    };
    if !rendered {
        // Nothing to show, as after a render panic: the pipeline's reason is the answer.
        let message = result
            .message
            .clone()
            .unwrap_or_else(|| "The file was read, but no output came out of it".to_string());
        let (parts, main_file) = written(&result);
        let structured = RezOutput {
            status: "failed",
            page: None,
            pages: 0,
            format: Some(rezzer_render::format_name(document.source.format)),
            sha256: Some(document.source.sha256.clone()),
            losses: document.losses.len(),
            assets: pictures(document),
            needs_vision: needs_vision(document),
            vision_read: vision_read(document),
            vision_failed: vision_failed(document),
            message: Some(message.clone()),
            parts,
            main_file,
            job_id: None,
            output_dir: None,
            address: None,
        };
        return Answer {
            text: message,
            structured: to_value(&structured),
            failed: true,
        };
    }
    let (text, pages) = match (output, &result.json) {
        (OutputKind::Json, Some(json)) => (Some(json.clone()), 1),
        _ => {
            let pages = result.markdown_pages.len();
            let text = page
                .checked_sub(1)
                .and_then(|i| result.markdown_pages.get(i))
                .map(|markdown| with_paging_line(markdown, page, pages, "rez"));
            (text, pages)
        }
    };
    let (parts, main_file) = written(&result);
    let mut structured = RezOutput {
        status: status(result.completeness),
        page: Some(page),
        pages,
        format: Some(rezzer_render::format_name(document.source.format)),
        sha256: Some(document.source.sha256.clone()),
        losses: document.losses.len(),
        assets: pictures(document),
        needs_vision: needs_vision(document),
        vision_read: vision_read(document),
        vision_failed: vision_failed(document),
        message: result.message.clone(),
        parts,
        main_file,
        job_id: None,
        output_dir: None,
        address: None,
    };
    let Some(text) = text.filter(|_| page <= pages) else {
        let noun = if pages == 1 { "page" } else { "pages" };
        let message = format!("page {page} does not exist: the output has {pages} {noun}");
        structured.status = "failed";
        structured.page = None;
        structured.message = Some(message.clone());
        return Answer {
            text: message,
            structured: to_value(&structured),
            failed: true,
        };
    };
    Answer {
        text,
        structured: to_value(&structured),
        failed: result.completeness == Completeness::Failed,
    }
}

/// The Markdown page, unchanged, then for a result of several pages a blank line and one
/// line that says which page this is and how to get the next one from the tool `tool`.
pub(crate) fn with_paging_line(markdown: &str, page: usize, pages: usize, tool: &str) -> String {
    if pages <= 1 {
        return markdown.to_string();
    }
    let mut text = markdown.to_string();
    if !text.ends_with("\n\n") {
        text.push_str(if text.ends_with('\n') { "\n" } else { "\n\n" });
    }
    if page < pages {
        text.push_str(&format!(
            "Page {page} of {pages}. Call {tool} again with page: {} for the next page.\n",
            page + 1
        ));
    } else {
        text.push_str(&format!("Page {pages} of {pages}.\n"));
    }
    text
}

/// A failed `rez` answer without a document: the message is the text.
pub fn rez_failed(message: String) -> Answer {
    let structured = RezOutput {
        status: "failed",
        page: None,
        pages: 0,
        format: None,
        sha256: None,
        losses: 0,
        assets: 0,
        needs_vision: Vec::new(),
        vision_read: Vec::new(),
        vision_failed: Vec::new(),
        message: Some(message.clone()),
        parts: Vec::new(),
        main_file: None,
        job_id: None,
        output_dir: None,
        address: None,
    };
    Answer {
        structured: to_value(&structured),
        text: message,
        failed: true,
    }
}

/// How many pictures the file has: a picture that shows a block of the text (a region kept
/// as laid out) is none of the file's.
fn pictures(document: &rezzer_model::Document) -> usize {
    document.assets.iter().filter(|a| a.shows.is_none()).count()
}

fn needs_vision(document: &rezzer_model::Document) -> Vec<String> {
    document
        .assets
        .iter()
        .filter(|a| a.needs_vision)
        .map(|a| a.id.clone())
        .collect()
}

fn vision_read(document: &rezzer_model::Document) -> Vec<String> {
    document
        .vision
        .as_ref()
        .map(|v| v.read.clone())
        .unwrap_or_default()
}

fn vision_failed(document: &rezzer_model::Document) -> Vec<RezVisionFailure> {
    document
        .vision
        .iter()
        .flat_map(|v| &v.failed)
        .map(|f| RezVisionFailure {
            id: f.id.clone(),
            reason: f.reason.clone(),
        })
        .collect()
}

fn to_value(output: &RezOutput) -> Value {
    serde_json::to_value(output).expect("the rez output serializes")
}

fn status(completeness: Completeness) -> &'static str {
    match completeness {
        Completeness::Complete => "complete",
        Completeness::Partial => "partial",
        Completeness::Failed => "failed",
    }
}

/// The `inspect` tool.
pub fn inspect(pipeline: &Pipeline, args: Map<String, Value>) -> Answer {
    let params = match InspectParams::from_arguments(args) {
        Ok(params) => params,
        Err(message) => return simple_failed(message),
    };
    let Some(path) = params.path else {
        return simple_failed("inspect needs a path".to_string());
    };
    // Never a request: as for `rez`, a web address is answered with how to give the page.
    if rezzer_pipeline::is_web_address(path.trim_start().as_bytes()) {
        return simple_failed(rezzer_pipeline::NO_FETCH_TEXT.to_string());
    }
    let info = match pipeline.inspect(Path::new(&path)) {
        Ok(info) => info,
        Err(e) => return simple_failed(e.to_string()),
    };
    let format = rezzer_render::format_name(info.format);
    let confidence = match info.detection.confidence {
        Confidence::Certain => "certain",
        Confidence::Likely => "likely",
        Confidence::Guess => "guess",
    };
    let text = format!(
        "name: {}\nformat: {format}\nconfidence: {confidence}\nevidence: {}\nsize: {} bytes\nsha256: {}\nreader: {}\n",
        info.name,
        info.detection.evidence,
        info.size,
        info.sha256,
        match (&info.reader, &info.read_elsewhere) {
            (Some(reader), _) => reader.clone(),
            (None, Some(why)) => format!("none ({why})"),
            (None, None) => "none (this build cannot read the format)".to_string(),
        },
    );
    Answer {
        text,
        structured: serde_json::to_value(&info).expect("an inspection serializes"),
        failed: false,
    }
}

/// The `formats` tool.
pub fn formats(pipeline: &Pipeline) -> Answer {
    let rows: Vec<(String, &str, &str)> = pipeline
        .registry()
        .list()
        .into_iter()
        .map(|(format, reader, version)| (rezzer_render::format_name(format), reader, version))
        .collect();
    let text = if rows.is_empty() {
        "This build has no readers.\n".to_string()
    } else {
        rows.iter()
            .map(|(format, reader, version)| format!("{format}: read by {reader} {version}\n"))
            .collect()
    };
    let list: Vec<Value> = rows
        .iter()
        .map(|(format, reader, version)| {
            json!({ "format": format, "reader": reader, "version": version })
        })
        .collect();
    Answer {
        text,
        structured: json!({ "formats": list }),
        failed: false,
    }
}

// Parameters of the `job` tool, and its input schema. Read by hand and leniently, like
// [`RezParams`].
/// Report on a job that rez started, wait for it or cancel it.
#[derive(Debug, Default, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct JobParams {
    /// The job_id that rez returned.
    #[serde(default)]
    pub job_id: Option<String>,
    /// Ask the job to stop. It finishes or cuts the files in work and stores its state, so a
    /// later rez of the same source into the same output_dir resumes it. Default false.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub cancel: Option<bool>,
    /// Wait up to this many seconds (0 to 50) for the job to end before answering. Default 0.
    /// With a progress token the wait sends progress notifications.
    #[serde(default)]
    #[schemars(range(min = 0, max = 50), extend("default" = 0))]
    pub wait_seconds: Option<i64>,
}

/// The longest wait a `job` call may ask for, in seconds: below the usual client timeout of
/// 60 s, so the answer comes before the client gives up.
pub const MAX_WAIT_SECONDS: i64 = 50;

/// A checked `job` call: the id, whether to cancel and how many seconds to wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobCall {
    pub id: String,
    pub cancel: bool,
    pub wait_seconds: u64,
}

impl JobParams {
    /// Reads and checks the tool arguments.
    pub fn from_arguments(mut args: Map<String, Value>) -> Result<JobCall, String> {
        let wait_seconds = match take(&mut args, "wait_seconds") {
            None => 0,
            Some(value) => integer(&value)
                .filter(|n| (0..=MAX_WAIT_SECONDS).contains(n))
                .ok_or_else(|| {
                    format!(
                        "wait_seconds must be an integer from 0 to {MAX_WAIT_SECONDS}, not {}",
                        shown(&value)
                    )
                })?,
        };
        let cancel = boolean(&mut args, "cancel")?.unwrap_or(false);
        let id = string(&mut args, "job_id")?.ok_or_else(|| "job needs a job_id".to_string())?;
        Ok(JobCall {
            id,
            cancel,
            wait_seconds: u64::try_from(wait_seconds).unwrap_or(0),
        })
    }
}

/// The answer for an id the server never gave.
pub fn unknown_job(id: &str) -> Answer {
    simple_failed(format!(
        "There is no job {id:?}: job ids come from rez and last as long as the server"
    ))
}

/// The answer of a `job` call: the state, and the job's state object as structured content.
/// `cancel_asked` is true when this call asked the job to stop.
pub fn job_answer(status: &JobStatus, cancel_asked: bool) -> Answer {
    let mut text = status_text(status);
    if cancel_asked && !status.is_over() {
        text.push_str(&format!(
            "The job was asked to stop and still runs. Call job with job_id {} and \
             wait_seconds until its state is cancelled before you start the same source \
             again.\n",
            status.id
        ));
    }
    Answer {
        text,
        structured: serde_json::to_value(status).expect("a job status serializes"),
        failed: false,
    }
}

/// A failed answer for the tools without pages.
pub fn simple_failed(message: String) -> Answer {
    Answer {
        structured: json!({ "status": "failed", "message": message }),
        text: message,
        failed: true,
    }
}

#[cfg(test)]
mod tests;
