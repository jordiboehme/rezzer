// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The MCP side of vision: the `vision` option of `rez` (in the tool list only while the
//! model is installed), the notice that the list changed, progress, and the tokens of the
//! running vision jobs.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rezzer_pipeline::{CancelToken, ProgressFn, VisionProgress};
use rmcp::RoleServer;
use rmcp::model::{ProgressNotificationParam, ProgressToken, Tool};
use rmcp::service::{Peer, RequestContext, SubscriptionSink};
use rmcp::task_manager::TaskContext;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// What the `rez` description says about vision, only while the model is installed.
pub const VISION_SENTENCE: &str = " While the local vision model is installed, vision reads \
pictures, scanned pages, charts and tables with it: needs (the parts listed in needs_vision), \
all, or a list of IDs such as page-3 or page-3-pic-1. Each part takes 10 to 30 seconds; the \
result lists what was read in vision_read and what failed, with the reason, in vision_failed. \
Vision reads PDF pages and the PDF attachments of a mail. It does not read other pictures, for \
example in an HTML page or in the body of a mail. It applies to one file, not to a folder or a \
ZIP archive.";

/// The `vision` property of the `rez` input schema.
pub fn vision_property() -> Value {
    json!({
        "description": "Read these parts with the local vision model: needs (every part listed in needs_vision), all (every picture, scanned page, chart and table), or a list of IDs (page-3 for every part of page 3, page-3-pic-1 for one picture, att1-page-3 for page 3 of the first attachment of a mail). It reads PDF pages and the PDF attachments of a mail, in one file only.",
        "anyOf": [
            { "type": "string", "enum": ["needs", "all"] },
            { "type": "array", "items": { "type": "string", "minLength": 1 }, "minItems": 1 }
        ]
    })
}

/// The `rez` tool with the `vision` property and the sentence about it.
pub fn with_vision(base: &Tool) -> Tool {
    let mut tool = base.clone();
    let mut schema = base.input_schema.as_ref().clone();
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        properties.insert("vision".into(), vision_property());
    }
    tool.input_schema = Arc::new(schema);
    tool.description = base
        .description
        .as_ref()
        .map(|d| format!("{d}{VISION_SENTENCE}").into());
    tool
}

/// What the client was last told about the tool list, and where 2026-07-28 sessions listen.
#[derive(Default)]
pub(crate) struct Listing {
    /// Whether the list the client knows has the `vision` option.
    pub(crate) listed: bool,
    /// The `subscriptions/listen` streams, by a local id.
    pub(crate) sinks: Vec<(u64, SubscriptionSink)>,
    next: u64,
}

impl Listing {
    pub(crate) fn new(listed: bool) -> Listing {
        Listing {
            listed,
            ..Listing::default()
        }
    }

    pub(crate) fn add(&mut self, sink: SubscriptionSink) -> u64 {
        self.next += 1;
        self.sinks.push((self.next, sink));
        self.next
    }

    pub(crate) fn remove(&mut self, id: u64) {
        self.sinks.retain(|(i, _)| *i != id);
    }
}

/// Locks a mutex whose data stays valid after a panic.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cancel tokens of the vision jobs that run as tasks. A task's future can be aborted
/// (by `TaskManager::shutdown` at the end of the connection) while its blocking job runs on,
/// so the end of the connection cancels the tokens here, not through the future.
#[derive(Default)]
pub(crate) struct Jobs {
    stopped: bool,
    next: u64,
    tokens: Vec<(u64, CancelToken)>,
}

/// Keeps a job's token in [`Jobs`] until it is dropped.
pub(crate) struct JobGuard {
    jobs: Arc<Mutex<Jobs>>,
    id: u64,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        lock(&self.jobs).tokens.retain(|(i, _)| *i != self.id);
    }
}

/// Registers `token`; after the end of the connection it is cancelled at once.
pub(crate) fn register(jobs: &Arc<Mutex<Jobs>>, token: CancelToken) -> JobGuard {
    let mut all = lock(jobs);
    if all.stopped {
        token.cancel();
    }
    all.next += 1;
    let id = all.next;
    all.tokens.push((id, token));
    JobGuard {
        jobs: jobs.clone(),
        id,
    }
}

/// Cancels every registered job, and every job registered from now on.
pub(crate) fn stop_all(jobs: &Mutex<Jobs>) {
    let tokens: Vec<CancelToken> = {
        let mut all = lock(jobs);
        all.stopped = true;
        all.tokens.iter().map(|(_, t)| t.clone()).collect()
    };
    for token in tokens {
        token.cancel();
    }
}

/// The progress token of a request, if it has one.
pub(crate) fn progress_token(context: &RequestContext<RoleServer>) -> Option<ProgressToken> {
    context.meta.get_progress_token()
}

/// Where the progress of a vision job goes: `notifications/progress` with the request's
/// `token`, and the status message of its `task`. The returned [`ProgressFn`] only queues;
/// the forwarder sends in order and ends when every clone of the function is dropped, so
/// awaiting it after the job puts all progress on the wire before the answer.
pub(crate) fn bridge(
    peer: Peer<RoleServer>,
    token: Option<ProgressToken>,
    task: Option<TaskContext>,
) -> (ProgressFn, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<VisionProgress>();
    let report: ProgressFn = Arc::new(move |p| {
        let _ = tx.send(p);
    });
    let forward = tokio::spawn(async move {
        // A job that waits for another reports progress 0 of total 0: the client keeps what
        // it knows, so the values never go down and the total stays the count of targets.
        let (mut at, mut total) = (0.0_f64, 0_usize);
        while let Some(p) = rx.recv().await {
            at = at.max(p.progress);
            if p.total > 0 {
                total = p.total;
            }
            if let Some(task) = &task {
                task.set_status_message(p.message.clone());
            }
            if let Some(token) = &token {
                let mut param = ProgressNotificationParam::new(token.clone(), at);
                param.total = (total > 0).then_some(total as f64);
                param.message = Some(p.message);
                // A client that is gone reads no progress; its job is cancelled elsewhere.
                let _ = peer.notify_progress(param).await;
            }
        }
    });
    (report, forward)
}
