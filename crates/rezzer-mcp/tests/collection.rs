// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Folder and ZIP jobs through the MCP server: `rez` starts them, `job` reports, waits on
//! and cancels them. An in-process client over a duplex transport, as in `tests/mcp.rs`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rezzer_limits::Budget;
use rezzer_model::{
    Completeness, Document, FormatId, ReadOptions, ReadOutcome, Reader, Registry, Source,
    source_info,
};
use rezzer_pipeline::{Config, Pipeline};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

/// How long one poll step of a test waits. The loops count steps, so a test that goes wrong
/// ends after `steps * STEP` at the latest instead of hanging.
const STEP: Duration = Duration::from_millis(20);

/// A text reader that answers at once, except for a file named `z.txt` while `hold` is set:
/// that read waits until its budget is cancelled (at most `HOLD_STEPS` steps), as a long read
/// that a stop cuts.
struct Gate {
    hold: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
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
            while !budget.is_cancelled() && steps < HOLD_STEPS {
                std::thread::sleep(Duration::from_millis(5));
                steps += 1;
            }
            completeness = Completeness::Partial;
        }
        ReadOutcome {
            blobs: Vec::new(),
            document: Document::new(source_info(src)),
            completeness,
        }
    }
}

struct Setup {
    pipeline: Pipeline,
    /// While set, the read of `z.txt` waits for a cancel.
    hold: Arc<AtomicBool>,
    /// Set once a read of `z.txt` is waiting.
    held: Arc<AtomicBool>,
}

fn setup() -> Setup {
    let hold = Arc::new(AtomicBool::new(false));
    let held = Arc::new(AtomicBool::new(false));
    let mut registry = Registry::new();
    registry.register(Box::new(Gate {
        hold: hold.clone(),
        held: held.clone(),
    }));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Setup {
        pipeline: Pipeline::new(config, registry),
        hold,
        held,
    }
}

async fn connect(pipeline: Pipeline) -> RunningService<RoleClient, ()> {
    let pipeline = Arc::new(pipeline);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let (read, write) = tokio::io::split(server_io);
    tokio::spawn(async move {
        rezzer_mcp::serve_io(pipeline, read, write)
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
        before.push(message);
    }
}

// The rmcp client puts a progress token of its own on every request, so this test speaks
// JSON-RPC itself to send the token "t1".
#[tokio::test(flavor = "multi_thread")]
async fn job_wait_sends_progress_with_the_callers_token() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out) = folder(dir.path(), 50);
    let pipeline = Arc::new(setup().pipeline);
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let (server_read, server_write) = tokio::io::split(server_io);
    tokio::spawn(async move {
        let _ = rezzer_mcp::serve_io(pipeline, server_read, server_write).await;
    });
    let (read, mut write) = tokio::io::split(client_io);
    let mut read = tokio::io::BufReader::new(read);
    send_line(
        &mut write,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "raw", "version": "0" }
        }}),
    )
    .await;
    answer_to(&mut read, 1).await;
    send_line(
        &mut write,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    send_line(
        &mut write,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "rez", "arguments": { "path": src, "output_dir": out }
        }}),
    )
    .await;
    let (started, _) = answer_to(&mut read, 2).await;
    let id = started["result"]["structuredContent"]["job_id"]
        .as_str()
        .unwrap_or_else(|| panic!("a job id: {started}"))
        .to_string();
    send_line(
        &mut write,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "job",
            "arguments": { "job_id": id, "wait_seconds": 50 },
            "_meta": { "progressToken": "t1" }
        }}),
    )
    .await;
    let (answer, before) = answer_to(&mut read, 3).await;
    assert_eq!(
        answer["result"]["structuredContent"]["state"], "done",
        "{answer}"
    );
    let seen: Vec<&Value> = before
        .iter()
        .filter(|m| m["method"] == "notifications/progress")
        .map(|m| &m["params"])
        .collect();
    assert!(
        !seen.is_empty(),
        "at least one progress notification: {before:?}"
    );
    let mut last = None;
    for p in &seen {
        assert_eq!(p["progressToken"], "t1", "{seen:?}");
        let progress = p["progress"].as_f64().expect("a progress number");
        assert!(last.is_none_or(|l| progress > l), "increasing: {seen:?}");
        last = Some(progress);
        if let Some(total) = p.get("total") {
            assert_eq!(total.as_f64(), Some(50.0), "{seen:?}");
        }
        assert!(p["message"].is_string(), "{seen:?}");
    }
    assert_eq!(
        seen.last().unwrap()["total"].as_f64(),
        Some(50.0),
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
    let (hold, held) = (setup.hold.clone(), setup.held.clone());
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

    let result = call(
        &client,
        "job",
        json!({ "job_id": id, "cancel": true, "wait_seconds": 50 }),
    )
    .await;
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
    let server = tokio::spawn(rezzer_mcp::serve_io(pipeline, read, write));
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
