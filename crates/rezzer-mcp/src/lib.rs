// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rezzer's MCP server: the tools `rez`, `inspect` and `formats` on top of the
//! [`Pipeline`], served on stdio by `rezzer mcp`.
//!
//! Every call that runs answers with one text block (the page, the JSON or the message) and
//! a structured object. Bad input is a result with status `failed` and `isError` set, never
//! a protocol error. Only a message longer than the transport reads (see
//! [`transport::max_message_bytes`]) gets a JSON-RPC error, since it is not read. The
//! pipeline is synchronous and runs on tokio's blocking pool. A cancel from the client, or
//! the end of the connection, stops a running read at its next budget check. Nothing but the
//! protocol goes to stdout.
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

pub mod skill;
pub mod tools;
pub mod transport;
pub mod vision;

use std::sync::{Arc, Mutex};

use rezzer_pipeline::CancelToken;
use rezzer_pipeline::Pipeline;
use rezzer_vision::{IDLE_UNLOAD, VisionService};
use rmcp::handler::server::common::schema_for_type;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    CacheScope, CallToolResponse, CallToolResult, CancelTaskParams, ContentBlock, CreateTaskResult,
    GetSkillRequestParams, GetSkillResult, GetTaskParams, GetTaskResult, Implementation,
    JsonObject, ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult,
    ListToolsResult, PaginatedRequestParams, ProtocolVersion, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, ResourceContents, ResultType, ServerCapabilities,
    ServerConfig, ServerNotification, SubscriptionFilter, Tool, ToolListChangedNotification,
};
use rmcp::service::{Peer, RequestContext, ServerInitializeError, SubscriptionContext};
use rmcp::task_manager::{TaskExit, TaskManager, TaskOptions};
use rmcp::transport::IntoTransport;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::tools::{Answer, InspectParams, RezParams};
use crate::vision::{Jobs, Listing, lock};

/// The server's name in the handshake.
pub const SERVER_NAME: &str = "rezzer";

/// What the server tells a connecting agent.
pub const INSTRUCTIONS: &str = "Rezzer reads files and returns their knowledge as Markdown \
with OKF frontmatter: structure, metadata, formulas, comments and what could not be read. \
Call rez with a local path. Long results come in pages.
Read skill://rezzer/SKILL.md first: it says when the vision option is worth it.";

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
    /// What the client knows of the tool list, and the listen streams of 2026-07-28.
    listing: Arc<Mutex<Listing>>,
    /// The vision calls that run as tasks.
    tasks: TaskManager,
    /// The cancel tokens of those calls.
    jobs: Arc<Mutex<Jobs>>,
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
        let listed = vision.installed();
        RezzerServer {
            pipeline,
            vision,
            tool_router,
            rez_plain,
            stop: Arc::new(watch::channel(false).0),
            listing: Arc::new(Mutex::new(Listing::new(listed))),
            tasks: TaskManager::new(),
            jobs: Arc::default(),
        }
    }

    #[tool(
        output_schema = rmcp::handler::server::common::schema_for_output::<tools::RezOutput>(),
        description = "Read a file and return it as Markdown with frontmatter. Give exactly one of path (a local file), file (a data: URI) or source. Optional: page (starting at 1), sections (a list of section names), math (false leaves out the LaTeX form of formulas), format (markdown or json), table_style (table or records: one list item per row), notes (full, brief or none; brief, the default, leaves out notes that only say how something was read and keeps those that touch a value or say that something is missing; none shows no notes and says so in one line where it leaves something out) and sheets (sheet names or positions such as #2). The result says the status, the page count, the format, the SHA-256 and how many parts could not be read. A result of several pages ends with a line that names the next page."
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
        let bridge = match vision::progress_token(&context) {
            Some(token) if params.vision.is_some() => {
                Some(vision::bridge(context.peer.clone(), Some(token), None))
            }
            _ => None,
        };
        let (progress, forward) = bridge.unzip();
        let result = self
            .blocking(move |p| tools::rez_with(p, params, cancel, progress))
            .await;
        watcher.abort();
        if let Some(forward) = forward {
            // Every progress notification goes out before the answer.
            let _ = forward.await;
        }
        Ok(result.into())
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
        Ok(self.blocking(tools::formats).await)
    }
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

    /// Stops the reads and vision jobs that are still running: called when the connection is
    /// over. The tokens are cancelled before the tasks are dropped, so a job whose task is
    /// aborted still stops at its next model call or token and frees the engine.
    pub fn stop_running_reads(&self) {
        self.stop.send_replace(true);
        vision::stop_all(&self.jobs);
        self.tasks.shutdown();
    }

    /// A vision call as a task: the answer is the task, the job runs on. `tasks/cancel` and
    /// the end of the connection cancel its token; progress also goes to the task's status
    /// message. The task has no time limit (rmcp's default TTL would fail a long job).
    fn rez_task(&self, params: RezParams, context: RequestContext<RoleServer>) -> CreateTaskResult {
        let pipeline = Arc::clone(&self.pipeline);
        let jobs = Arc::clone(&self.jobs);
        let peer = context.peer.clone();
        let token = vision::progress_token(&context);
        let task = self
            .tasks
            .spawn(TaskOptions::new().with_ttl_ms(None), move |task| {
                Box::pin(async move {
                    let cancel = CancelToken::default();
                    let _job = vision::register(&jobs, cancel.clone());
                    let on_cancel = {
                        let (task, cancel) = (task.clone(), cancel.clone());
                        tokio::spawn(async move {
                            task.cancelled().await;
                            cancel.cancel();
                        })
                    };
                    let (progress, forward) = vision::bridge(peer, token, Some(task.clone()));
                    let answer = run_blocking(pipeline, move |p| {
                        tools::rez_with(p, params, cancel, Some(progress))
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
        work: impl FnOnce(&Pipeline) -> Answer + Send + 'static,
    ) -> CallToolResult {
        into_result(run_blocking(Arc::clone(&self.pipeline), work).await)
    }
}

/// Runs `work` on the blocking pool. A panic that escapes the pipeline's own containment is a
/// failed answer.
async fn run_blocking(
    pipeline: Arc<Pipeline>,
    work: impl FnOnce(&Pipeline) -> Answer + Send + 'static,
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
/// still being written), reads that are still running are told to stop. While it serves, the
/// vision engine is dropped once it was idle for [`IDLE_UNLOAD`].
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
