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
//!
//! Vision is opt-in: `rez` lists its `vision` option only while the model is installed and
//! verified, and the server says when that changes (`notifications/tools/list_changed`;
//! through `subscriptions/listen` for 2026-07-28 sessions). A vision call reports progress
//! when the request has a progress token, and runs as a task (the tasks extension) for a
//! 2026-07-28 client that declares it. Vision jobs run one at a time; the engine is dropped
//! after [`rezzer_vision::IDLE_UNLOAD`] without use.
//!
//! The server also serves one skill, [`skill::SKILL_URI`], as a resource and through the
//! skills extension: it tells an agent how to read the output and when vision is worth it.

pub mod jobs;
pub mod nav_tools;
pub mod skill;
pub mod tools;
pub mod transport;
pub mod vision;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rezzer_collection::Progress;
use rezzer_pipeline::CancelToken;
use rezzer_pipeline::Pipeline;
use rezzer_vision::{IDLE_UNLOAD, VisionService};
use rmcp::handler::server::common::schema_for_type;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    CacheScope, CallToolResponse, CallToolResult, CancelTaskParams, ContentBlock, CreateTaskResult,
    GetSkillRequestParams, GetSkillResult, GetTaskParams, GetTaskResult, Implementation,
    JsonObject, ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult,
    ListToolsResult, PaginatedRequestParams, ProgressNotificationParam, ProgressToken,
    ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    ResourceContents, ResultType, ServerCapabilities, ServerConfig, ServerNotification,
    SubscriptionFilter, Tool, ToolListChangedNotification,
};
use rmcp::service::{Peer, RequestContext, ServerInitializeError, SubscriptionContext};
use rmcp::task_manager::{TaskExit, TaskManager, TaskOptions};
use rmcp::transport::IntoTransport;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::jobs::Jobs;
use crate::nav_tools::{NavList, NavPage, PageTool};
use crate::tools::{Answer, InspectParams, JobParams, RezParams};
use crate::vision::{Jobs as VisionJobs, Listing, lock};

/// The server's name in the handshake.
pub const SERVER_NAME: &str = "rezzer";

/// What the server tells a connecting agent.
pub const INSTRUCTIONS: &str = "Rezzer reads files and returns their knowledge as Markdown \
with OKF frontmatter: structure, metadata, formulas, comments and what could not be read. \
Call rez with a local path. Long results come in pages. A folder or a ZIP archive needs \
output_dir: rez then starts a job that converts it into that folder, and job follows it. \
Read the result with overview, list and read, each with the same output_dir; they work \
while the job runs too and show what is done so far.
Read skill://rezzer/SKILL.md first: it says when the vision option is worth it.";

/// How long one step of a `job` wait is: the progress is looked at once a step.
const WAIT_STEP: Duration = Duration::from_secs(1);

/// How long the end of the server waits for its stopped jobs to store their state. A stop
/// takes effect at the next budget check of the units in work, which readers make often; a
/// reader that misses its checks for longer is left, and its run stays marked as running,
/// which the next run on the same output reads as a crashed run and resumes.
const JOBS_STOP_WITHIN: Duration = Duration::from_secs(10);

/// The MCP server. Cheap to clone; the pipeline, the vision service and the session state are
/// shared.
#[derive(Clone)]
pub struct RezzerServer {
    pipeline: Arc<Pipeline>,
    vision: Arc<VisionService>,
    tool_router: ToolRouter<Self>,
    /// The `rez` tool as listed while the model is not installed.
    rez_plain: Tool,
    /// Set to true when the connection is over; running reads then stop.
    stop: Arc<watch::Sender<bool>>,
    /// The folder and ZIP jobs `rez` started.
    jobs: Arc<Jobs>,
    /// What the client knows of the tool list, and the listen streams of 2026-07-28.
    listing: Arc<Mutex<Listing>>,
    /// The vision calls that run as tasks.
    tasks: TaskManager,
    /// The cancel tokens of those calls.
    vision_jobs: Arc<Mutex<VisionJobs>>,
}

#[tool_router]
impl RezzerServer {
    /// The server for `pipeline`. `vision` is the service the pipeline runs its vision step
    /// with (see [`Pipeline::with_vision`]); the server asks it whether the model is installed.
    pub fn new(pipeline: Arc<Pipeline>, vision: Arc<VisionService>) -> Self {
        let mut tool_router = Self::tool_router();
        let max_inline_bytes = pipeline.config().limits.inline_bytes();
        let mut rez_plain = Tool::default();
        if let Some(route) = tool_router.map.get_mut("rez") {
            route.attr.input_schema = Arc::new(rez_input_schema(max_inline_bytes));
            // The router keeps the full tool, so a call with `vision` always passes a schema
            // check; the list shows the option only while the model is installed.
            rez_plain = route.attr.clone();
            route.attr = vision::with_vision(&route.attr);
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
        let listed = vision.installed();
        RezzerServer {
            pipeline,
            vision,
            tool_router,
            rez_plain,
            stop: Arc::new(watch::channel(false).0),
            jobs: Arc::new(Jobs::new()),
            listing: Arc::new(Mutex::new(Listing::new(listed))),
            tasks: TaskManager::new(),
            vision_jobs: Arc::default(),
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
    ) -> Result<CallToolResponse, ErrorData> {
        self.check_flip(&context.peer).await;
        let params = match RezParams::from_arguments(args) {
            Ok(params) => params,
            Err(message) => return Ok(into_result(tools::rez_failed(message)).into()),
        };
        if params.vision.is_some() {
            // Without the model the call fails at once, before the file is read.
            if let Err(e) = self.vision.check() {
                return Ok(into_result(tools::rez_failed(e.to_string())).into());
            }
            if task_session(&context) {
                return Ok(self.rez_task(params, context).into());
            }
        }
        let cancel = CancelToken::default();
        let watcher = self.cancel_on_end(&context, cancel.clone());
        let jobs = Arc::clone(&self.jobs);
        let bridge = match vision::progress_token(&context) {
            Some(token) if params.vision.is_some() => {
                Some(vision::bridge(context.peer.clone(), Some(token), None))
            }
            _ => None,
        };
        let (progress, forward) = bridge.unzip();
        let result = self
            .blocking(move |p| tools::rez_with(p, &jobs, params, cancel, progress))
            .await;
        watcher.abort();
        if let Some(forward) = forward {
            // Every progress notification goes out before the answer.
            let _ = forward.await;
        }
        Ok(result.into())
    }

    #[tool(
        description = "Report on a job that rez started for a folder or a ZIP archive: its state (running, done, failed or cancelled), its output_dir and address, its progress and, once it is over, its summary (with the mails, attachments and copies when the run folder holds mail). Input: job_id. Optional: wait_seconds (0 to 50, default 0) waits for the job to end before answering, with progress notifications when the call has a progress token; cancel (true) asks the job to stop, and a later rez of the same source into the same output_dir resumes it. Once a job is done, use overview, list and read on its output."
    )]
    async fn job(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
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
    async fn overview(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(self
            .blocking(move |p| nav_tools::page(p, PageTool::Overview, args))
            .await)
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<NavList>(),
        description = "List the children of an address in a converted collection, 100 to a page: the files and folders of a level, or the parts of a long file. Each item has its address, kind (run, level, unit or part), name, size, date and losses. Input: output_dir (the absolute path rez was given for a folder or a ZIP archive). Optional: address (default the run, or the list of runs when output_dir holds more than one) and page (starting at 1). The result has the total count and the number of pages, and says when the run's journal was cut at the entry limit."
    )]
    async fn list(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(self.blocking(move |p| nav_tools::list(p, args)).await)
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<NavPage>(),
        description = "Read one converted file (or one part of a long file) of a collection as Markdown with frontmatter. Input: output_dir (the absolute path rez was given for a folder or a ZIP archive) and address (from list). Optional: page (starting at 1). A long file comes in pages, and the text names the next page."
    )]
    async fn read(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(self
            .blocking(move |p| nav_tools::page(p, PageTool::Read, args))
            .await)
    }

    #[tool(
        description = "Show the detected format of a local file, the detection evidence, its size, its SHA-256 and the reader that would read it, without reading it. Input: path."
    )]
    async fn inspect(
        &self,
        args: JsonObject,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(self.blocking(move |p| tools::inspect(p, args)).await)
    }

    #[tool(
        description = "List the formats this build can read, with the reader and its version for each. No input."
    )]
    async fn formats(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.check_flip(&context.peer).await;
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

/// Whether a call may run as a task: the session speaks 2026-07-28 or later, where the tasks
/// extension exists, and the client declared it.
fn task_session(context: &RequestContext<RoleServer>) -> bool {
    context
        .protocol_version()
        .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28)
        && context
            .client_capabilities()
            .is_some_and(|c| c.supports_tasks())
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
        vision::stop_all(&self.vision_jobs);
        self.tasks.shutdown();
    }

    /// A vision call as a task: the answer is the task, the job runs on. `tasks/cancel` and
    /// the end of the connection cancel its token; progress also goes to the task's status
    /// message. The task has no time limit (rmcp's default TTL would fail a long job).
    fn rez_task(&self, params: RezParams, context: RequestContext<RoleServer>) -> CreateTaskResult {
        let pipeline = Arc::clone(&self.pipeline);
        let jobs = Arc::clone(&self.jobs);
        let vision_jobs = Arc::clone(&self.vision_jobs);
        let peer = context.peer.clone();
        let token = vision::progress_token(&context);
        let task = self
            .tasks
            .spawn(TaskOptions::new().with_ttl_ms(None), move |task| {
                Box::pin(async move {
                    let cancel = CancelToken::default();
                    let _job = vision::register(&vision_jobs, cancel.clone());
                    let on_cancel = {
                        let (task, cancel) = (task.clone(), cancel.clone());
                        tokio::spawn(async move {
                            task.cancelled().await;
                            cancel.cancel();
                        })
                    };
                    let (progress, forward) = vision::bridge(peer, token, Some(task.clone()));
                    let answer = run_blocking(pipeline, move |p| {
                        tools::rez_with(p, &jobs, params, cancel, Some(progress))
                    })
                    .await;
                    on_cancel.abort();
                    let _ = forward.await;
                    if task.is_cancel_requested() {
                        Err(TaskExit::Cancelled)
                    } else {
                        Ok(into_result(answer))
                    }
                })
            });
        CreateTaskResult::new(task)
    }

    /// Compares the install state with what the client was told; on a change, tells the
    /// client that the tool list changed. Sessions of the `initialize` lifecycle get the plain
    /// notification; a 2026-07-28 session gets it through its `subscriptions/listen` streams,
    /// and a change waits for one when there is none yet. A send error is ignored: the client
    /// is gone or does not listen. Returns whether the model is installed.
    async fn check_flip(&self, peer: &Peer<RoleServer>) -> bool {
        let installed = self.vision.installed();
        let legacy = peer.peer_info().is_some();
        let sinks = {
            let mut listing = lock(&self.listing);
            if listing.listed == installed || (!legacy && listing.sinks.is_empty()) {
                return installed;
            }
            listing.listed = installed;
            listing.sinks.clone()
        };
        if legacy {
            let _ = peer.notify_tool_list_changed().await;
        }
        for (_, sink) in sinks {
            let _ = sink
                .send(ServerNotification::ToolListChangedNotification(
                    ToolListChangedNotification::default(),
                ))
                .await;
        }
        installed
    }

    /// Runs `work` on the blocking pool and turns its answer into a tool result. A panic
    /// that escapes the pipeline's own containment is a failed result too.
    async fn blocking(
        &self,
        work: impl FnOnce(&Arc<Pipeline>) -> Answer + Send + 'static,
    ) -> CallToolResult {
        into_result(run_blocking(Arc::clone(&self.pipeline), work).await)
    }
}

/// Runs `work` on the blocking pool. A panic that escapes the pipeline's own containment is a
/// failed answer.
async fn run_blocking(
    pipeline: Arc<Pipeline>,
    work: impl FnOnce(&Arc<Pipeline>) -> Answer + Send + 'static,
) -> Answer {
    tokio::task::spawn_blocking(move || work(&pipeline))
        .await
        .unwrap_or_else(|e| {
            let reason = if e.is_panic() {
                "stopped with an internal error"
            } else {
                "was cancelled"
            };
            tools::simple_failed(format!("The call {reason}"))
        })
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
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .enable_resources()
                .enable_skills()
                .enable_tasks()
                .build(),
        )
        .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS)
    }

    async fn ping(&self, context: RequestContext<RoleServer>) -> Result<(), ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(())
    }

    /// The tools; `rez` has its `vision` option only while the model is installed.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let installed = self.check_flip(&context.peer).await;
        let tools = self
            .tool_router
            .list_all()
            .into_iter()
            .map(|tool| {
                if tool.name == "rez" && !installed {
                    self.rez_plain.clone()
                } else {
                    tool
                }
            })
            .collect();
        // As rmcp's generated list: 2026-07-28 wants cache hints. The list changes with the
        // install, so it is never fresh for long.
        let hints = context
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools,
            meta: None,
            next_cursor: None,
            ttl_ms: hints.then_some(0),
            cache_scope: hints.then_some(CacheScope::Public),
        })
    }

    /// The full tool, `vision` included, whatever the install: a check of the arguments
    /// against it never turns a `vision` argument into a protocol error.
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_router.get(name).cloned()
    }

    fn accepted_subscription_filter(
        &self,
        _requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        Some(SubscriptionFilter::builder().tools_list_changed().build())
    }

    /// Keeps the stream while it is open, so a change of the tool list reaches the client.
    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let id = lock(&self.listing).add(context.sink().clone());
        // A change seen before the stream was in place is told now.
        self.check_flip(&context.request_context().peer).await;
        context.cancelled().await;
        lock(&self.listing).remove(id);
        Ok(())
    }

    /// The one skill: how to read the output and when vision is worth it.
    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(ListSkillsResult::with_all_items(vec![skill::skill()]))
    }

    /// The skill at its URI; any other URI is invalid params (-32602).
    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, ErrorData> {
        self.check_flip(&context.peer).await;
        if request.uri == skill::SKILL_URI {
            Ok(GetSkillResult::new(skill::skill()))
        } else {
            Err(ErrorData::invalid_params(
                format!("unknown skill {}", request.uri),
                None,
            ))
        }
    }

    /// The skill's `SKILL.md`, the only resource.
    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(ListResourcesResult::with_all_items(vec![skill::resource()]))
    }

    /// No resource templates; served so the request repeats the install check too.
    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.check_flip(&context.peer).await;
        Ok(ListResourceTemplatesResult::with_all_items(Vec::new()))
    }

    /// The skill text. Any other URI is not found: rmcp answers -32002 before 2026-07-28 and
    /// -32602 from then on.
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.check_flip(&context.peer).await;
        if request.uri != skill::SKILL_URI {
            return Err(ErrorData::resource_not_found(
                format!("no resource {}", request.uri),
                None,
            ));
        }
        let contents = ResourceContents::text(skill::SKILL_MD, skill::SKILL_URI)
            .with_mime_type(skill::MIME_TYPE);
        Ok(ReadResourceResult::new(vec![contents]).into())
    }

    async fn get_task(
        &self,
        request: GetTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        self.check_flip(&context.peer).await;
        self.tasks
            .get_task(&request.task_id)
            .map(GetTaskResult::new)
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        self.check_flip(&context.peer).await;
        self.tasks.cancel_task(&request.task_id)
    }
}

/// Serves the tools on stdin and stdout until the client closes the connection.
pub async fn serve_stdio(
    pipeline: Arc<Pipeline>,
    vision: Arc<VisionService>,
) -> anyhow::Result<()> {
    let (read, write) = rmcp::transport::stdio();
    serve_io(pipeline, vision, read, write).await
}

/// Serves the tools on one JSON-RPC message per line from `read`, answers to `write`. A
/// message may be as long as a `file` of the advertised `maxSize` needs; a longer one gets
/// an error answer.
pub async fn serve_io<R, W>(
    pipeline: Arc<Pipeline>,
    vision: Arc<VisionService>,
    read: R,
    write: W,
) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Send + Unpin + 'static,
    W: tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let max = transport::max_message_bytes(pipeline.config().limits.inline_bytes());
    serve(
        pipeline,
        vision,
        transport::LineTransport::new(read, write, max),
    )
    .await
}

/// Serves the tools on `transport` until the client closes the connection. A client that
/// closes before a session starts (only `server/discover`, or nothing at all) is a normal
/// end, not an error. When the connection is over (after rmcp's grace time for answers
/// still being written), reads and jobs that are still running are told to stop, and the
/// jobs get up to [`JOBS_STOP_WITHIN`] to store their state. While it serves, the vision
/// engine is dropped once it was idle for [`IDLE_UNLOAD`].
pub async fn serve<T, E, A>(
    pipeline: Arc<Pipeline>,
    vision: Arc<VisionService>,
    transport: T,
) -> anyhow::Result<()>
where
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let server = RezzerServer::new(pipeline, Arc::clone(&vision));
    let stopper = server.clone();
    let service = match server.serve(transport).await {
        Ok(service) => service,
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let idle = tokio::spawn(unload_when_idle(vision));
    let quit = service.waiting().await;
    idle.abort();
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

/// Asks the service to drop an idle engine, every tenth of [`IDLE_UNLOAD`]: an engine goes at
/// most that much later than due. The check itself is tested in rezzer-vision.
async fn unload_when_idle(vision: Arc<VisionService>) {
    let mut every = tokio::time::interval(IDLE_UNLOAD / 10);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        every.tick().await;
        let vision = Arc::clone(&vision);
        // Dropping a model frees gigabytes: off the async threads.
        let _ = tokio::task::spawn_blocking(move || vision.unload_if_idle()).await;
    }
}
