// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vision option over MCP: the tool list that follows the install, the failed result
//! without the model, progress, tasks, cancel and the one-job queue. A raw JSON-RPC client
//! sees exactly what is on the wire and in which order; the engine is the scripted fake. No
//! test waits on time: each waits on a channel or on an answer of the server.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};

use pagevision::model::{ALL_FILES, ModelFiles};
use pagevision::{PageError, PageResult, Region, Regions, StopHook};
use rezzer_limits::{Budget, CancelToken};
use rezzer_mcp::skill::{SKILL_MD, SKILL_URI};
use rezzer_model::{
    Anchor, Asset, Block, Completeness, Document, FormatId, Png, ReadOptions, ReadOutcome, Reader,
    Registry, SectionKind, Source, TargetKind, VisionTarget, source_info,
};
use rezzer_pipeline::{Config, Pipeline};
use rezzer_vision::{
    FakeAnswer, FakeEngine, MARKER, NOT_INSTALLED, ProgressFn, READ_DONE, VisionClock,
    VisionConfig, VisionEngine, VisionError, VisionService, WAITING, paragraph, write_marker,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

// ---------------------------------------------------------------------------------------------
// The engine of a test: a fake behind a recorder, found by the model folder of the test.

/// What one engine `read` call ended with: `ok` or the error.
type Log = Arc<Mutex<Vec<String>>>;

/// The fake engine with a log of how each `read` ended, and a channel that hears each end.
struct Recorded {
    inner: FakeEngine,
    log: Log,
    ended: Option<mpsc::Sender<String>>,
}

impl VisionEngine for Recorded {
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }
    fn fingerprint(&self) -> pagevision::Fingerprint {
        self.inner.fingerprint()
    }
    fn regions(&mut self, png: &[u8]) -> Result<Regions, PageError> {
        self.inner.regions(png)
    }
    fn read(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        let result = self.inner.read(png, regions, stop);
        let end = match &result {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("{e:?}"),
        };
        self.log.lock().unwrap().push(end.clone());
        if let Some(ended) = &self.ended {
            let _ = ended.send(end);
        }
        result
    }
}

type Maker = Box<dyn FnMut() -> Box<dyn VisionEngine> + Send>;

/// The engine maker of each test, by its model folder. The loader is a plain `fn`, so it
/// finds the test's maker through the folder in the settings.
static MAKERS: LazyLock<Mutex<HashMap<PathBuf, Maker>>> = LazyLock::new(Mutex::default);

fn loader(_: &ModelFiles, cfg: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    let dir = cfg.model_dir.clone().expect("a test model folder");
    let mut makers = MAKERS.lock().unwrap();
    let make = makers.get_mut(&dir).expect("a maker for this folder");
    Ok(make())
}

/// One test's model folder, its service and what its engine did.
struct Vision {
    dir: tempfile::TempDir,
    service: Arc<VisionService>,
    loads: Arc<AtomicUsize>,
    log: Log,
}

impl Vision {
    /// A model folder with the four files but no marker: not installed. The engine answers
    /// with `script`; `hook` runs at each of its stop checks; `ended` hears each read end.
    fn new(
        script: Vec<FakeAnswer>,
        hook: Option<Box<dyn Fn() + Send>>,
        ended: Option<mpsc::Sender<String>>,
    ) -> Vision {
        let dir = tempfile::tempdir().unwrap();
        for f in ALL_FILES {
            std::fs::write(dir.path().join(f.local), f.local).unwrap();
        }
        let loads = Arc::new(AtomicUsize::new(0));
        let log: Log = Arc::default();
        let mut parts = Some((script, hook, ended));
        let (count, record) = (loads.clone(), log.clone());
        let maker: Maker = Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let (script, hook, ended) = parts.take().expect("the engine loads once per test");
            let mut inner = FakeEngine::new(script);
            if let Some(hook) = hook {
                inner = inner.on_check(hook);
            }
            Box::new(Recorded {
                inner,
                log: record.clone(),
                ended,
            })
        });
        MAKERS
            .lock()
            .unwrap()
            .insert(dir.path().to_path_buf(), maker);
        let cfg = VisionConfig {
            model_dir: Some(dir.path().to_path_buf()),
            ..VisionConfig::default()
        };
        let service = Arc::new(
            VisionService::new(Some(loader), cfg, VisionClock::manual().0)
                .with_memory_probe(|| None),
        );
        Vision {
            dir,
            service,
            loads,
            log,
        }
    }

    /// The same, with the model installed.
    fn installed(
        script: Vec<FakeAnswer>,
        hook: Option<Box<dyn Fn() + Send>>,
        ended: Option<mpsc::Sender<String>>,
    ) -> Vision {
        let v = Vision::new(script, hook, ended);
        v.install();
        v
    }

    fn install(&self) {
        write_marker(self.dir.path()).unwrap();
    }

    fn uninstall(&self) {
        std::fs::remove_file(self.dir.path().join(MARKER)).unwrap();
    }

    fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }

    fn reads(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

/// A hook that, at the first stop check, says so on `started` and then waits for `release`
/// (or for nothing, when `release` is `None`). Later checks pass at once.
fn gate(
    started: mpsc::Sender<()>,
    release: Option<mpsc::Receiver<()>>,
) -> Option<Box<dyn Fn() + Send>> {
    let first = AtomicBool::new(true);
    let release = Mutex::new(release);
    Some(Box::new(move || {
        if first.swap(false, Ordering::SeqCst) {
            let _ = started.send(());
            if let Some(release) = release.lock().unwrap().as_ref() {
                let _ = release.recv();
            }
        }
    }))
}

/// Waits on a std channel without blocking the runtime.
async fn recv<T: Send + 'static>(rx: mpsc::Receiver<T>) -> (T, mpsc::Receiver<T>) {
    tokio::task::spawn_blocking(move || (rx.recv().expect("a message"), rx))
        .await
        .unwrap()
}

fn read_ok() -> FakeAnswer {
    FakeAnswer::Blocks(vec![paragraph("model text")])
}

/// An answer the engine gives after `n` stop checks; a cancel ends it before.
fn stall(n: u64) -> FakeAnswer {
    FakeAnswer::StallTokens(n)
}

// ---------------------------------------------------------------------------------------------
// The file: a scanned page and a page with a picture.

fn png() -> Png {
    let img = image::RgbImage::from_pixel(200, 280, image::Rgb([255, 255, 255]));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    Png(out.into())
}

fn asset(id: &str) -> Asset {
    Asset {
        id: id.to_string(),
        path: None,
        sha256: "0".repeat(64),
        mime: "image/png".to_string(),
        caption: None,
        alt: None,
        needs_vision: true,
        codes: Vec::new(),
        code_unread: false,
        shows: None,
        vision_note: None,
    }
}

fn page(n: u32, asset: &str) -> Block {
    Block::Section {
        kind: SectionKind::Page,
        title: None,
        anchor: Some(Anchor(format!("p{n}"))),
        blocks: vec![Block::Media {
            asset: asset.to_string(),
            alt: None,
            anchor: Some(Anchor(format!("p{n}:m1"))),
        }],
    }
}

fn target(id: &str, page: u32, kind: TargetKind) -> VisionTarget {
    VisionTarget {
        id: id.to_string(),
        part: id.to_string(),
        page,
        kind,
        render: png(),
        bbox_px: None,
        needs_vision: true,
        skip: None,
        after: Some(Anchor(format!("p{page}:m1"))),
        scope: None,
    }
}

/// Reads any text file as two pages: `page-1` a scan, `page-2-pic-1` a picture on page 2.
struct Pictures;

impl Reader for Pictures {
    fn id(&self) -> &'static str {
        "pictures"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        document.assets = vec![asset("page-1"), asset("page-2-pic-1")];
        document.body = vec![page(1, "page-1"), page(2, "page-2-pic-1")];
        let targets = match opts.vision {
            Some(_) => vec![
                target("page-1", 1, TargetKind::ScanPage),
                target("page-2-pic-1", 2, TargetKind::Picture),
            ],
            None => Vec::new(),
        };
        ReadOutcome {
            blobs: Vec::new(),
            targets,
            document,
            completeness: Completeness::Complete,
        }
    }
}

fn file() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scan.txt");
    std::fs::write(&path, "x\n").unwrap();
    let path = path.to_string_lossy().into_owned();
    (dir, path)
}

// ---------------------------------------------------------------------------------------------
// A raw JSON-RPC client.

const TASKS: &str = "io.modelcontextprotocol/tasks";
const INLINE: &str = "2026-07-28";

/// The versions a client may ask for in `initialize`. `2026-07-28` has no `initialize`: a
/// client that asks for it there gets 2025-11-25, so every one of these is a session of the
/// `initialize` lifecycle. A 2026-07-28 session starts without `initialize` ([`Raw::inline`]).
const HANDSHAKE_VERSIONS: [&str; 5] = [
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];

/// A client that writes JSON-RPC lines and keeps every notification it reads.
struct Raw {
    write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    read: tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    next_id: u64,
    /// The `_meta` of every request of a 2026-07-28 session; `None` for an `initialize` one.
    inline: Option<Value>,
    /// The notifications read so far, in order.
    seen: Vec<Value>,
}

fn serve(path_registry: Registry, vision: &Vision) -> tokio::io::DuplexStream {
    let config = Config {
        cache: false,
        ..Config::default()
    };
    let service = vision.service.clone();
    let pipeline = Arc::new(Pipeline::new(config, path_registry).with_vision(service.clone()));
    let (server_io, client_io) = tokio::io::duplex(1 << 20);
    let (read, write) = tokio::io::split(server_io);
    tokio::spawn(async move {
        let _ = rezzer_mcp::serve_io(pipeline, service, read, write).await;
    });
    client_io
}

fn pictures() -> Registry {
    let mut registry = Registry::new();
    registry.register(Box::new(Pictures));
    registry
}

fn client_capabilities(tasks: bool) -> Value {
    if tasks {
        json!({ "extensions": { TASKS: {} } })
    } else {
        json!({})
    }
}

impl Raw {
    fn over(io: tokio::io::DuplexStream, inline: Option<Value>) -> Raw {
        let (read, write) = tokio::io::split(io);
        Raw {
            write,
            read: tokio::io::BufReader::new(read),
            next_id: 0,
            inline,
            seen: Vec::new(),
        }
    }

    /// A session of the `initialize` lifecycle that asked for `version`.
    async fn initialize(vision: &Vision, version: &str, tasks: bool) -> Raw {
        Raw::initialize_with(pictures(), vision, version, tasks).await
    }

    /// [`Raw::initialize`] with the readers of `registry`.
    async fn initialize_with(
        registry: Registry,
        vision: &Vision,
        version: &str,
        tasks: bool,
    ) -> Raw {
        let mut raw = Raw::over(serve(registry, vision), None);
        let answer = raw
            .request(
                "initialize",
                json!({
                    "protocolVersion": version,
                    "capabilities": client_capabilities(tasks),
                    "clientInfo": { "name": "raw", "version": "0" }
                }),
            )
            .await;
        assert!(answer["result"]["protocolVersion"].is_string(), "{answer}");
        raw.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        raw
    }

    /// A 2026-07-28 session: no `initialize`, every request says who it is in `_meta`.
    fn inline(vision: &Vision, tasks: bool) -> Raw {
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion": INLINE,
            "io.modelcontextprotocol/clientCapabilities": client_capabilities(tasks),
            "io.modelcontextprotocol/clientInfo": { "name": "raw", "version": "0" },
        });
        Raw::over(serve(pictures(), vision), Some(meta))
    }

    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.write.write_all(line.as_bytes()).await.unwrap();
    }

    /// Sends a request with `meta` added to its `_meta`, and returns its id.
    async fn start(&mut self, method: &str, mut params: Value, meta: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let mut all = self.inline.clone().unwrap_or_else(|| json!({}));
        if let (Some(all), Some(meta)) = (all.as_object_mut(), meta.as_object()) {
            all.extend(meta.clone());
        }
        if all.as_object().is_some_and(|m| !m.is_empty()) {
            params["_meta"] = all;
        }
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        id
    }

    /// Reads one line from the server.
    async fn next(&mut self) -> Value {
        let mut line = String::new();
        let n = self.read.read_line(&mut line).await.unwrap();
        assert!(n > 0, "the server closed the connection");
        serde_json::from_str(&line).expect("a JSON line")
    }

    /// Reads until the answer to `id`; notifications on the way are kept in `seen`.
    async fn answer(&mut self, id: u64) -> Value {
        loop {
            let message = self.next().await;
            if message["id"] == json!(id) && message.get("method").is_none() {
                return message;
            }
            if message.get("id").is_none() {
                self.seen.push(message);
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.start(method, params, json!({})).await;
        self.answer(id).await
    }

    async fn request_with(&mut self, method: &str, params: Value, meta: Value) -> Value {
        let id = self.start(method, params, meta).await;
        self.answer(id).await
    }

    /// Reads until a notification that `matches` is in `seen`.
    async fn until(&mut self, matches: impl Fn(&Value) -> bool) {
        while !self.seen.iter().any(&matches) {
            let message = self.next().await;
            if message.get("id").is_none() {
                self.seen.push(message);
            }
        }
    }

    fn count(&self, method: &str) -> usize {
        self.seen.iter().filter(|n| n["method"] == method).count()
    }

    /// The progress notifications with `token`, in order.
    fn progress(&self, token: &str) -> Vec<&Value> {
        self.seen
            .iter()
            .filter(|n| {
                n["method"] == "notifications/progress" && n["params"]["progressToken"] == token
            })
            .collect()
    }

    async fn rez(&mut self, args: Value) -> Value {
        self.request("tools/call", json!({ "name": "rez", "arguments": args }))
            .await
    }

    async fn task(&mut self, id: &str) -> Value {
        let answer = self.request("tasks/get", json!({ "taskId": id })).await;
        answer["result"].clone()
    }

    /// Polls `tasks/get` until the task's status is `status`. Each poll is one answer of the
    /// server; the bound is a count of answers, not a time.
    async fn settle(&mut self, id: &str, status: &str) -> Value {
        for _ in 0..1_000_000 {
            let task = self.task(id).await;
            if task["status"] == status {
                return task;
            }
            assert!(
                task["status"] == "working",
                "task {id} settled otherwise: {task}"
            );
        }
        panic!("task {id} never became {status}");
    }
}

fn tools(list: &Value) -> &Vec<Value> {
    list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
}

fn rez_tool(list: &Value) -> &Value {
    tools(list)
        .iter()
        .find(|t| t["name"] == "rez")
        .expect("the rez tool")
}

const LIST_CHANGED: &str = "notifications/tools/list_changed";

// ---------------------------------------------------------------------------------------------
// The tests.

#[tokio::test(flavor = "multi_thread")]
async fn the_option_is_listed_only_when_verified() {
    let vision = Vision::new(vec![], None, None);
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let list = raw.request("tools/list", json!({})).await;
    let rez = rez_tool(&list);
    assert!(
        rez["inputSchema"]["properties"].get("vision").is_none(),
        "{rez}"
    );
    let description = rez["description"].as_str().unwrap();
    assert!(
        !description.to_lowercase().contains("vision"),
        "{description}"
    );

    vision.install();
    let list = raw.request("tools/list", json!({})).await;
    let rez = rez_tool(&list);
    let property = &rez["inputSchema"]["properties"]["vision"];
    assert!(property.is_object(), "{rez}");
    let description = rez["description"].as_str().unwrap();
    assert!(description.contains("vision"), "{description}");
    assert_eq!(vision.loads(), 0, "listing never loads the model");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flip_sends_list_changed() {
    // Sessions of the initialize lifecycle get the plain notification, before the answer to
    // the request that saw the flip.
    for version in HANDSHAKE_VERSIONS {
        let vision = Vision::new(vec![], None, None);
        let mut raw = Raw::initialize(&vision, version, false).await;
        raw.request("tools/list", json!({})).await;
        assert_eq!(raw.count(LIST_CHANGED), 0, "{version}");
        vision.install();
        raw.request("tools/list", json!({})).await;
        assert_eq!(raw.count(LIST_CHANGED), 1, "{version}");
        // A request without a flip sends none.
        raw.request("ping", json!({})).await;
        raw.request("tools/list", json!({})).await;
        assert_eq!(raw.count(LIST_CHANGED), 1, "{version}");
        vision.uninstall();
        raw.request("ping", json!({})).await;
        assert_eq!(raw.count(LIST_CHANGED), 2, "{version}");
        raw.request("tools/list", json!({})).await;
        assert_eq!(raw.count(LIST_CHANGED), 2, "{version}");
    }

    // A 2026-07-28 session gets it only through subscriptions/listen.
    let vision = Vision::new(vec![], None, None);
    let mut raw = Raw::inline(&vision, false);
    raw.request("tools/list", json!({})).await;
    let listen = raw
        .start(
            "subscriptions/listen",
            json!({ "notifications": { "toolsListChanged": true } }),
            json!({}),
        )
        .await;
    raw.until(|n| n["method"] == "notifications/subscriptions/acknowledged")
        .await;
    vision.install();
    raw.request("tools/list", json!({})).await;
    // The listen may still be settling when the flip is seen: then the notification comes
    // when it is in place, after this answer.
    raw.until(|n| n["method"] == LIST_CHANGED).await;
    let sent: Vec<&Value> = raw
        .seen
        .iter()
        .filter(|n| n["method"] == LIST_CHANGED)
        .collect();
    assert_eq!(sent.len(), 1);
    let id = &sent[0]["params"]["_meta"]["io.modelcontextprotocol/subscriptionId"];
    assert_eq!(*id, json!(listen), "{}", sent[0]);
    raw.request("tools/list", json!({})).await;
    assert_eq!(raw.count(LIST_CHANGED), 1);
    // The subscription is in place now, so the next flip comes before the answer.
    vision.uninstall();
    raw.request("tools/list", json!({})).await;
    assert_eq!(raw.count(LIST_CHANGED), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn vision_without_the_model_is_a_failed_result() {
    let vision = Vision::new(vec![read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    assert!(
        answer.get("error").is_none(),
        "not a protocol error: {answer}"
    );
    let result = &answer["result"];
    assert_eq!(result["isError"], json!(true), "{answer}");
    assert_eq!(result["content"][0]["text"], NOT_INSTALLED);
    assert_eq!(result["structuredContent"]["status"], "failed");
    assert_eq!(vision.loads(), 0);
}

const EXPECTED_PROGRESS: [&str; 5] = [
    READ_DONE,
    "vision 1 of 2: page-1",
    "vision 1 of 2: page-1 done",
    "vision 2 of 2: page-2-pic-1",
    "vision 2 of 2: page-2-pic-1 done",
];

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_call_sends_progress_with_a_token() {
    let vision = Vision::installed(vec![read_ok(), read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let answer = raw
        .request_with(
            "tools/call",
            json!({ "name": "rez", "arguments": { "path": path, "vision": "needs" } }),
            json!({ "progressToken": "t" }),
        )
        .await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(
        s["vision_read"],
        json!(["page-1", "page-2-pic-1"]),
        "{answer}"
    );
    let progress = raw.progress("t");
    let messages: Vec<&str> = progress
        .iter()
        .map(|n| n["params"]["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, EXPECTED_PROGRESS);
    let values: Vec<f64> = progress
        .iter()
        .map(|n| n["params"]["progress"].as_f64().unwrap())
        .collect();
    assert_eq!(values, [0.0, 0.5, 1.0, 1.5, 2.0]);
    assert!(
        progress.iter().all(|n| n["params"]["total"] == json!(2.0)),
        "{progress:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_token_no_progress() {
    let vision = Vision::installed(vec![read_ok(), read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(
        s["vision_read"],
        json!(["page-1", "page-2-pic-1"]),
        "{answer}"
    );
    assert_eq!(s["status"], "complete");
    assert_eq!(raw.count("notifications/progress"), 0, "{:?}", raw.seen);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_client_gets_a_task() {
    // Tasks exist from 2026-07-28 on: a client that declares them there gets a task.
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let vision = Vision::installed(
        vec![read_ok(), stall(3)],
        gate(started_tx, Some(release_rx)),
        None,
    );
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    let result = &answer["result"];
    assert_eq!(result["resultType"], "task", "{answer}");
    assert_eq!(result["status"], "working", "{answer}");
    assert!(result["ttlMs"].is_null(), "no time limit: {answer}");
    let id = result["taskId"].as_str().unwrap().to_string();
    // The second model call holds: the status message says which one.
    let (_, _started_rx) = recv(started_rx).await;
    for _ in 0..1_000_000 {
        let task = raw.task(&id).await;
        assert_eq!(task["status"], "working", "{task}");
        if task["statusMessage"] == "vision 2 of 2: page-2-pic-1" {
            break;
        }
    }
    let task = raw.task(&id).await;
    assert_eq!(
        task["statusMessage"], "vision 2 of 2: page-2-pic-1",
        "{task}"
    );
    release_tx.send(()).unwrap();
    let task = raw.settle(&id, "completed").await;
    let s = &task["result"]["structuredContent"];
    assert_eq!(
        s["vision_read"],
        json!(["page-1", "page-2-pic-1"]),
        "{task}"
    );

    // Older versions have no tasks: the same client gets a plain call.
    for version in HANDSHAKE_VERSIONS {
        let vision = Vision::installed(vec![read_ok(), read_ok()], None, None);
        let mut raw = Raw::initialize(&vision, version, true).await;
        let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
        let result = &answer["result"];
        assert!(result["content"].is_array(), "{version}: {answer}");
        assert_eq!(
            result["structuredContent"]["vision_read"],
            json!(["page-1", "page-2-pic-1"]),
            "{version}: {answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_without_tasks_gets_a_plain_call() {
    let vision = Vision::installed(vec![read_ok(), read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, false);
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    assert!(answer.get("error").is_none(), "never -32021: {answer}");
    let result = &answer["result"];
    assert!(result["content"].is_array(), "{answer}");
    assert_ne!(result["resultType"], "task");
    assert_eq!(
        result["structuredContent"]["vision_read"],
        json!(["page-1", "page-2-pic-1"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tasks_cancel_stops_at_the_next_token() {
    let (started_tx, started_rx) = mpsc::channel();
    let vision = Vision::installed(
        vec![stall(u64::MAX), read_ok()],
        gate(started_tx, None),
        None,
    );
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    let id = answer["result"]["taskId"].as_str().unwrap().to_string();
    let (_, _started_rx) = recv(started_rx).await;
    let ack = raw.request("tasks/cancel", json!({ "taskId": id })).await;
    assert!(ack.get("error").is_none(), "{ack}");
    raw.settle(&id, "cancelled").await;
    // The first call stopped at a token; the second target never reached the engine.
    assert_eq!(vision.reads(), ["Stopped(Cancelled)"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_stops_a_running_task() {
    let (started_tx, started_rx) = mpsc::channel();
    let (ended_tx, ended_rx) = mpsc::channel();
    let vision = Vision::installed(
        vec![stall(u64::MAX)],
        gate(started_tx, None),
        Some(ended_tx),
    );
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    let answer = raw.rez(json!({ "path": path, "vision": ["page-1"] })).await;
    assert_eq!(answer["result"]["resultType"], "task", "{answer}");
    let (_, _started_rx) = recv(started_rx).await;
    // The client goes away.
    drop(raw);
    let (end, _ended_rx) = recv(ended_rx).await;
    assert_eq!(end, "Stopped(Cancelled)");
    // The queue is free: another job gets the engine.
    let service = vision.service.clone();
    let quiet: ProgressFn = Arc::new(|_| {});
    let next = tokio::task::spawn_blocking(move || {
        service.run(&CancelToken::default(), &quiet, |e| {
            e.model_id().to_string()
        })
    })
    .await
    .unwrap();
    assert_eq!(next, Ok(rezzer_vision::FAKE_MODEL.to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_waiting_job_leaves_the_queue() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let vision = Vision::installed(
        vec![stall(3), read_ok()],
        gate(started_tx, Some(release_rx)),
        None,
    );
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    // A holds the engine.
    let a = raw.rez(json!({ "path": path, "vision": ["page-1"] })).await;
    let a = a["result"]["taskId"].as_str().unwrap().to_string();
    let (_, _started_rx) = recv(started_rx).await;
    // B waits for it and says so.
    let b = raw
        .request_with(
            "tools/call",
            json!({ "name": "rez", "arguments": { "path": path, "vision": ["page-1"] } }),
            json!({ "progressToken": "b" }),
        )
        .await;
    let b = b["result"]["taskId"].as_str().unwrap().to_string();
    raw.until(|n| n["params"]["progressToken"] == "b" && n["params"]["message"] == WAITING)
        .await;
    // B is cancelled while A still holds the engine: B ends without a load or a call.
    raw.request("tasks/cancel", json!({ "taskId": b })).await;
    raw.settle(&b, "cancelled").await;
    assert_eq!(raw.task(&a).await["status"], "working");
    assert_eq!(vision.loads(), 1);
    assert_eq!(
        vision.log.lock().unwrap().len(),
        0,
        "A's call has not ended"
    );
    // A finishes, then C runs.
    release_tx.send(()).unwrap();
    let done = raw.settle(&a, "completed").await;
    assert_eq!(
        done["result"]["structuredContent"]["vision_read"],
        json!(["page-1"])
    );
    let c = raw
        .rez(json!({ "path": path, "vision": ["page-2-pic-1"] }))
        .await;
    let c = c["result"]["taskId"].as_str().unwrap().to_string();
    let done = raw.settle(&c, "completed").await;
    assert_eq!(
        done["result"]["structuredContent"]["vision_read"],
        json!(["page-2-pic-1"])
    );
    assert_eq!(vision.reads(), ["ok", "ok"]);
    assert_eq!(vision.loads(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn vision_failed_lists_id_and_reason() {
    let vision = Vision::installed(
        vec![
            read_ok(),
            FakeAnswer::Error(PageError::Engine("boom".to_string())),
        ],
        None,
        None,
    );
    let (_dir, path) = file();
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let answer = raw.rez(json!({ "path": path, "vision": "needs" })).await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(s["status"], "partial", "{answer}");
    assert_eq!(s["vision_read"], json!(["page-1"]), "{answer}");
    let failed = s["vision_failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{answer}");
    assert_eq!(failed[0]["id"], "page-2-pic-1");
    assert!(
        failed[0]["reason"].as_str().unwrap().contains("boom"),
        "{answer}"
    );
    let needs = s["needs_vision"].as_array().unwrap();
    assert!(needs.contains(&json!("page-2-pic-1")), "{answer}");
}

/// Reads any text file as one page with a table read from its text layer: no asset, and one
/// table target that needs no vision, reached through its page.
struct TablePage;

impl Reader for TablePage {
    fn id(&self) -> &'static str {
        "table-page"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        document.body = vec![Block::Section {
            kind: SectionKind::Page,
            title: None,
            anchor: Some(Anchor("p1".to_string())),
            blocks: vec![Block::paragraph(vec![rezzer_model::Inline::plain("text")])],
        }];
        let targets = match opts.vision {
            Some(_) => {
                let mut t = target("page-1", 1, TargetKind::Table);
                t.part = "page-1/table-1".to_string();
                t.needs_vision = false;
                t.after = None;
                vec![t]
            }
            None => Vec::new(),
        };
        ReadOutcome {
            blobs: Vec::new(),
            targets,
            document,
            completeness: Completeness::Complete,
        }
    }
}

fn table_page() -> Registry {
    let mut registry = Registry::new();
    registry.register(Box::new(TablePage));
    registry
}

/// A failed reading of a table that needs no vision leaves the result complete; it is listed
/// in `vision_failed`, and `vision_read` (field and frontmatter) names no asset.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_optional_reading_keeps_the_result_complete() {
    let vision = Vision::installed(
        vec![FakeAnswer::Error(PageError::Engine("boom".to_string()))],
        None,
        None,
    );
    let (_dir, path) = file();
    let mut raw = Raw::initialize_with(table_page(), &vision, "2025-11-25", false).await;
    let answer = raw.rez(json!({ "path": path, "vision": ["page-1"] })).await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(s["status"], "complete", "{answer}");
    assert_eq!(s["vision_read"], json!([]), "{answer}");
    let failed = s["vision_failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{answer}");
    assert_eq!(failed[0]["id"], "page-1/table-1");
}

/// A read table of a page without a page asset counts as no asset read, and the part ID
/// printed in `vision_failed` asks for that part again.
#[tokio::test(flavor = "multi_thread")]
async fn a_part_id_reads_its_part_and_lists_no_asset() {
    let vision = Vision::installed(vec![read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize_with(table_page(), &vision, "2025-11-25", false).await;
    let answer = raw
        .rez(json!({ "path": path, "vision": ["page-1/table-1"] }))
        .await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(s["status"], "complete", "{answer}");
    assert_eq!(s["vision_read"], json!([]), "{answer}");
    assert_eq!(s["vision_failed"], json!([]), "{answer}");
    assert_eq!(vision.reads(), ["ok"]);
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("vision_read: 0\n"), "{text}");
    assert!(!text.contains("no part of the file"), "{text}");
}

/// Reads any text file as page 3 that needs vision for two pictures (`page-3/picture-1` and
/// `page-3/picture-2`, both parts of the asset `page-3`) and a logo `page-3-pic-1` that needs
/// no vision.
struct TwoPictures;

impl Reader for TwoPictures {
    fn id(&self) -> &'static str {
        "two-pictures"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        let mut logo = asset("page-3-pic-1");
        logo.needs_vision = false;
        logo.vision_note = Some("logo".to_string());
        document.assets = vec![asset("page-3"), logo];
        let mut section = page(3, "page-3");
        if let Block::Section { blocks, .. } = &mut section {
            blocks.push(Block::Media {
                asset: "page-3-pic-1".to_string(),
                alt: None,
                anchor: Some(Anchor("p3:m2".to_string())),
            });
        }
        document.body = vec![section];
        let targets = match opts.vision {
            Some(_) => {
                let part = |k: usize| {
                    let mut t = target("page-3", 3, TargetKind::Picture);
                    t.part = format!("page-3/picture-{k}");
                    t
                };
                let mut logo = target("page-3-pic-1", 3, TargetKind::Picture);
                logo.needs_vision = false;
                logo.skip = Some("logo".to_string());
                logo.after = Some(Anchor("p3:m2".to_string()));
                vec![part(1), part(2), logo]
            }
            None => Vec::new(),
        };
        ReadOutcome {
            blobs: Vec::new(),
            targets,
            document,
            completeness: Completeness::Complete,
        }
    }
}

fn two_pictures() -> Registry {
    let mut registry = Registry::new();
    registry.register(Box::new(TwoPictures));
    registry
}

/// A retry of one picture part of a page does not mark the page read: its other picture was
/// not read in this call. The reading is still in the document.
#[tokio::test(flavor = "multi_thread")]
async fn one_part_read_does_not_mark_its_page_read() {
    let vision = Vision::installed(vec![read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize_with(two_pictures(), &vision, "2025-11-25", false).await;
    let answer = raw
        .rez(json!({ "path": path, "vision": ["page-3/picture-2"] }))
        .await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(vision.reads(), ["ok"]);
    assert_eq!(s["vision_read"], json!([]), "{answer}");
    assert!(
        s["needs_vision"]
            .as_array()
            .unwrap()
            .contains(&json!("page-3")),
        "{answer}"
    );
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("model text"), "{text}");
    assert!(text.contains(":status[Needs vision]{yellow}"), "{text}");
    assert!(text.contains("vision_read: 0\n"), "{text}");

    // Both parts read: the page is read.
    let vision = Vision::installed(vec![read_ok(), read_ok()], None, None);
    let mut raw = Raw::initialize_with(two_pictures(), &vision, "2025-11-25", false).await;
    let answer = raw.rez(json!({ "path": path, "vision": ["page-3"] })).await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(s["vision_read"], json!(["page-3"]), "{answer}");
}

/// A picture that needs no vision, named by its own ID, is read and shows as read.
#[tokio::test(flavor = "multi_thread")]
async fn a_named_picture_that_needs_no_vision_shows_as_read() {
    let vision = Vision::installed(vec![read_ok()], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::initialize_with(two_pictures(), &vision, "2025-11-25", false).await;
    let answer = raw
        .rez(json!({ "path": path, "vision": ["page-3-pic-1"] }))
        .await;
    let s = &answer["result"]["structuredContent"];
    assert_eq!(s["status"], "complete", "{answer}");
    assert_eq!(s["vision_read"], json!(["page-3-pic-1"]), "{answer}");
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(":status[Read by model]{blue}"), "{text}");
    assert!(!text.contains("No vision needed"), "{text}");
    assert!(text.contains("vision_read: 1\n"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_without_vision_stays_a_plain_quick_call() {
    let vision = Vision::installed(vec![], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    let answer = raw.rez(json!({ "path": path })).await;
    let result = &answer["result"];
    assert!(result["content"].is_array(), "{answer}");
    assert_ne!(result["resultType"], "task", "{answer}");
    assert_eq!(result["structuredContent"]["status"], "complete");
    assert_eq!(vision.loads(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_vision_value_is_a_failed_result_that_names_the_rule() {
    let vision = Vision::installed(vec![], None, None);
    let (_dir, path) = file();
    let mut raw = Raw::inline(&vision, true);
    for bad in [json!("page-1"), json!([]), json!([1]), json!(true)] {
        let answer = raw.rez(json!({ "path": path, "vision": bad })).await;
        let result = &answer["result"];
        assert_eq!(result["isError"], json!(true), "{bad}: {answer}");
        assert_ne!(result["resultType"], "task", "{bad}: {answer}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains(rezzer_mcp::tools::VISION_RULE),
            "{bad}: {text}"
        );
    }
    assert_eq!(vision.loads(), 0);
}

// ---------------------------------------------------------------------------------------------
// The skill that says how to read the output and when vision is worth it.

/// Asks for the skill in every way a client can, and checks each answer.
async fn check_the_skill(raw: &mut Raw, label: &str) {
    let list = raw.request("skills/list", json!({})).await;
    let skills = list["result"]["skills"]
        .as_array()
        .unwrap_or_else(|| panic!("{label}: {list}"));
    assert_eq!(skills.len(), 1, "{label}: {list}");
    let skill = &skills[0];
    assert_eq!(skill["uri"], SKILL_URI, "{label}");
    assert_eq!(skill["frontmatter"]["name"], "rezzer", "{label}");
    let files: Vec<rmcp::model::SkillResource> =
        serde_json::from_value(skill["resources"].clone()).unwrap();
    assert_eq!(files.len(), 1, "{label}");
    assert_eq!(files[0].uri, SKILL_URI, "{label}");
    files[0]
        .verify(SKILL_MD.as_bytes())
        .unwrap_or_else(|e| panic!("{label}: {e}"));

    let got = raw.request("skills/get", json!({ "uri": SKILL_URI })).await;
    assert_eq!(&got["result"]["skill"], skill, "{label}: {got}");

    let resources = raw.request("resources/list", json!({})).await;
    let listed = resources["result"]["resources"]
        .as_array()
        .unwrap_or_else(|| panic!("{label}: {resources}"));
    assert_eq!(listed.len(), 1, "{label}: {resources}");
    assert_eq!(listed[0]["uri"], SKILL_URI, "{label}");
    assert_eq!(listed[0]["mimeType"], "text/markdown", "{label}");

    let read = raw
        .request("resources/read", json!({ "uri": SKILL_URI }))
        .await;
    let contents = &read["result"]["contents"];
    assert_eq!(contents[0]["uri"], SKILL_URI, "{label}: {read}");
    assert_eq!(contents[0]["text"], SKILL_MD, "{label}");
    assert_eq!(contents[0]["mimeType"], "text/markdown", "{label}");

    let unknown = raw
        .request("skills/get", json!({ "uri": "skill://other/SKILL.md" }))
        .await;
    assert_eq!(
        unknown["error"]["code"],
        json!(-32602),
        "{label}: {unknown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_skill_is_listed_and_served() {
    let vision = Vision::new(vec![], None, None);
    for version in HANDSHAKE_VERSIONS {
        let mut raw = Raw::initialize(&vision, version, false).await;
        check_the_skill(&mut raw, version).await;
        // A resource the server does not have: -32002 before 2026-07-28.
        let unknown = raw
            .request("resources/read", json!({ "uri": "skill://other/SKILL.md" }))
            .await;
        assert_eq!(
            unknown["error"]["code"],
            json!(-32002),
            "{version}: {unknown}"
        );
    }
    let mut raw = Raw::inline(&vision, false);
    check_the_skill(&mut raw, INLINE).await;
    // From 2026-07-28 on an unknown resource is -32602.
    let unknown = raw
        .request("resources/read", json!({ "uri": "skill://other/SKILL.md" }))
        .await;
    assert_eq!(unknown["error"]["code"], json!(-32602), "{unknown}");
    assert_eq!(vision.loads(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_skill_requests_see_a_flip() {
    // Each skill and resource request repeats the install check, as the tool requests do.
    for (method, params) in [
        ("skills/list", json!({})),
        ("skills/get", json!({ "uri": SKILL_URI })),
        ("resources/list", json!({})),
        ("resources/templates/list", json!({})),
        ("resources/read", json!({ "uri": SKILL_URI })),
    ] {
        let vision = Vision::new(vec![], None, None);
        let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
        raw.request("tools/list", json!({})).await;
        vision.install();
        let answer = raw.request(method, params).await;
        assert!(answer["result"].is_object(), "{method}: {answer}");
        assert_eq!(raw.count(LIST_CHANGED), 1, "{method}");
    }
}

#[test]
fn the_instructions_point_to_the_skill() {
    assert!(rezzer_mcp::INSTRUCTIONS.contains(SKILL_URI));
}

#[test]
fn the_model_folders_of_the_tests_are_their_own() {
    // Every test service reads its own temp folder, never the user's model folder.
    let v = Vision::new(vec![], None, None);
    assert_eq!(
        v.service.config().model_dir.as_deref(),
        Some(v.dir.path() as &Path)
    );
}

/// A folder or a ZIP archive with `output_dir` becomes a job, which runs without vision: a
/// call that asks for both is refused before anything runs, and the model is never loaded.
#[tokio::test(flavor = "multi_thread")]
async fn vision_is_refused_for_a_folder_or_zip_job() {
    use base64::Engine as _;
    use std::io::Write;
    let vision = Vision::installed(vec![], None, None);
    let mut raw = Raw::initialize(&vision, "2025-11-25", false).await;
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.txt"), "x\n").unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("a.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"x\n").unwrap();
    let zip = zip.finish().unwrap().into_inner();
    let uri = format!(
        "data:application/zip;name=a.zip;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(zip)
    );
    for input in [
        json!({ "path": src.path().to_string_lossy() }),
        json!({ "file": uri }),
    ] {
        let mut args = input.clone();
        args["output_dir"] = json!(out.path().to_string_lossy());
        args["vision"] = json!("needs");
        let answer = raw.rez(args).await;
        let result = &answer["result"];
        assert_eq!(result["isError"], true, "{input}: {answer}");
        assert_eq!(result["structuredContent"]["status"], "failed", "{answer}");
        let message = result["structuredContent"]["message"].as_str().unwrap();
        assert!(
            message.starts_with("vision applies to one file, not to a folder or a ZIP archive"),
            "{message}"
        );
    }
    assert_eq!(vision.loads(), 0);
    assert!(
        std::fs::read_dir(out.path()).unwrap().next().is_none(),
        "no job wrote into the output folder"
    );
}
