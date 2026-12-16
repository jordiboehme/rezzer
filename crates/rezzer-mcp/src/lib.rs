// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rezzer's MCP server: the tools `rez`, `job`, `overview`, `list`, `read`, `inspect` and
//! `formats` on top of the [`Pipeline`], served on stdio by `rezzer mcp`.
//!
//! Every call that runs answers with one text block (the page, the JSON or the message) and
//! a structured object. Bad input is a result with status `failed` and `isError` set, never
//! a protocol error. Only a message longer than the transport reads (see
//! [`transport::max_message_bytes`]) gets a JSON-RPC error, since it is not read. The
//! pipeline is synchronous and runs on tokio's blocking pool. A cancel from the client, or
//! the end of the connection, stops a running read at its next budget check. Nothing but the
//! protocol goes to stdout.
//!
//! A folder or a ZIP archive given to `rez` with `output_dir` becomes a job (see [`jobs`]):
//! it runs on a thread of its own after the call has answered, and `job` reports on it. The
//! end of the connection stops every job; a later run on the same output resumes it. A ZIP
//! archive may also come inline as a `file` data URI with `output_dir`. The converted
//! collection is read with `overview`, `list` and `read` (see [`nav_tools`]), also while its
//! job runs.

pub mod jobs;
pub mod nav_tools;
pub mod tools;
pub mod transport;

use std::sync::Arc;
use std::time::Duration;

use rezzer_collection::Progress;
use rezzer_pipeline::CancelToken;
use rezzer_pipeline::Pipeline;
use rmcp::handler::server::common::schema_for_type;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, JsonObject, ProgressNotificationParam,
    ProgressToken, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, ServerInitializeError};
use rmcp::transport::IntoTransport;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::jobs::Jobs;
use crate::nav_tools::{NavList, NavPage, PageTool};
use crate::tools::{Answer, InspectParams, JobParams, RezParams};

/// The server's name in the handshake.
pub const SERVER_NAME: &str = "rezzer";

/// What the server tells a connecting agent.
pub const INSTRUCTIONS: &str = "Rezzer reads files and returns their knowledge as Markdown \
with OKF frontmatter: structure, metadata, formulas, comments and what could not be read. \
Call rez with a local path. Long results come in pages. A folder or a ZIP archive needs \
output_dir: rez then starts a job that converts it into that folder, and job follows it. \
Read the result with overview, list and read, each with the same output_dir; they work \
while the job runs too and show what is done so far.";

/// How long one step of a `job` wait is: the progress is looked at once a step.
const WAIT_STEP: Duration = Duration::from_secs(1);

/// How long the end of the server waits for its stopped jobs to store their state. A stop
/// takes effect at the next budget check of the units in work, which readers make often; a
/// reader that misses its checks for longer is left, and its run stays marked as running,
/// which the next run on the same output reads as a crashed run and resumes.
const JOBS_STOP_WITHIN: Duration = Duration::from_secs(10);

/// The MCP server. Cheap to clone; the pipeline is shared.
#[derive(Clone)]
pub struct RezzerServer {
    pipeline: Arc<Pipeline>,
    tool_router: ToolRouter<Self>,
    /// Set to true when the connection is over; running reads then stop.
    stop: Arc<watch::Sender<bool>>,
    /// The folder and ZIP jobs `rez` started.
    jobs: Arc<Jobs>,
}

#[tool_router]
impl RezzerServer {
    pub fn new(pipeline: Arc<Pipeline>) -> Self {
        let mut tool_router = Self::tool_router();
        let max_inline_bytes = pipeline.config().limits.inline_bytes();
        if let Some(route) = tool_router.map.get_mut("rez") {
            route.attr.input_schema = Arc::new(rez_input_schema(max_inline_bytes));
        }
        if let Some(route) = tool_router.map.get_mut("inspect") {
            route.attr.input_schema = schema_for_type::<InspectParams>();
        }
        if let Some(route) = tool_router.map.get_mut("job") {
            route.attr.input_schema = schema_for_type::<JobParams>();
        }
        for name in ["overview", "list", "read"] {
            if let Some(route) = tool_router.map.get_mut(name) {
                route.attr.input_schema = Arc::new(nav_tools::input_schema(name == "read"));
            }
        }
        RezzerServer {
            pipeline,
            tool_router,
            stop: Arc::new(watch::channel(false).0),
            jobs: Arc::new(Jobs::new()),
        }
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<tools::RezOutput>(),
        description = "Read a file and return it as Markdown with frontmatter. Give exactly one of path (a local file, or a folder or ZIP archive to convert as a job), file (a data: URI; a plain ZIP archive sent this way with output_dir is converted as a job too) or source. Optional: page (starting at 1), sections (a list of section names), math (false leaves out the LaTeX form of formulas), format (markdown or json), table_style (table or records: one list item per row), notes (full, brief or none; brief, the default, leaves out notes that only say how something was read and keeps those that touch a value or say that something is missing; none shows no notes and says so in one line where it leaves something out) and sheets (sheet names or positions such as #2). The result says the status, the page count, the format, the SHA-256 and how many parts could not be read. A result of several pages ends with a line that names the next page. HTML pages come with their page chrome after the main content, under Outside the main content, and with their forms and entities in later sections; sections: [\"content\"] leaves out those later sections and keeps the chrome."
    )]
    async fn rez(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let cancel = CancelToken::default();
        let watcher = self.cancel_on_end(&context, cancel.clone());
        let jobs = Arc::clone(&self.jobs);
        let result = self
            .blocking(move |p| tools::rez(p, &jobs, args, cancel))
            .await;
        watcher.abort();
        Ok(result)
    }

    #[tool(
        description = "Report on a job that rez started for a folder or a ZIP archive: its state (running, done, failed or cancelled), its output_dir and address, its progress and, once it is over, its summary (with the mails, attachments and copies when the run folder holds mail). Input: job_id. Optional: wait_seconds (0 to 50, default 0) waits for the job to end before answering, with progress notifications when the call has a progress token; cancel (true) asks the job to stop, and a later rez of the same source into the same output_dir resumes it. Once a job is done, use overview, list and read on its output."
    )]
    async fn job(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let call = match JobParams::from_arguments(args) {
            Ok(call) => call,
            Err(message) => return Ok(into_result(tools::simple_failed(message))),
        };
        if call.cancel && !self.jobs.cancel(&call.id) {
            return Ok(into_result(tools::unknown_job(&call.id)));
        }
        let Some(mut status) = self.jobs.status(&call.id) else {
            return Ok(into_result(tools::unknown_job(&call.id)));
        };
        let token = context.meta.get_progress_token();
        if let Some(token) = &token {
            notify(&context, token, &status.progress).await;
        }
        // MCP wants the progress value to grow with each notification: one is sent when the
        // units done grew, not on a change of the phase alone.
        let mut last_done = status.progress.done;
        let mut stop = self.stop.subscribe();
        for _ in 0..call.wait_seconds {
            if status.is_over() {
                break;
            }
            tokio::select! {
                () = tokio::time::sleep(WAIT_STEP) => {}
                () = context.ct.cancelled() => break,
                _ = stop.wait_for(|stopped| *stopped) => break,
            }
            status = match self.jobs.status(&call.id) {
                Some(now) => now,
                None => break,
            };
            if let Some(token) = &token
                && status.progress.done > last_done
            {
                last_done = status.progress.done;
                notify(&context, token, &status.progress).await;
            }
        }
        Ok(into_result(tools::job_answer(&status, call.cancel)))
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<NavPage>(),
        description = "Show the overview of a converted collection: counted facts about a level (the run or a folder in it), its files and what could not be read. Input: output_dir (the absolute path rez was given for a folder or a ZIP archive). Optional: address (a level from list; default the run, or the list of runs when output_dir holds more than one) and page (starting at 1). While the job still runs, the overview says so and counts what is done so far. A long overview comes in pages, and the text names the next page."
    )]
    async fn overview(&self, args: JsonObject) -> Result<CallToolResult, ErrorData> {
        Ok(self
            .blocking(move |p| nav_tools::page(p, PageTool::Overview, args))
            .await)
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<NavList>(),
        description = "List the children of an address in a converted collection, 100 to a page: the files and folders of a level, or the parts of a long file. Each item has its address, kind (run, level, unit or part), name, size, date and losses. Input: output_dir (the absolute path rez was given for a folder or a ZIP archive). Optional: address (default the run, or the list of runs when output_dir holds more than one) and page (starting at 1). The result has the total count and the number of pages, and says when the run's journal was cut at the entry limit."
    )]
    async fn list(&self, args: JsonObject) -> Result<CallToolResult, ErrorData> {
        Ok(self.blocking(move |p| nav_tools::list(p, args)).await)
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<NavPage>(),
        description = "Read one converted file (or one part of a long file) of a collection as Markdown with frontmatter. Input: output_dir (the absolute path rez was given for a folder or a ZIP archive) and address (from list). Optional: page (starting at 1). A long file comes in pages, and the text names the next page."
    )]
    async fn read(&self, args: JsonObject) -> Result<CallToolResult, ErrorData> {
        Ok(self
            .blocking(move |p| nav_tools::page(p, PageTool::Read, args))
            .await)
    }

    #[tool(
        description = "Show the detected format of a local file, the detection evidence, its size, its SHA-256 and the reader that would read it, without reading it. Input: path."
    )]
    async fn inspect(&self, args: JsonObject) -> Result<CallToolResult, ErrorData> {
        Ok(self.blocking(move |p| tools::inspect(p, args)).await)
    }

    #[tool(
        description = "List the formats this build can read, with the reader and its version for each. No input."
    )]
    async fn formats(&self) -> Result<CallToolResult, ErrorData> {
        Ok(self.blocking(|p| tools::formats(p)).await)
    }
}

/// Sends one progress notification for `p` with the caller's `token`: the units done, the
/// total once the walk has counted it, and the progress line. A notification that cannot be
/// sent (the client is gone) is dropped: the answer still says where the job is.
async fn notify(context: &RequestContext<RoleServer>, token: &ProgressToken, p: &Progress) {
    let mut param = ProgressNotificationParam::new(token.clone(), p.done as f64)
        .with_message(jobs::progress_line(p));
    if let Some(total) = p.total {
        param = param.with_total(total as f64);
    }
    let _ = context.peer.notify_progress(param).await;
}

/// The input schema of `rez`: [`RezParams`] with the `file` property marked for the MCP
/// file extension draft (`x-mcp-file`), so a client that supports it can attach a file.
fn rez_input_schema(max_inline_bytes: u64) -> JsonObject {
    let mut schema = schema_for_type::<RezParams>().as_ref().clone();
    if let Some(Value::Object(file)) = schema.get_mut("properties").and_then(|p| p.get_mut("file"))
    {
        file.insert("x-mcp-file".into(), json!({ "maxSize": max_inline_bytes }));
    }
    schema
}

impl RezzerServer {
    /// Sets `cancel` when the client cancels this request or the connection ends. The
    /// returned task is aborted when the call is done.
    fn cancel_on_end(
        &self,
        context: &RequestContext<RoleServer>,
        cancel: CancelToken,
    ) -> tokio::task::JoinHandle<()> {
        let request = context.ct.clone();
        let mut stop = self.stop.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                () = request.cancelled() => {}
                _ = stop.wait_for(|stopped| *stopped) => {}
            }
            cancel.cancel();
        })
    }

    /// Stops the reads and the jobs that are still running: called when the connection is
    /// over.
    pub fn stop_running_reads(&self) {
        self.stop.send_replace(true);
        self.jobs.cancel_all();
    }

    /// Runs `work` on the blocking pool and turns its answer into a tool result. A panic
    /// that escapes the pipeline's own containment is a failed result too.
    async fn blocking(
        &self,
        work: impl FnOnce(&Arc<Pipeline>) -> Answer + Send + 'static,
    ) -> CallToolResult {
        let pipeline = Arc::clone(&self.pipeline);
        let answer = tokio::task::spawn_blocking(move || work(&pipeline))
            .await
            .unwrap_or_else(|e| {
                let reason = if e.is_panic() {
                    "stopped with an internal error"
                } else {
                    "was cancelled"
                };
                tools::simple_failed(format!("The call {reason}"))
            });
        into_result(answer)
    }
}

fn into_result(answer: Answer) -> CallToolResult {
    let content = vec![ContentBlock::text(answer.text)];
    let mut result = if answer.failed {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    };
    result.structured_content = Some(answer.structured);
    result
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for RezzerServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// Serves the tools on stdin and stdout until the client closes the connection.
pub async fn serve_stdio(pipeline: Arc<Pipeline>) -> anyhow::Result<()> {
    let (read, write) = rmcp::transport::stdio();
    serve_io(pipeline, read, write).await
}

/// Serves the tools on one JSON-RPC message per line from `read`, answers to `write`. A
/// message may be as long as a `file` of the advertised `maxSize` needs; a longer one gets
/// an error answer.
pub async fn serve_io<R, W>(pipeline: Arc<Pipeline>, read: R, write: W) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Send + Unpin + 'static,
    W: tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let max = transport::max_message_bytes(pipeline.config().limits.inline_bytes());
    serve(pipeline, transport::LineTransport::new(read, write, max)).await
}

/// Serves the tools on `transport` until the client closes the connection. A client that
/// closes before a session starts (only `server/discover`, or nothing at all) is a normal
/// end, not an error. When the connection is over (after rmcp's grace time for answers
/// still being written), reads and jobs that are still running are told to stop, and the
/// jobs get up to [`JOBS_STOP_WITHIN`] to store their state.
pub async fn serve<T, E, A>(pipeline: Arc<Pipeline>, transport: T) -> anyhow::Result<()>
where
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let server = RezzerServer::new(pipeline);
    let stopper = server.clone();
    let service = match server.serve(transport).await {
        Ok(service) => service,
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let quit = service.waiting().await;
    stopper.stop_running_reads();
    let jobs = Arc::clone(&stopper.jobs);
    // A panic here only loses the wait; the jobs were told to stop already. Runs that do not
    // stop in time are named, as the process may end before they store their state.
    let _ = tokio::task::spawn_blocking(move || {
        if !jobs.wait_all(JOBS_STOP_WITHIN)
            && let Some(line) = jobs::stop_wait_line(&jobs.still_working(), JOBS_STOP_WITHIN)
        {
            eprintln!("{line}");
        }
    })
    .await;
    quit?;
    Ok(())
}
