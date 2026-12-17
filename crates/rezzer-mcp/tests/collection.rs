// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Folder and ZIP jobs through the MCP server: `rez` starts them, `job` reports, waits on
//! and cancels them. An in-process client over a duplex transport, as in `tests/mcp.rs`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rezzer_collection::{ConvertOptions, ConvertSource, ProgressCell, TestHooks};
use rezzer_limits::Budget;
use rezzer_mcp::jobs::{Jobs, MAX_RUNNING_JOBS, stop_wait_line};
use rezzer_model::{
    Completeness, Document, FormatId, ReadOptions, ReadOutcome, Reader, Registry, Source,
    source_info,
};
use rezzer_pipeline::{Config, Pipeline, Request};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

/// A vision service of a build without vision: it never looks at a model folder.
fn no_vision() -> Arc<rezzer_vision::VisionService> {
    Arc::new(rezzer_vision::VisionService::new(
        None,
        rezzer_vision::VisionConfig::default(),
        rezzer_vision::VisionClock::real(),
    ))
}

/// How long one poll step of a test waits. The loops count steps, so a test that goes wrong
/// ends after `steps * STEP` at the latest instead of hanging.
const STEP: Duration = Duration::from_millis(20);

/// A text reader that answers at once, except:
/// - a file named `z.txt` while `hold` is set: that read waits until its budget is cancelled
///   (and `stubborn` is clear) or `hold` is cleared, as a long read that a stop cuts;
/// - a file named `s<n>.txt`: that read waits until `release` is at least n, so a test lets
///   the run go on one unit at a time.
///
/// Every wait ends after `HOLD_STEPS` steps at most.
struct Gate {
    hold: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    stubborn: Arc<AtomicBool>,
    release: Arc<AtomicU64>,
}

/// The most 5 ms steps a held read waits for its cancel: 30 s, far beyond what a test needs.
const HOLD_STEPS: u32 = 6000;

impl Reader for Gate {
    fn id(&self) -> &'static str {
        "gate"
    }
    fn version(&self) -> &'static str {
        "0.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, _opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        let mut completeness = Completeness::Complete;
        if src.name == "z.txt" && self.hold.load(Ordering::SeqCst) {
            self.held.store(true, Ordering::SeqCst);
            let mut steps = 0;
            while self.hold.load(Ordering::SeqCst)
                && (!budget.is_cancelled() || self.stubborn.load(Ordering::SeqCst))
                && steps < HOLD_STEPS
            {
                std::thread::sleep(Duration::from_millis(5));
                steps += 1;
            }
            if budget.is_cancelled() {
                completeness = Completeness::Partial;
            }
        }
        let gate = src
            .name
            .strip_prefix('s')
            .and_then(|rest| rest.strip_suffix(".txt"))
            .and_then(|n| n.parse::<u64>().ok());
        if let Some(n) = gate {
            let mut steps = 0;
            while self.release.load(Ordering::SeqCst) < n
                && !budget.is_cancelled()
                && steps < HOLD_STEPS
            {
                std::thread::sleep(Duration::from_millis(5));
                steps += 1;
            }
        }
        ReadOutcome {
            blobs: Vec::new(),
            document: Document::new(source_info(src)),
            completeness,
            targets: Vec::new(),
        }
    }
}

struct Setup {
    pipeline: Pipeline,
    /// While set, the read of `z.txt` waits for a cancel.
    hold: Arc<AtomicBool>,
    /// Set once a read of `z.txt` is waiting.
    held: Arc<AtomicBool>,
    /// While set, the held read of `z.txt` goes on waiting after a cancel.
    stubborn: Arc<AtomicBool>,
    /// How many of the files `s<n>.txt` may be read.
    release: Arc<AtomicU64>,
}

fn setup() -> Setup {
    let hold = Arc::new(AtomicBool::new(false));
    let held = Arc::new(AtomicBool::new(false));
    let stubborn = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicU64::new(0));
    let mut registry = Registry::new();
    registry.register(Box::new(Gate {
        hold: hold.clone(),
        held: held.clone(),
        stubborn: stubborn.clone(),
        release: release.clone(),
    }));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Setup {
        pipeline: Pipeline::new(config, registry),
        hold,
        held,
        stubborn,
        release,
    }
}

async fn connect(pipeline: Pipeline) -> RunningService<RoleClient, ()> {
    let pipeline = Arc::new(pipeline);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let (read, write) = tokio::io::split(server_io);
    tokio::spawn(async move {
        rezzer_mcp::serve_io(pipeline, no_vision(), read, write)
            .await
            .expect("the server runs");
    });
    ().serve(client_io).await.expect("the client connects")
}

async fn call(client: &RunningService<RoleClient, ()>, tool: &str, args: Value) -> CallToolResult {
    let params = CallToolRequestParams::new(tool.to_string())
        .with_arguments(args.as_object().expect("an object").clone());
    client
        .call_tool(params)
        .await
        .expect("a tool result, not a protocol error")
}

fn text(result: &CallToolResult) -> &str {
    assert_eq!(result.content.len(), 1, "one text block: {result:?}");
    &result.content[0].as_text().expect("a text block").text
}

fn structured(result: &CallToolResult) -> &Value {
    let s = result
        .structured_content
        .as_ref()
        .expect("structured content");
    assert!(s.is_object(), "{s}");
    s
}

/// A folder `src` with `n` text files in `root`, and an empty output folder `out`.
fn folder(root: &Path, n: usize) -> (String, String) {
    let src = root.join("src");
    std::fs::create_dir(&src).unwrap();
    for i in 0..n {
        std::fs::write(src.join(format!("f{i:03}.txt")), format!("file {i}\n")).unwrap();
    }
    let out = root.join("out");
    std::fs::create_dir(&out).unwrap();
    (
        src.to_string_lossy().into_owned(),
        out.to_string_lossy().into_owned(),
    )
}

/// The status in the run file of the run `address` in `out`, once it exists.
fn run_status(out: &str, address: &str) -> Option<String> {
    let path = Path::new(out)
        .join(address)
        .join(rezzer_collection::STATE_DIR)
        .join("run.json");
    let text = std::fs::read_to_string(path).ok()?;
    let run: Value = serde_json::from_str(&text).ok()?;
    run["status"].as_str().map(str::to_string)
}

/// Starts a job with `rez` and gives its id.
async fn start(client: &RunningService<RoleClient, ()>, src: &str, out: &str) -> String {
    let result = call(client, "rez", json!({ "path": src, "output_dir": out })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "started", "{s}");
    s["job_id"].as_str().expect("a job id").to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_on_a_folder_needs_output_dir() {
    let dir = tempfile::tempdir().unwrap();
    let (src, _out) = folder(dir.path(), 2);
    let client = connect(setup().pipeline).await;
    let result = call(&client, "rez", json!({ "path": src })).await;
    assert_eq!(result.is_error, Some(true));
    let expected = format!(
        "{src} is a folder: give output_dir to convert it, then use overview, list and read"
    );
    assert_eq!(text(&result), expected);
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    assert_eq!(s["message"], expected.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_on_a_folder_starts_a_job_and_job_reports_done() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 3);
    let client = connect(setup().pipeline).await;
    let result = call(&client, "rez", json!({ "path": src, "output_dir": out })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "started", "{s}");
    assert_eq!(s["job_id"], "job-1", "{s}");
    assert_eq!(s["address"], "src", "{s}");
    assert_eq!(s["output_dir"], out.as_str(), "{s}");
    assert!(text(&result).contains("job-1"), "{}", text(&result));

    let result = call(
        &client,
        "job",
        json!({ "job_id": "job-1", "wait_seconds": 50 }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["id"], "job-1", "{s}");
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["address"], "src", "{s}");
    assert_eq!(s["output_dir"], out.as_str(), "{s}");
    assert_eq!(s["summary"]["read"], 3, "{s}");
    assert_eq!(s["progress"]["total"], 3, "{s}");
    assert_eq!(run_status(&out, "src").as_deref(), Some("done"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_on_a_zip_needs_output_dir_and_starts_a_job() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pack.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for name in ["a.txt", "b.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"hello\n").unwrap();
    }
    zip.finish().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let (path, out) = (
        path.to_string_lossy().into_owned(),
        out.to_string_lossy().into_owned(),
    );
    let client = connect(setup().pipeline).await;

    let result = call(&client, "rez", json!({ "path": path })).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        text(&result),
        format!(
            "{path} is a ZIP archive: give output_dir to convert it, then use overview, list and read"
        )
    );
    assert_eq!(structured(&result)["status"], "failed");

    let id = start(&client, &path, &out).await;
    let result = call(&client, "job", json!({ "job_id": id, "wait_seconds": 50 })).await;
    let s = structured(&result);
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["summary"]["read"], 2, "{s}");
}

/// Sends one JSON-RPC message as a line.
async fn send_line(write: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, message: Value) {
    use tokio::io::AsyncWriteExt;
    let mut line = message.to_string();
    line.push('\n');
    write.write_all(line.as_bytes()).await.unwrap();
}

/// Reads JSON-RPC lines until the answer with `id`; gives the answer and the messages that
/// came before it. A silent server fails the test after 60 s.
async fn answer_to(
    read: &mut tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    id: u64,
    mut on_message: impl FnMut(&Value),
) -> (Value, Vec<Value>) {
    use tokio::io::AsyncBufReadExt;
    let mut before = Vec::new();
    loop {
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(60), read.read_line(&mut line))
            .await
            .expect("an answer, not silence")
            .unwrap();
        assert!(n > 0, "the server closed the connection");
        let message: Value = serde_json::from_str(&line).expect("a JSON line");
        if message["id"] == json!(id) {
            return (message, before);
        }
        on_message(&message);
        before.push(message);
    }
}

/// A client that speaks JSON-RPC itself. The rmcp client puts a progress token of its own on
/// every request, so the progress tests use this one to send the token "t1".
struct Raw {
    write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    read: tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
}

impl Raw {
    async fn connect(pipeline: Pipeline) -> Raw {
        let pipeline = Arc::new(pipeline);
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let (server_read, server_write) = tokio::io::split(server_io);
        tokio::spawn(async move {
            let _ = rezzer_mcp::serve_io(pipeline, no_vision(), server_read, server_write).await;
        });
        let (read, write) = tokio::io::split(client_io);
        let mut raw = Raw {
            write,
            read: tokio::io::BufReader::new(read),
        };
        raw.send(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "raw", "version": "0" }
            }}),
        )
        .await;
        answer_to(&mut raw.read, 1, |_| {}).await;
        raw.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        raw
    }

    async fn send(&mut self, message: Value) {
        send_line(&mut self.write, message).await;
    }

    /// Starts a job with `rez` (request id 2) and gives its id.
    async fn start(&mut self, src: &str, out: &str) -> String {
        self.send(
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "rez", "arguments": { "path": src, "output_dir": out }
            }}),
        )
        .await;
        let (started, _) = answer_to(&mut self.read, 2, |_| {}).await;
        started["result"]["structuredContent"]["job_id"]
            .as_str()
            .unwrap_or_else(|| panic!("a job id: {started}"))
            .to_string()
    }

    /// Calls `job` (request id 3) to wait up to 50 s with the progress token "t1". Gives the
    /// answer and the progress notifications before it; `on_progress` sees each as it comes.
    async fn wait_with_token(
        &mut self,
        id: &str,
        on_progress: impl FnMut(&Value),
    ) -> (Value, Vec<Value>) {
        self.send(
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
                "name": "job",
                "arguments": { "job_id": id, "wait_seconds": 50 },
                "_meta": { "progressToken": "t1" }
            }}),
        )
        .await;
        let (answer, before) = answer_to(&mut self.read, 3, on_progress).await;
        let seen = before
            .into_iter()
            .filter(|m| m["method"] == "notifications/progress")
            .map(|m| m["params"].clone())
            .collect();
        (answer, seen)
    }
}

/// Checks the notifications of one wait: the caller's token, a message, a total of `total`
/// when there is one, and progress values that grow with each one.
fn check_progress(seen: &[Value], total: f64) {
    let mut last = None;
    for p in seen {
        assert_eq!(p["progressToken"], "t1", "{seen:?}");
        let progress = p["progress"].as_f64().expect("a progress number");
        assert!(last.is_none_or(|l| progress > l), "increasing: {seen:?}");
        last = Some(progress);
        if let Some(t) = p.get("total") {
            assert_eq!(t.as_f64(), Some(total), "{seen:?}");
        }
        assert!(p["message"].is_string(), "{seen:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn job_wait_sends_progress_with_the_callers_token() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 50);
    let mut raw = Raw::connect(setup().pipeline).await;
    let id = raw.start(&src, &out).await;
    let (answer, seen) = raw.wait_with_token(&id, |_| {}).await;
    assert_eq!(
        answer["result"]["structuredContent"]["state"], "done",
        "{answer}"
    );
    assert!(!seen.is_empty(), "at least one progress notification");
    check_progress(&seen, 50.0);
    assert_eq!(
        seen.last().unwrap()["total"].as_f64(),
        Some(50.0),
        "{seen:?}"
    );
}

/// The wait sends a notification each time the units done grew. The files `s1.txt` to
/// `s3.txt` are let go one by one, each when a notification comes, so the run goes on while
/// the wait looks at it step by step.
#[tokio::test(flavor = "multi_thread")]
async fn job_wait_sends_progress_as_the_run_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 0);
    for n in 1..=3 {
        std::fs::write(Path::new(&src).join(format!("s{n}.txt")), "held\n").unwrap();
    }
    let setup = setup();
    let release = setup.release.clone();
    let mut raw = Raw::connect(setup.pipeline).await;
    let id = raw.start(&src, &out).await;
    let (answer, seen) = raw
        .wait_with_token(&id, |m| {
            if m["method"] == "notifications/progress" {
                release.fetch_add(1, Ordering::SeqCst);
            }
        })
        .await;
    assert_eq!(
        answer["result"]["structuredContent"]["state"], "done",
        "{answer}"
    );
    check_progress(&seen, 3.0);
    // The one at the start of the wait and at least two while the run went on.
    assert!(seen.len() >= 3, "{seen:?}");
    assert_eq!(
        seen.last().unwrap()["progress"].as_f64(),
        Some(3.0),
        "{seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn job_cancel_stops_the_run_and_resume_finishes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 5);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let (hold, held, stubborn) = (
        setup.hold.clone(),
        setup.held.clone(),
        setup.stubborn.clone(),
    );
    let client = connect(setup.pipeline).await;
    let id = start(&client, &src, &out).await;

    // Wait until the five quick files are read and z.txt is held.
    let mut steps = 0;
    loop {
        let result = call(&client, "job", json!({ "job_id": id })).await;
        let s = structured(&result).clone();
        if s["progress"]["read"] == 5 && held.load(Ordering::SeqCst) {
            assert_eq!(s["state"], "running", "{s}");
            break;
        }
        steps += 1;
        assert!(steps < 1500, "the run did not reach z.txt: {s}");
        tokio::time::sleep(STEP).await;
    }

    // A cancel without a wait answers at once, while the run still stops (the held read
    // goes on until `stubborn` is cleared): the text says to wait for the state cancelled
    // before the same source is started again.
    stubborn.store(true, Ordering::SeqCst);
    let result = call(&client, "job", json!({ "job_id": id, "cancel": true })).await;
    assert_eq!(structured(&result)["state"], "running", "{result:?}");
    let said = text(&result);
    assert!(said.contains("wait_seconds"), "{said}");
    assert!(said.contains("cancelled"), "{said}");
    stubborn.store(false, Ordering::SeqCst);
    let result = call(&client, "job", json!({ "job_id": id, "wait_seconds": 50 })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["state"], "cancelled", "{s}");
    assert_eq!(run_status(&out, "src").as_deref(), Some("stopped"));

    hold.store(false, Ordering::SeqCst);
    let again = start(&client, &src, &out).await;
    assert_ne!(again, id);
    let result = call(
        &client,
        "job",
        json!({ "job_id": again, "wait_seconds": 50 }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["summary"]["unchanged"], 5, "{s}");
    assert_eq!(s["summary"]["read"], 1, "{s}");
    assert_eq!(run_status(&out, "src").as_deref(), Some("done"));
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_connection_stops_running_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 2);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let held = setup.held.clone();
    let client = connect(setup.pipeline).await;
    start(&client, &src, &out).await;
    let mut steps = 0;
    while !held.load(Ordering::SeqCst) {
        steps += 1;
        assert!(steps < 1500, "the run did not reach z.txt");
        tokio::time::sleep(STEP).await;
    }
    assert_eq!(run_status(&out, "src").as_deref(), Some("running"));

    client.cancel().await.unwrap();
    // rmcp gives running calls up to 5 s after the client is gone before the server ends:
    // 1500 steps of 20 ms leave room for that and for the run to store its status.
    let mut steps = 0;
    while run_status(&out, "src").as_deref() != Some("stopped") {
        steps += 1;
        assert!(
            steps < 1500,
            "the run did not stop: {:?}",
            run_status(&out, "src")
        );
        tokio::time::sleep(STEP).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_job_id_is_a_failed_result() {
    let client = connect(setup().pipeline).await;
    let result = call(&client, "job", json!({ "job_id": "job-77" })).await;
    assert_eq!(result.is_error, Some(true));
    assert!(text(&result).contains("job-77"), "{}", text(&result));
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");

    for args in [
        json!({}),
        json!({ "job_id": 3 }),
        json!({ "job_id": "job-1", "wait_seconds": 51 }),
        json!({ "job_id": "job-1", "cancel": "maybe" }),
    ] {
        let result = call(&client, "job", args.clone()).await;
        assert_eq!(result.is_error, Some(true), "{args}");
        assert_eq!(structured(&result)["status"], "failed", "{args}");
    }
}

/// `serve` returns only once the stopped jobs have stored their state, so a stdio process
/// that ends right after it leaves no run marked as running.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_ends_after_its_jobs_stored_their_state() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 2);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let held = setup.held.clone();
    let pipeline = Arc::new(setup.pipeline);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let (read, write) = tokio::io::split(server_io);
    let server = tokio::spawn(rezzer_mcp::serve_io(pipeline, no_vision(), read, write));
    let client = ().serve(client_io).await.expect("the client connects");
    start(&client, &src, &out).await;
    let mut steps = 0;
    while !held.load(Ordering::SeqCst) {
        steps += 1;
        assert!(steps < 1500, "the run did not reach z.txt");
        tokio::time::sleep(STEP).await;
    }
    client.cancel().await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), server)
        .await
        .expect("the server ends")
        .expect("the server task")
        .expect("the server runs");
    assert_eq!(run_status(&out, "src").as_deref(), Some("stopped"));
}

/// A start that comes after the end of the connection told every job to stop is refused, so
/// no run goes on that nobody stops or waits for.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_after_cancel_all_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 2);
    let jobs = Jobs::new();
    jobs.cancel_all();
    let err = jobs
        .start(Arc::new(setup().pipeline), options(&src, &out))
        .expect_err("refused");
    assert!(err.to_string().contains("stopping"), "{err}");
    assert_eq!(run_status(&out, "src"), None);
}

/// A job started right before the end of the connection is stopped and waited for with the
/// rest.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_all_stops_a_job_that_just_started() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 1);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let jobs = Jobs::new();
    let started = jobs
        .start(Arc::new(setup.pipeline), options(&src, &out))
        .unwrap();
    jobs.cancel_all();
    assert!(jobs.wait_all(Duration::from_secs(30)), "the run ended");
    let status = jobs.status(&started.id).unwrap();
    assert_eq!(status.state, "cancelled", "{status:?}");
    assert_eq!(run_status(&out, "src").as_deref(), Some("stopped"));
}

/// A run that stopped on its own (here its output could not be written) stays failed: a
/// cancel that comes after its end does not make it cancelled.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_after_the_end_keeps_a_failed_job_failed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 0);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let (hold, held) = (setup.hold.clone(), setup.held.clone());
    let jobs = Jobs::new();
    let started = jobs
        .start(Arc::new(setup.pipeline), options(&src, &out))
        .unwrap();
    let mut steps = 0;
    while !held.load(Ordering::SeqCst) {
        steps += 1;
        assert!(steps < 1500, "the run did not reach z.txt");
        tokio::time::sleep(STEP).await;
    }
    // The run folder cannot take the unit's file any more: the run stops with a write error.
    let run_dir = Path::new(&out).join("src");
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    hold.store(false, Ordering::SeqCst);
    assert!(jobs.wait_all(Duration::from_secs(30)), "the run ended");
    let first = jobs.status(&started.id).unwrap();
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(first.state, "failed", "{first:?}");
    assert!(jobs.cancel(&started.id));
    let later = jobs.status(&started.id).unwrap();
    assert_eq!(later.state, "failed", "{later:?}");
}

/// Options for a job of `src` into `out`, as `rez` makes them.
fn options(src: &str, out: &str) -> ConvertOptions {
    ConvertOptions {
        source: ConvertSource::Path(src.into()),
        output: out.into(),
        request: Request::default(),
        workers: 2,
        include_hidden: false,
        progress: Arc::new(ProgressCell::new()),
        hooks: TestHooks::default(),
    }
}

/// Waits for the job `id` to end (up to 50 s) and gives its structured state.
async fn wait_done(client: &RunningService<RoleClient, ()>, id: &str) -> Value {
    let result = call(client, "job", json!({ "job_id": id, "wait_seconds": 50 })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    structured(&result).clone()
}

/// The addresses of a `list` result.
fn addresses(s: &Value) -> Vec<String> {
    s["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items: {s}"))
        .iter()
        .map(|i| i["address"].as_str().expect("an address").to_string())
        .collect()
}

/// The Markdown body after the frontmatter.
fn body(markdown: &str) -> &str {
    markdown
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map_or(markdown, |(_, body)| body)
        .trim_start()
}

#[tokio::test(flavor = "multi_thread")]
async fn navigation_after_a_job_lists_and_reads() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 3);
    let client = connect(setup().pipeline).await;
    let id = start(&client, &src, &out).await;
    assert_eq!(wait_done(&client, &id).await["state"], "done");

    let result = call(
        &client,
        "list",
        json!({ "output_dir": out, "address": "src" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "ok", "{s}");
    assert_eq!(s["address"], "src", "{s}");
    assert_eq!(s["total"], 3, "{s}");
    assert_eq!(s["page"], 1, "{s}");
    assert_eq!(s["pages"], 1, "{s}");
    assert_eq!(s["journal_cut"], false, "{s}");
    assert_eq!(s["entries_skipped"], 0, "{s}");
    let units = addresses(s);
    assert_eq!(units.len(), 3, "{s}");
    assert!(units.iter().all(|a| a.starts_with("src/")), "{units:?}");
    assert_eq!(s["items"][0]["kind"], "unit", "{s}");
    assert!(
        text(&result).contains("Page 1 of 1, 3 items"),
        "{}",
        text(&result)
    );

    // Without an address the only run is listed as its root, the same as with "src".
    let result = call(&client, "list", json!({ "output_dir": out })).await;
    assert_eq!(addresses(structured(&result)), units);

    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": units[0] }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "ok", "{s}");
    assert_eq!(s["address"], units[0].as_str(), "{s}");
    assert_eq!(s["page"], 1, "{s}");
    assert_eq!(s["pages"], 1, "{s}");
    assert!(text(&result).starts_with("---\n"), "{}", text(&result));
    // The page is in the text only; the structured content holds its metadata.
    assert!(s.get("markdown").is_none(), "{s}");

    let result = call(&client, "overview", json!({ "output_dir": out })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "ok", "{s}");
    assert_eq!(s["address"], "src", "{s}");
    let overview = text(&result);
    assert!(overview.starts_with("---\n"), "{overview}");
    assert!(
        !body(overview).starts_with(rezzer_render::LABEL_NOT_FINISHED),
        "{overview}"
    );

    // A unit has no overview: the message of the navigation core says to read it.
    let result = call(
        &client,
        "overview",
        json!({ "output_dir": out, "address": units[0] }),
    )
    .await;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    assert!(
        text(&result).contains("read it with read"),
        "{}",
        text(&result)
    );

    // A page past the end is a failed result that names the pages there are.
    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": units[0], "page": 2 }),
    )
    .await;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    assert_eq!(structured(&result)["status"], "failed");
    assert!(text(&result).contains("has 1 page"), "{}", text(&result));
}

/// A text cut into pages says which page it is and how to get the next one, in the text the
/// agent reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_page_says_page_n_of_m() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 0);
    let paragraphs: String = (0..400)
        .map(|i| format!("Paragraph {i} has a few words in it.\n\n"))
        .collect();
    std::fs::write(Path::new(&src).join("long.md"), paragraphs).unwrap();
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_markdown::MarkdownReader));
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    config.limits.page_tokens = 1000;
    let client = connect(Pipeline::new(config, registry)).await;
    let id = start(&client, &src, &out).await;
    assert_eq!(wait_done(&client, &id).await["state"], "done");

    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/long.md" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    let pages = s["pages"].as_u64().expect("pages");
    assert!(pages > 1, "{s}");
    let said = text(&result);
    assert!(
        said.contains(&format!("Page 1 of {pages}. Call read again with page: 2")),
        "{said}"
    );
    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/long.md", "page": pages }),
    )
    .await;
    assert_eq!(structured(&result)["page"], pages);
    assert!(
        text(&result).ends_with(&format!("Page {pages} of {pages}.\n")),
        "{}",
        text(&result)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn navigation_tools_refuse_addresses_that_leave_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 1);
    std::fs::write(dir.path().join("x.md"), "secret\n").unwrap();
    let client = connect(setup().pipeline).await;
    let id = start(&client, &src, &out).await;
    assert_eq!(wait_done(&client, &id).await["state"], "done");

    for (tool, address) in [
        ("read", "../x"),
        ("read", "src/../../x"),
        ("read", "/x"),
        ("list", "../x"),
        ("overview", "src/.."),
    ] {
        let result = call(
            &client,
            tool,
            json!({ "output_dir": out, "address": address }),
        )
        .await;
        assert_eq!(result.is_error, Some(true), "{tool} {address}: {result:?}");
        let said = text(&result);
        assert!(said.contains("is not valid"), "{tool} {address}: {said}");
        assert!(!said.contains("secret"), "{said}");
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{s}");
        assert_eq!(s["message"], said, "{s}");
    }

    // Bad arguments are failed results with a structured object too.
    for (tool, args) in [
        ("read", json!({ "output_dir": out })),
        ("read", json!({ "address": "src" })),
        ("list", json!({})),
        ("overview", json!({ "output_dir": "relative/out" })),
        ("list", json!({ "output_dir": out, "page": 0 })),
        ("list", json!({ "output_dir": out, "page": "two" })),
        ("overview", json!({ "output_dir": out, "address": 3 })),
        (
            "read",
            json!({ "output_dir": dir.path().join("none"), "address": "src/a" }),
        ),
    ] {
        let result = call(&client, tool, args.clone()).await;
        assert_eq!(result.is_error, Some(true), "{tool} {args}: {result:?}");
        assert_eq!(structured(&result)["status"], "failed", "{tool} {args}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_list_names_the_new_tools_with_schemas() {
    let client = connect(setup().pipeline).await;
    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    for name in ["job", "list", "overview", "read"] {
        assert!(names.contains(&name), "{names:?}");
    }
    for name in ["overview", "list", "read"] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        let properties = &tool.input_schema["properties"];
        for key in ["output_dir", "address", "page"] {
            assert!(
                properties.get(key).is_some(),
                "{name} lacks {key}: {properties}"
            );
        }
        let description = tool.description.as_deref().unwrap_or_default();
        assert!(description.contains("output_dir"), "{name}: {description}");
        assert!(!description.contains(" - "), "{name}: {description}");
        let required = tool.input_schema["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {:?}", tool.input_schema));
        assert!(
            required.contains(&json!("output_dir")),
            "{name}: {required:?}"
        );
        let output = tool.output_schema.as_ref().expect("an output schema");
        assert!(
            output["properties"].get("markdown").is_none(),
            "{name}: {output:?}"
        );
        assert_eq!(output["type"], "object", "{name}");
        let fields = &output["properties"];
        for key in ["status", "address", "page", "pages"] {
            assert!(fields.get(key).is_some(), "{name} lacks {key}: {fields}");
        }
    }
    let list = tools.iter().find(|t| t.name == "list").unwrap();
    let fields = &list.output_schema.as_ref().unwrap()["properties"];
    for key in ["total", "items", "journal_cut", "entries_skipped"] {
        assert!(fields.get(key).is_some(), "list lacks {key}: {fields}");
    }
    let info = client.peer_info().expect("server info");
    let instructions = info.instructions.as_deref().expect("instructions");
    for word in ["output_dir", "overview", "list", "read"] {
        assert!(instructions.contains(word), "{instructions}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn navigation_during_a_running_job_shows_what_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 2);
    std::fs::write(Path::new(&src).join("s1.txt"), "held\n").unwrap();
    let setup = setup();
    let release = setup.release.clone();
    let client = connect(setup.pipeline).await;
    let id = start(&client, &src, &out).await;

    let mut steps = 0;
    loop {
        let result = call(&client, "job", json!({ "job_id": id })).await;
        let s = structured(&result).clone();
        if s["progress"]["read"] == 2 {
            assert_eq!(s["state"], "running", "{s}");
            break;
        }
        steps += 1;
        assert!(steps < 1500, "the run did not read the quick files: {s}");
        tokio::time::sleep(STEP).await;
    }

    let result = call(&client, "overview", json!({ "output_dir": out })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let overview = text(&result);
    assert!(
        body(overview).starts_with(rezzer_render::LABEL_NOT_FINISHED),
        "{overview}"
    );
    let result = call(
        &client,
        "list",
        json!({ "output_dir": out, "address": "src" }),
    )
    .await;
    let units = addresses(structured(&result));
    assert_eq!(units, ["src/f000.txt", "src/f001.txt"], "{result:?}");
    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/f000.txt" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");

    release.store(1, Ordering::SeqCst);
    assert_eq!(wait_done(&client, &id).await["state"], "done");
    // The server opens the output again for each call, so it sees the finished run.
    let result = call(&client, "overview", json!({ "output_dir": out })).await;
    let overview = text(&result);
    assert!(
        !body(overview).starts_with(rezzer_render::LABEL_NOT_FINISHED),
        "{overview}"
    );
    let result = call(
        &client,
        "list",
        json!({ "output_dir": out, "address": "src" }),
    )
    .await;
    assert_eq!(structured(&result)["total"], 3);
}

/// A ZIP archive with the files `(name, text)`, as bytes.
fn zip_bytes(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn data_uri(name: Option<&str>, bytes: &[u8]) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    match name {
        Some(name) => format!("data:application/zip;name={name};base64,{encoded}"),
        None => format!("data:application/zip;base64,{encoded}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_data_uri_with_output_dir_starts_a_job() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let out = out.to_string_lossy().into_owned();
    let client = connect(setup().pipeline).await;
    let zip = zip_bytes(&[("a.txt", "hello\n"), ("b.txt", "world\n")]);
    let uri = data_uri(Some("docs.zip"), &zip);

    let result = call(&client, "rez", json!({ "file": uri, "output_dir": out })).await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let s = structured(&result);
    assert_eq!(s["status"], "started", "{s}");
    assert_eq!(s["address"], "docs.zip", "{s}");
    assert_eq!(s["output_dir"], out.as_str(), "{s}");
    assert!(text(&result).contains("docs.zip"), "{}", text(&result));
    let id = s["job_id"].as_str().unwrap().to_string();
    let s = wait_done(&client, &id).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["summary"]["read"], 2, "{s}");
    let result = call(
        &client,
        "list",
        json!({ "output_dir": out, "address": "docs.zip" }),
    )
    .await;
    let units = addresses(structured(&result));
    assert_eq!(units, ["docs.zip/a.txt", "docs.zip/b.txt"], "{result:?}");

    // The same bytes again: nothing changed.
    let result = call(&client, "rez", json!({ "file": uri, "output_dir": out })).await;
    let again = structured(&result)["job_id"].as_str().unwrap().to_string();
    let s = wait_done(&client, &again).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["summary"]["unchanged"], 2, "{s}");
    assert_eq!(s["summary"]["read"], 0, "{s}");

    // Other bytes with the same name are another source: the job fails and says so.
    let other = data_uri(Some("docs.zip"), &zip_bytes(&[("c.txt", "other\n")]));
    let result = call(&client, "rez", json!({ "file": other, "output_dir": out })).await;
    assert_eq!(structured(&result)["status"], "started", "{result:?}");
    let id = structured(&result)["job_id"].as_str().unwrap().to_string();
    let s = wait_done(&client, &id).await;
    assert_eq!(s["state"], "failed", "{s}");
    let message = s["message"].as_str().unwrap_or_default();
    assert!(message.contains("with other bytes"), "{s}");
    assert!(message.contains("another output folder"), "{s}");

    // Without a name the archive is upload.zip.
    let result = call(
        &client,
        "rez",
        json!({ "file": data_uri(None, &zip), "output_dir": out }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["status"], "started", "{s}");
    assert_eq!(s["address"], "upload.zip", "{s}");
    let id = s["job_id"].as_str().unwrap().to_string();
    assert_eq!(wait_done(&client, &id).await["state"], "done");

    // A file sent inline that is not a plain ZIP archive keeps the single-document bundle in
    // output_dir, as before jobs: no job, and no "is one file" message of the CLI.
    let single = dir.path().join("single");
    std::fs::create_dir(&single).unwrap();
    let single = single.to_string_lossy().into_owned();
    let result = call(
        &client,
        "rez",
        json!({ "file": "data:text/plain;name=a.txt;base64,aGVsbG8K", "output_dir": single }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert!(!text(&result).contains("is one file"), "{}", text(&result));
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert!(s.get("job_id").is_none(), "{s}");
    let main = Path::new(&single).join("a.txt.md");
    assert_eq!(s["main_file"], main.to_string_lossy().as_ref(), "{s}");
    assert!(main.is_file(), "{s}");
    // page applies to it as to any file read.
    let result = call(
        &client,
        "rez",
        json!({ "file": "data:text/plain;name=a.txt;base64,aGVsbG8K", "output_dir": single, "page": 1 }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert_eq!(structured(&result)["page"], 1);
    // include_hidden still applies to a folder or a ZIP archive only.
    let result = call(
        &client,
        "rez",
        json!({ "file": "data:text/plain;name=a.txt;base64,aGVsbG8K", "output_dir": single, "include_hidden": true }),
    )
    .await;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    assert!(
        text(&result).contains("include_hidden"),
        "{}",
        text(&result)
    );

    // An office file is a ZIP file too, but it detects as its own format: one document, no
    // job.
    let docx = zip_bytes(&[
        ("[Content_Types].xml", "<Types/>"),
        ("word/document.xml", "<w:document/>"),
    ]);
    assert_ne!(
        rezzer_detect::detect("report.docx", &docx).0,
        FormatId::Zip,
        "the fixture detects as an office file"
    );
    let result = call(
        &client,
        "rez",
        json!({ "file": data_uri(Some("report.docx"), &docx), "output_dir": single }),
    )
    .await;
    let s = structured(&result);
    assert_ne!(s["status"], "started", "{s}");
    assert!(s.get("job_id").is_none(), "{s}");
    assert!(!Path::new(&single).join("report.docx").exists());

    // page does not apply to a ZIP archive sent with output_dir.
    let result = call(
        &client,
        "rez",
        json!({ "file": uri, "output_dir": out, "page": 2 }),
    )
    .await;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    assert!(
        text(&result).contains("page does not apply"),
        "{}",
        text(&result)
    );
}

/// An address in another letter case is not the run, unit or state folder it resembles, as
/// in the CLI: nothing is at it, even on a file system that ignores case.
#[tokio::test(flavor = "multi_thread")]
async fn navigation_refuses_case_variant_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 1);
    let client = connect(setup().pipeline).await;
    let id = start(&client, &src, &out).await;
    assert_eq!(wait_done(&client, &id).await["state"], "done");
    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/f000.txt" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");

    for (tool, address) in [
        ("read", "SRC/f000.txt"),
        ("read", "src/F000.TXT"),
        ("read", "src/.REZZER/run.json"),
        ("read", "Src/.rezzer/journal"),
        ("list", "SRC"),
        ("overview", "Src"),
    ] {
        let result = call(
            &client,
            tool,
            json!({ "output_dir": out, "address": address }),
        )
        .await;
        assert_eq!(result.is_error, Some(true), "{tool} {address}: {result:?}");
        let said = text(&result);
        assert!(said.contains("nothing is at"), "{tool} {address}: {said}");
        assert_eq!(structured(&result)["status"], "failed", "{tool} {address}");
    }
}

/// Walk losses (a hidden file, a hidden folder, a link) are journal keys: nothing is skipped
/// as unsafe, the live overview counts them as the stored one does, and the not-read page the
/// overview links is read at its address.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn walk_losses_count_and_the_not_read_page_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 2);
    let src_path = Path::new(&src);
    std::fs::write(src_path.join(".DS_Store"), "finder\n").unwrap();
    std::fs::create_dir(src_path.join(".git")).unwrap();
    std::fs::write(src_path.join(".git/HEAD"), "ref\n").unwrap();
    std::os::unix::fs::symlink(src_path.join("f000.txt"), src_path.join("link.txt")).unwrap();
    let client = connect(setup().pipeline).await;
    let id = start(&client, &src, &out).await;
    assert_eq!(wait_done(&client, &id).await["state"], "done");

    let result = call(
        &client,
        "list",
        json!({ "output_dir": out, "address": "src" }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["entries_skipped"], 0, "{s}");
    assert_eq!(s["not_read"], "src/_not-read", "{s}");
    assert!(!text(&result).contains("skipped"), "{}", text(&result));

    let not_read_row = |overview: &str| {
        overview
            .lines()
            .find(|l| l.starts_with("| Not read |"))
            .unwrap_or_else(|| panic!("{overview}"))
            .to_string()
    };
    let result = call(&client, "overview", json!({ "output_dir": out })).await;
    let stored = text(&result).to_string();
    assert!(not_read_row(&stored).contains('3'), "{stored}");
    assert!(stored.contains("read src/_not-read"), "{stored}");
    std::fs::remove_file(Path::new(&out).join("src/_overview.md")).unwrap();
    let result = call(&client, "overview", json!({ "output_dir": out })).await;
    assert_eq!(not_read_row(text(&result)), not_read_row(&stored));

    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/_not-read" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert!(text(&result).contains("src/link.txt"), "{}", text(&result));
    let result = call(
        &client,
        "read",
        json!({ "output_dir": out, "address": "src/link.txt" }),
    )
    .await;
    assert_eq!(result.is_error, Some(true), "{result:?}");
    let said = text(&result);
    assert!(
        said.contains("symbolic link") && said.contains("src/_not-read"),
        "{said}"
    );
}

/// A folder `src<n>` with one held file `z.txt`, and its output folder `out<n>`.
fn held_source(root: &Path, n: usize) -> (String, String) {
    let src = root.join(format!("src{n}"));
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("z.txt"), "last\n").unwrap();
    let out = root.join(format!("out{n}"));
    (
        src.to_string_lossy().into_owned(),
        out.to_string_lossy().into_owned(),
    )
}

/// The server runs at most `MAX_RUNNING_JOBS` jobs at once: one more start is refused with a
/// message that says what to do, and a job that ended frees its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_past_the_running_cap_is_refused_until_a_job_ends() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let hold = setup.hold.clone();
    let pipeline = Arc::new(setup.pipeline);
    let jobs = Jobs::new();
    for n in 0..MAX_RUNNING_JOBS {
        let (src, out) = held_source(dir.path(), n);
        jobs.start(Arc::clone(&pipeline), options(&src, &out))
            .unwrap_or_else(|e| panic!("start {n} under the cap: {e}"));
    }
    let (src, out) = held_source(dir.path(), MAX_RUNNING_JOBS);
    let err = jobs
        .start(Arc::clone(&pipeline), options(&src, &out))
        .expect_err("one past the cap is refused");
    let text = err.to_string();
    assert!(
        text.contains(&format!("already runs {MAX_RUNNING_JOBS} jobs")) && text.contains("job"),
        "{text}"
    );
    assert_eq!(run_status(&out, &format!("src{MAX_RUNNING_JOBS}")), None);
    hold.store(false, Ordering::SeqCst);
    assert!(jobs.wait_all(Duration::from_secs(30)), "the runs ended");
    jobs.start(Arc::clone(&pipeline), options(&src, &out))
        .expect("a place is free again");
    assert!(jobs.wait_all(Duration::from_secs(30)));
}

/// A second job on the output and run address of a job that is still working is refused at
/// once, with the words the CLI uses for a held output; another output is fine.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_job_on_a_held_output_is_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 1);
    std::fs::write(Path::new(&src).join("z.txt"), "last\n").unwrap();
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    let hold = setup.hold.clone();
    let pipeline = Arc::new(setup.pipeline);
    let jobs = Jobs::new();
    jobs.start(Arc::clone(&pipeline), options(&src, &out))
        .unwrap();
    let err = jobs
        .start(Arc::clone(&pipeline), options(&src, &out))
        .expect_err("the output is held by the first job");
    // Resolved as the jobs resolve it: on Windows without the `\\?\` prefix.
    let run = rezzer_pipeline::strip_verbatim(std::fs::canonicalize(&out).unwrap()).join("src");
    assert_eq!(
        err.to_string(),
        rezzer_collection::ConvertError::Locked { run }.to_string()
    );
    hold.store(false, Ordering::SeqCst);
    assert!(jobs.wait_all(Duration::from_secs(30)));
    // Over now: the same output starts again.
    jobs.start(Arc::clone(&pipeline), options(&src, &out))
        .unwrap();
    assert!(jobs.wait_all(Duration::from_secs(30)));
}

/// When a job does not stop within the wait at the end of the connection, its run folder is
/// named in one line for stderr.
#[tokio::test(flavor = "multi_thread")]
async fn runs_that_do_not_stop_in_time_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = held_source(dir.path(), 0);
    let setup = setup();
    setup.hold.store(true, Ordering::SeqCst);
    setup.stubborn.store(true, Ordering::SeqCst);
    let (hold, held) = (setup.hold.clone(), setup.held.clone());
    let jobs = Jobs::new();
    jobs.start(Arc::new(setup.pipeline), options(&src, &out))
        .unwrap();
    let mut steps = 0;
    while !held.load(Ordering::SeqCst) {
        steps += 1;
        assert!(steps < 1500, "the run did not reach z.txt");
        tokio::time::sleep(STEP).await;
    }
    jobs.cancel_all();
    assert!(!jobs.wait_all(Duration::from_millis(50)));
    let working = jobs.still_working();
    let run = rezzer_pipeline::strip_verbatim(std::fs::canonicalize(&out).unwrap()).join("src0");
    assert_eq!(working, std::slice::from_ref(&run));
    let line = stop_wait_line(&working, Duration::from_secs(10)).expect("a line");
    assert!(!line.contains('\n'), "{line}");
    assert!(
        line.contains(&run.display().to_string()) && line.contains("10 seconds"),
        "{line}"
    );
    hold.store(false, Ordering::SeqCst);
    assert!(jobs.wait_all(Duration::from_secs(30)));
    assert!(jobs.still_working().is_empty());
    assert_eq!(stop_wait_line(&[], Duration::from_secs(10)), None);
}
