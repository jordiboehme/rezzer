// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The tools `overview`, `list` and `read` over a converted collection: thin wrappers over
//! [`rezzer_collection::Nav`], as the CLI commands are. They never read the output folder
//! themselves. The output folder is opened again for each call, so a long lived server sees
//! runs that were made or went on after it started, and a running run shows what is done so
//! far.
//!
//! The text of an answer is the Markdown page; the structured content holds the metadata of
//! the page (as for `rez`, the page itself is only in the text) or the fields of the list,
//! and is an object of the same shape when the call fails.

use std::path::Path;

use rezzer_collection::{ListPage, Nav, Paged, journal_cut_note};
use rezzer_pipeline::Pipeline;
use rmcp::handler::server::common::schema_for_type;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::tools::{Answer, integer, shown, string, take, with_paging_line};

// Parameters of the tools `overview`, `list` and `read`, and their input schema. Read by hand
// and leniently, like the parameters of `rez`.
/// Look at a converted collection in an output folder.
#[derive(Debug, Default, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct NavParams {
    /// Absolute path of the output folder that rez was given as output_dir for a folder or a
    /// ZIP archive. Required.
    #[serde(default)]
    pub output_dir: Option<String>,
    /// The address in the output folder: the run (the address that rez and job name), then
    /// the folders and the file below it, separated by '/', for example `docs/specs/a.pdf`.
    /// The addresses come from list. Default for overview and list: the run, or the list of
    /// runs when the output folder holds more than one. Required for read.
    #[serde(default)]
    pub address: Option<String>,
    /// The page to return, starting at 1. Default 1. The result says how many pages there are.
    #[serde(default)]
    #[schemars(range(min = 1), extend("default" = 1))]
    pub page: Option<i64>,
}

/// The input schema of a navigation tool: [`NavParams`] with `output_dir` marked required,
/// and for `read` the address too. The arguments are still read leniently, so a call that
/// leaves one out gets a failed result with a message, not a protocol error.
pub fn input_schema(read: bool) -> Map<String, Value> {
    let mut schema = schema_for_type::<NavParams>().as_ref().clone();
    let mut required = vec![Value::from("output_dir")];
    if read {
        required.push(Value::from("address"));
    }
    schema.insert("required".to_string(), Value::Array(required));
    schema
}

/// A checked navigation call.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NavCall {
    output_dir: String,
    address: Option<String>,
    page: usize,
}

impl NavParams {
    /// Reads and checks the tool arguments: output_dir must be an absolute path, page an
    /// integer of 1 or higher.
    fn from_arguments(mut args: Map<String, Value>) -> Result<NavCall, String> {
        let page = match take(&mut args, "page") {
            None => 1,
            Some(value) => integer(&value)
                .filter(|n| *n >= 1)
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
                .ok_or_else(|| {
                    format!(
                        "page must be an integer (1 or higher), not {}",
                        shown(&value)
                    )
                })?,
        };
        let address = string(&mut args, "address")?;
        let output_dir = string(&mut args, "output_dir")?
            .ok_or_else(|| "give output_dir: the output folder of a converted run".to_string())?;
        if !Path::new(&output_dir).is_absolute() {
            return Err(format!(
                "output_dir must be an absolute path, not {output_dir:?}"
            ));
        }
        Ok(NavCall {
            output_dir,
            address,
            page,
        })
    }
}

/// The structured content of `overview` and `read`, and their output schema.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NavPage {
    /// ok, or failed with a message.
    #[schemars(extend("enum" = ["ok", "failed"]))]
    pub status: &'static str,
    /// Why the call failed, in one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The address of the page: the level of an overview, or the file or part read. Empty
    /// for the list of runs; as given when the call failed.
    pub address: String,
    /// The page in the text, starting at 1; null when the call failed.
    pub page: Option<usize>,
    /// How many pages the text has; 0 when the call failed.
    pub pages: usize,
    /// True when the run's journal was not read to its end: an overview counted from it may
    /// be short, and the text says so.
    pub journal_cut: bool,
}

/// One child in the structured content of `list`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NavItem {
    /// The child's address, for overview, list or read.
    pub address: String,
    /// run, level, unit or part.
    pub kind: String,
    /// The child's name.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its date, when known.
    pub date: Option<String>,
    /// How many parts of it could not be read fully.
    pub losses: u64,
}

/// The structured content of `list`, and its output schema.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NavList {
    /// ok, or failed with a message.
    #[schemars(extend("enum" = ["ok", "failed"]))]
    pub status: &'static str,
    /// Why the call failed, in one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The address listed. Empty for the list of runs; as given when the call failed.
    pub address: String,
    /// The page of children, starting at 1; null when the call failed.
    pub page: Option<usize>,
    /// How many pages of children there are; 0 when the call failed.
    pub pages: usize,
    /// How many children the address has on all pages.
    pub total: u64,
    /// The children on this page, in address order.
    pub items: Vec<NavItem>,
    /// True when the run's journal has more entries than its run says it may hold (at least
    /// max_container_entries): the rest was not read, so children may be missing from the list.
    pub journal_cut: bool,
    /// How many journal entries were skipped because they name a path that is not safe.
    pub entries_skipped: u64,
    /// When the address counts something that was not read: the address of the run's first
    /// not-read page, which says what and why. Read it with read.
    pub not_read: Option<String>,
}

/// Which page tool answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTool {
    Overview,
    Read,
}

impl PageTool {
    fn name(self) -> &'static str {
        match self {
            PageTool::Overview => "overview",
            PageTool::Read => "read",
        }
    }
}

/// Opens the output folder for one call. A live overview is stamped with the time it is
/// made in this call: [`rezzer_pipeline::GENERATED_AT_ENV`], else now (`Nav::open_at` with
/// no time of its own).
fn open(pipeline: &Pipeline, call: &NavCall) -> Result<Nav, String> {
    Nav::open_at(Path::new(&call.output_dir), &pipeline.config().limits, None)
        .map_err(|e| e.to_string())
}

/// The tools `overview` and `read`.
pub fn page(pipeline: &Pipeline, tool: PageTool, args: Map<String, Value>) -> Answer {
    let given = given_address(&args);
    let call = match NavParams::from_arguments(args) {
        Ok(call) => call,
        Err(message) => return page_failed(given, message),
    };
    let paged = open(pipeline, &call).and_then(|nav| {
        match tool {
            PageTool::Overview => nav.overview(call.address.as_deref(), call.page),
            PageTool::Read => match call.address.as_deref() {
                Some(address) => nav.read(address, call.page),
                None => {
                    return Err(
                        "read needs an address: list the output folder to see the addresses"
                            .to_string(),
                    );
                }
            },
        }
        .map_err(|e| e.to_string())
    });
    match paged {
        Ok(paged) => page_answer(paged, tool),
        Err(message) => page_failed(given, message),
    }
}

/// The address as given, for a failed answer.
fn given_address(args: &Map<String, Value>) -> String {
    args.get("address")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn page_answer(paged: Paged, tool: PageTool) -> Answer {
    let mut text = with_paging_line(&paged.markdown, paged.page, paged.pages, tool.name());
    if paged.journal_cut {
        text.push_str(&journal_cut_note());
    }
    // The page goes into the text only.
    let structured = NavPage {
        status: "ok",
        message: None,
        address: paged.address,
        page: Some(paged.page),
        pages: paged.pages,
        journal_cut: paged.journal_cut,
    };
    Answer {
        text,
        structured: serde_json::to_value(&structured).expect("a page serializes"),
        failed: false,
    }
}

fn page_failed(address: String, message: String) -> Answer {
    let structured = NavPage {
        status: "failed",
        message: Some(message.clone()),
        address,
        page: None,
        pages: 0,
        journal_cut: false,
    };
    Answer {
        text: message,
        structured: serde_json::to_value(&structured).expect("a page serializes"),
        failed: true,
    }
}

/// The tool `list`.
pub fn list(pipeline: &Pipeline, args: Map<String, Value>) -> Answer {
    let given = given_address(&args);
    let call = match NavParams::from_arguments(args) {
        Ok(call) => call,
        Err(message) => return list_failed(given, message),
    };
    let listed = open(pipeline, &call).and_then(|nav| {
        nav.list(call.address.as_deref(), call.page)
            .map_err(|e| e.to_string())
    });
    match listed {
        Ok(listed) => list_answer(listed),
        Err(message) => list_failed(given, message),
    }
}

fn list_answer(listed: ListPage) -> Answer {
    let mut text = listed.to_markdown();
    if listed.page < listed.pages {
        text.push_str(&format!(
            "\nCall list again with page: {} for the next page.\n",
            listed.page + 1
        ));
    }
    let structured = NavList {
        status: "ok",
        message: None,
        address: listed.address,
        page: Some(listed.page),
        pages: listed.pages,
        total: listed.total,
        items: listed
            .items
            .into_iter()
            .map(|i| NavItem {
                address: i.address,
                kind: i.kind,
                name: i.name,
                size: i.size,
                date: i.date,
                losses: i.losses,
            })
            .collect(),
        journal_cut: listed.journal_cut,
        entries_skipped: listed.entries_skipped,
        not_read: listed.not_read,
    };
    Answer {
        text,
        structured: serde_json::to_value(&structured).expect("a list serializes"),
        failed: false,
    }
}

fn list_failed(address: String, message: String) -> Answer {
    let structured = NavList {
        status: "failed",
        message: Some(message.clone()),
        address,
        page: None,
        pages: 0,
        total: 0,
        items: Vec::new(),
        journal_cut: false,
        entries_skipped: 0,
        not_read: None,
    };
    Answer {
        text: message,
        structured: serde_json::to_value(&structured).expect("a list serializes"),
        failed: true,
    }
}
