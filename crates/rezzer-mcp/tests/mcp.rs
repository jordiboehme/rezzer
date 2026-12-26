// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The MCP server through an in-process client over a duplex transport.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rezzer_limits::Budget;
use rezzer_model::{
    Anchor, Block, Completeness, Document, FormatId, Formula, FormulaKind, ReadOptions,
    ReadOutcome, Reader, Registry, SectionKind, Source, source_info,
};
use rezzer_pipeline::{Config, Pipeline};
use rmcp::model::{CallToolRequest, CallToolRequestParams, CallToolResult, ClientRequest};
use rmcp::service::{PeerRequestOptions, RunningService};
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_markdown::MarkdownReader));
    registry.register(Box::new(rezzer_read_csv::CsvReader));
    registry.register(Box::new(rezzer_read_sheet::SheetReader));
    registry
}

/// A config that never touches the user's cache.
fn config() -> Config {
    Config {
        cache: false,
        ..Config::default()
    }
}

/// A vision service of a build without vision: it never looks at a model folder.
fn no_vision() -> Arc<rezzer_vision::VisionService> {
    Arc::new(rezzer_vision::VisionService::new(
        None,
        rezzer_vision::VisionConfig::default(),
        rezzer_vision::VisionClock::real(),
    ))
}

async fn connect(config: Config) -> RunningService<RoleClient, ()> {
    connect_to(Pipeline::new(config, registry())).await
}

async fn connect_to(pipeline: Pipeline) -> RunningService<RoleClient, ()> {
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
    result
        .structured_content
        .as_ref()
        .expect("structured content")
}

fn write(dir: &Path, name: &str, content: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_seven_tools() {
    let client = connect(config()).await;
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "formats", "inspect", "job", "list", "overview", "read", "rez"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn server_info_names_rezzer_and_says_what_it_does() {
    let client = connect(config()).await;
    let info = client.peer_info().expect("server info");
    let implementation = info.server_info.as_ref().expect("an implementation");
    assert_eq!(implementation.name, "rezzer");
    assert_eq!(implementation.version, env!("CARGO_PKG_VERSION"));
    let instructions = info.instructions.as_deref().expect("instructions");
    assert!(instructions.contains("rez"), "{instructions}");
    assert!(instructions.contains("local path"), "{instructions}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_markdown_page_1() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "note.md", "# Title\n\nHello world.\n");
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "path": path })).await;
    assert_ne!(result.is_error, Some(true));
    let page = text(&result);
    assert!(page.starts_with("---\n"), "{page}");
    assert!(page.contains("Hello world."), "{page}");
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["page"], 1);
    assert_eq!(s["pages"], 1);
    assert_eq!(s["format"], "markdown");
    assert_eq!(s["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(s["losses"], 0);
    assert!(s.get("message").is_none(), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_missing_path_is_failed_result() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.md");
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "path": path })).await;
    assert_eq!(result.is_error, Some(true));
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    let message = s["message"].as_str().expect("a message");
    assert!(message.contains("not found"), "{message}");
    assert_eq!(text(&result), message);
    assert_eq!(s["pages"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_requires_exactly_one_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "text\n");
    let client = connect(config()).await;
    for args in [
        json!({}),
        json!({ "path": path, "file": "data:,x" }),
        json!({ "path": path, "source": "rezzer://x" }),
    ] {
        let result = call(&client, "rez", args.clone()).await;
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{args}: {s}");
        let message = s["message"].as_str().unwrap();
        assert!(
            message.contains("exactly one of path, file or source"),
            "{message}"
        );
        assert!(!message.ends_with('.'), "{message}");
    }
    // No arguments at all is the same rule.
    let result = client
        .call_tool(CallToolRequestParams::new("rez"))
        .await
        .unwrap();
    assert_eq!(structured(&result)["status"], "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_data_uri_file() {
    let client = connect(config()).await;
    // "a,b\n1,2\n" in base64.
    let file = "data:text/csv;name=a.csv;base64,YSxiCjEsMgo=";
    let result = call(&client, "rez", json!({ "file": file })).await;
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["format"], "csv");
    assert!(text(&result).contains("a.csv"), "{}", text(&result));
}

/// The losses of a `rez` call with `format: json`, as `what` texts.
async fn json_losses(client: &RunningService<RoleClient, ()>, file: &str) -> Vec<String> {
    let result = call(client, "rez", json!({ "file": file, "format": "json" })).await;
    let doc: Value = serde_json::from_str(text(&result)).expect("the model");
    doc["losses"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|x| x["what"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_type_that_is_dropped_is_named() {
    let client = connect(config()).await;
    // "Hello there.\n" in base64.
    let data = "SGVsbG8gdGhlcmUuCg==";
    let fine = json_losses(
        &client,
        &format!("data:text/plain;charset=utf-8;name=a.txt;base64,{data}"),
    )
    .await;
    assert!(fine.is_empty(), "{fine:?}");
    let label = "x".repeat(10_000);
    let long = json_losses(
        &client,
        &format!("data:text/plain;charset={label};name=a.txt;base64,{data}"),
    )
    .await;
    assert_eq!(
        long,
        [
            "the declared type was not used: it is longer than 256 bytes; the format was found \
          without it and no charset parameter was applied"
        ],
    );
    let open = json_losses(
        &client,
        &format!("data:text/plain;x=\"a;name=a.txt;base64,{data}"),
    )
    .await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(
        open[0].starts_with("the declared type was not used: a quoted parameter is not closed;"),
        "{open:?}"
    );
}

/// With output_dir the file is decoded early (the inline branch): a type the `data:` parser
/// refused is named there too.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_declared_type_is_named_with_output_dir() {
    let client = connect(config()).await;
    let out = tempfile::tempdir().unwrap();
    let label = "x".repeat(10_000);
    let file = format!("data:text/plain;charset={label};name=a.txt;base64,SGVsbG8gdGhlcmUuCg==");
    let result = call(
        &client,
        "rez",
        json!({ "file": file, "output_dir": out.path(), "notes": "full" }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{}", text(&result));
    let md = std::fs::read_to_string(out.path().join("a.txt.md")).unwrap();
    assert!(
        md.contains("the declared type was not used: it is longer than 256 bytes"),
        "{md}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_percent_encoded_data_uri() {
    let client = connect(config()).await;
    let file = "data:text/csv;name=b%20c.csv,a%2Cb%0A1%2C2%0A";
    let result = call(&client, "rez", json!({ "file": file })).await;
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["format"], "csv");
    assert!(text(&result).contains("b c.csv"), "{}", text(&result));
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_bad_file_inputs_are_failed_results() {
    let mut small = config();
    small.limits.max_file_bytes = 4;
    let client = connect(small).await;
    for (file, expected) in [
        ("mcp-file:abc", "mcp-file references are not supported yet"),
        ("https://example.com/a.csv", "data: URI"),
        ("data:text/plain", "comma"),
        ("data:;base64,@@@", "base64"),
        ("data:;base64,YSxiCjEsMgo=", "too large"),
        ("data:,123456789", "too large"),
    ] {
        let result = call(&client, "rez", json!({ "file": file })).await;
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{file}: {s}");
        let message = s["message"].as_str().unwrap();
        assert!(message.contains(expected), "{file}: {message}");
        assert_eq!(text(&result), message);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_source_is_not_available_yet() {
    let client = connect(config()).await;
    let result = call(
        &client,
        "rez",
        json!({ "source": "rezzer://sha256/x/a.csv" }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["status"], "failed");
    assert_eq!(s["message"], "The source archive is not available yet");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_second_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "long.md", &long_markdown());
    let client = connect(config()).await;
    let first = call(&client, "rez", json!({ "path": path })).await;
    let pages = structured(&first)["pages"].as_u64().unwrap();
    assert!(pages >= 2, "{}", structured(&first));
    let second = call(&client, "rez", json!({ "path": path, "page": 2 })).await;
    let s = structured(&second);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["page"], 2);
    assert_eq!(s["pages"], pages);
    let page = text(&second);
    assert!(!page.starts_with("---"), "{}", &page[..80.min(page.len())]);
    assert!(page.contains("Words in a paragraph"));

    let beyond = call(&client, "rez", json!({ "path": path, "page": pages + 1 })).await;
    let s = structured(&beyond);
    assert_eq!(s["status"], "failed", "{s}");
    assert_eq!(s["pages"], pages);
    assert!(
        s["message"]
            .as_str()
            .unwrap()
            .contains(&format!("has {pages} pages")),
        "{s}"
    );
    let zero = call(&client, "rez", json!({ "path": path, "page": 0 })).await;
    assert_eq!(structured(&zero)["status"], "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_sections_and_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.csv", "a,b\n1,2\n");
    let client = connect(config()).await;

    let unknown = call(
        &client,
        "rez",
        json!({ "path": path, "sections": ["nope"] }),
    )
    .await;
    let s = structured(&unknown);
    assert_eq!(s["status"], "failed");
    assert!(s["message"].as_str().unwrap().contains("nope"), "{s}");

    let bad = call(&client, "rez", json!({ "path": path, "format": "xml" })).await;
    let s = structured(&bad);
    assert_eq!(s["status"], "failed");
    assert!(s["message"].as_str().unwrap().contains("xml"), "{s}");

    let json_result = call(&client, "rez", json!({ "path": path, "format": "json" })).await;
    let s = structured(&json_result);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["pages"], 1);
    let model: Value = serde_json::from_str(text(&json_result)).expect("model JSON");
    assert_eq!(model["source"]["format"], "csv");

    let only = call(
        &client,
        "rez",
        json!({ "path": path, "sections": ["properties"] }),
    )
    .await;
    assert_eq!(structured(&only)["status"], "complete");
    assert!(!text(&only).contains("| 1 | 2 |"), "{}", text(&only));
}

#[tokio::test(flavor = "multi_thread")]
async fn inspect_returns_sha256() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "hello.txt", "hello\n");
    let client = connect(config()).await;
    let result = call(&client, "inspect", json!({ "path": path })).await;
    let sha = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";
    let s = structured(&result);
    assert_eq!(s["sha256"], sha, "{s}");
    assert_eq!(s["format"], "text");
    assert_eq!(s["size"], 6);
    assert_eq!(s["reader"], "text");
    assert!(s["detection"]["confidence"].is_string(), "{s}");
    assert!(s["detection"]["evidence"].is_string(), "{s}");
    assert!(text(&result).contains(sha), "{}", text(&result));

    let missing = call(&client, "inspect", json!({ "path": dir.path().join("x") })).await;
    assert_eq!(missing.is_error, Some(true));
    assert_eq!(structured(&missing)["status"], "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn formats_lists_the_readers() {
    let client = connect(config()).await;
    let result = call(&client, "formats", json!({})).await;
    let formats = structured(&result)["formats"].as_array().unwrap().clone();
    assert!(
        formats
            .iter()
            .any(|f| f["format"] == "csv" && f["reader"] == "csv"),
        "{formats:?}"
    );
    assert!(text(&result).contains("csv"));
}

#[tokio::test(flavor = "multi_thread")]
async fn formats_lists_html_and_mhtml() {
    let mut registry = registry();
    registry.register(Box::new(rezzer_read_html::HtmlReader));
    let client = connect_to(Pipeline::new(config(), registry)).await;
    let result = call(&client, "formats", json!({})).await;
    let formats = structured(&result)["formats"].as_array().unwrap().clone();
    for format in ["html", "mhtml"] {
        assert!(
            formats
                .iter()
                .any(|f| f["format"] == format && f["reader"] == "html"),
            "{format}: {formats:?}"
        );
    }
}

/// A local listener that no one should call: a request to it would be accepted.
fn quiet_listener() -> (std::net::TcpListener, u16) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

#[tokio::test(flavor = "multi_thread")]
async fn web_address_path_is_refused_without_a_request() {
    let (listener, port) = quiet_listener();
    let client = connect(config()).await;
    for scheme in ["http", "https", "HTTPS", "Http"] {
        let path = format!("{scheme}://127.0.0.1:{port}/page.html");
        let result = call(&client, "rez", json!({ "path": path })).await;
        assert_eq!(result.is_error, Some(true), "{path}");
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{s}");
        assert_eq!(s["message"], rezzer_pipeline::NO_FETCH_TEXT, "{s}");
        assert_eq!(text(&result), rezzer_pipeline::NO_FETCH_TEXT);
        assert_eq!(s["pages"], 0);
    }
    // Nothing connected to the listener.
    let err = listener.accept().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    // A path that only looks like an address further in is a path.
    let result = call(&client, "rez", json!({ "path": "/no/such/http://x" })).await;
    let message = structured(&result)["message"].as_str().unwrap().to_string();
    assert_ne!(message, rezzer_pipeline::NO_FETCH_TEXT);
    // On Windows the `:` makes the name invalid (os error 123) instead of missing.
    if cfg!(unix) {
        assert!(message.contains("not found"), "{message}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn web_address_in_inspect_or_file_is_refused_without_a_request() {
    let (listener, port) = quiet_listener();
    let client = connect(config()).await;
    for scheme in ["http", "https", "HTTPS"] {
        let address = format!("{scheme}://127.0.0.1:{port}/page.html");
        for (tool, args) in [
            ("inspect", json!({ "path": address })),
            ("inspect", json!({ "path": format!("  {address}") })),
            ("rez", json!({ "file": address })),
            ("rez", json!({ "file": format!(" {address}") })),
        ] {
            let result = call(&client, tool, args.clone()).await;
            assert_eq!(result.is_error, Some(true), "{tool} {args}");
            let s = structured(&result);
            assert_eq!(s["status"], "failed", "{s}");
            assert_eq!(s["message"], rezzer_pipeline::NO_FETCH_TEXT, "{s}");
        }
    }
    let err = listener.accept().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    // Both ways: a data: URI and a path that is no address are still read.
    let result = call(&client, "inspect", json!({ "path": "/no/such/http://x" })).await;
    let message = structured(&result)["message"].as_str().unwrap().to_string();
    assert_ne!(message, rezzer_pipeline::NO_FETCH_TEXT);
    // On Windows the `:` makes the name invalid (os error 123) instead of missing.
    if cfg!(unix) {
        assert!(message.contains("not found"), "{message}");
    }
}

/// What the rez description says of HTML pages and the content section.
const HTML_SECTIONS: &str = "HTML pages come with their page chrome after the main content, \
    under Outside the main content, and with their forms and entities in later sections; \
    sections: [\"content\"] leaves out those later sections and keeps the chrome.";

#[tokio::test(flavor = "multi_thread")]
async fn rez_description_points_to_the_content_section() {
    let client = connect(config()).await;
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let description = rez.description.as_deref().unwrap();
    assert!(description.contains(HTML_SECTIONS), "{description}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_content_section_of_a_page_is_what_the_description_says() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "page.html",
        "<!DOCTYPE html><title>T</title><body><nav><a href=/a>Home</a> \
         <a href=/b>Blog</a></nav><main><h1>Article</h1><p>The text.</p>\
         <form action=/s><label>Name <input name=n></label></form></main></body>",
    );
    let mut registry = registry();
    registry.register(Box::new(rezzer_read_html::HtmlReader));
    let client = connect_to(Pipeline::new(config(), registry)).await;
    let whole = call(&client, "rez", json!({ "path": path })).await;
    assert!(text(&whole).contains("## Logic"), "{}", text(&whole));
    let only = call(
        &client,
        "rez",
        json!({ "path": path, "sections": ["content"] }),
    )
    .await;
    let md = text(&only);
    // The article, then the chrome under its own heading; no form table.
    let article = md.find("The text.").expect(md);
    let chrome = md.find("Outside the main content").expect(md);
    assert!(article < chrome, "{md}");
    assert!(md[chrome..].contains("Home"), "{md}");
    assert!(
        !md.contains("## Logic") && !md.contains("| Field |"),
        "{md}"
    );
}

/// Markdown long enough for several pages.
fn long_markdown() -> String {
    let mut markdown = String::from("# Long\n\n");
    for i in 0..400 {
        markdown.push_str(&format!("## Part {i}\n\n"));
        markdown.push_str(&"Words in a paragraph that fills the page. ".repeat(20));
        markdown.push_str("\n\n");
    }
    markdown
}

#[tokio::test(flavor = "multi_thread")]
async fn paged_results_end_with_a_paging_line_after_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "long.md", &long_markdown());
    // The same pipeline directly, for the pages as the renderer wrote them. Pages after the
    // first hold no timestamp, so they are the same in both runs.
    let direct = Pipeline::new(config(), registry())
        .run_path(Path::new(&path), &rezzer_pipeline::Request::default());
    let total = direct.markdown_pages.len();
    assert!(total >= 3, "{total}");
    let client = connect(config()).await;

    for n in [2, total] {
        let result = call(&client, "rez", json!({ "path": path, "page": n })).await;
        let text = text(&result);
        let page = &direct.markdown_pages[n - 1];
        let rest = text
            .strip_prefix(page.as_str())
            .expect("the text starts with the page, unchanged");
        let line = if n < total {
            format!(
                "Page {n} of {total}. Call rez again with page: {} for the next page.",
                n + 1
            )
        } else {
            format!("Page {total} of {total}.")
        };
        let blank = if page.ends_with("\n\n") {
            ""
        } else if page.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        assert_eq!(rest, format!("{blank}{line}\n"), "page {n}");
        assert!(
            !page.contains("Page "),
            "the line is not in the page itself"
        );
    }

    let first = call(&client, "rez", json!({ "path": path })).await;
    assert!(
        text(&first).ends_with(&format!(
            "\n\nPage 1 of {total}. Call rez again with page: 2 for the next page.\n"
        )),
        "{}",
        &text(&first)[text(&first).len() - 120..]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn single_page_and_json_results_have_no_paging_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.csv", "a,b\n1,2\n");
    let client = connect(config()).await;
    let single = call(&client, "rez", json!({ "path": path })).await;
    assert!(!text(&single).contains("Page 1 of"), "{}", text(&single));
    let long = write(dir.path(), "long.md", &long_markdown());
    let json_result = call(&client, "rez", json!({ "path": long, "format": "json" })).await;
    assert!(!text(&json_result).contains("Page 1 of"));
    serde_json::from_str::<Value>(text(&json_result)).expect("the text is only the JSON");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_declares_an_output_schema() {
    let client = connect(config()).await;
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let schema = rez.output_schema.as_ref().expect("an output schema");
    let properties = schema["properties"].as_object().expect("properties");
    for key in [
        "status", "page", "pages", "format", "sha256", "losses", "message",
    ] {
        assert!(properties.contains_key(key), "{key}: {schema:?}");
    }
    assert_eq!(
        properties["status"]["enum"],
        json!(["complete", "partial", "failed", "started"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lenient_page_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "long.md", &long_markdown());
    let client = connect(config()).await;
    for page in [json!(2), json!(2.0), json!("2"), json!(" 2 ")] {
        let result = call(&client, "rez", json!({ "path": path, "page": page })).await;
        let s = structured(&result);
        assert_eq!(s["status"], "complete", "{page}: {s}");
        assert_eq!(s["page"], 2, "{page}");
    }
    let huge = call(
        &client,
        "rez",
        json!({ "path": path, "page": 18446744073709551616.0 }),
    )
    .await;
    let s = structured(&huge);
    assert_eq!(s["status"], "failed", "{s}");
    assert!(
        s["message"].as_str().unwrap().contains("does not exist"),
        "{s}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_types_are_failed_results_with_structured_content() {
    let client = connect(config()).await;
    for (args, field) in [
        (json!({ "path": 5 }), "path"),
        (json!({ "file": true }), "file"),
        (json!({ "source": [] }), "source"),
        (json!({ "path": "a", "page": 1.5 }), "page"),
        (json!({ "path": "a", "page": "two" }), "page"),
        (json!({ "path": "a", "page": true }), "page"),
        (json!({ "path": "a", "sections": "content" }), "sections"),
        (json!({ "path": "a", "sections": [1] }), "sections"),
        (json!({ "path": "a", "format": 5 }), "format"),
        (json!({ "path": "a", "table_style": 5 }), "table_style"),
        (json!({ "path": "a", "notes": 5 }), "notes"),
        (json!({ "path": "a", "sheets": [1] }), "sheets"),
    ] {
        let result = call(&client, "rez", args.clone()).await;
        assert_eq!(result.is_error, Some(true), "{args}");
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{args}: {s}");
        assert_eq!(s["pages"], 0, "{args}");
        let message = s["message"].as_str().unwrap();
        assert!(message.starts_with(field), "{args}: {message}");
        assert!(!message.ends_with('.'), "{args}: {message}");
        assert_eq!(text(&result), message);
    }
    let result = call(&client, "inspect", json!({ "path": 5 })).await;
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    assert!(s["message"].as_str().unwrap().starts_with("path"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_input_schema_types_format_and_marks_the_file() {
    let mut cfg = config();
    cfg.limits.max_inline_bytes = 1234;
    let client = connect(cfg).await;
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let properties = rez.input_schema["properties"].as_object().unwrap();
    let format = &properties["format"];
    assert_eq!(format["type"], "string", "{format}");
    assert_eq!(format["enum"], json!(["markdown", "json"]));
    assert_eq!(format["default"], "markdown");
    let required = rez.input_schema.get("required");
    assert!(
        required.is_none_or(|r| !r.as_array().unwrap().contains(&json!("format"))),
        "{required:?}"
    );
    assert_eq!(properties["page"]["type"], json!(["integer", "null"]));
    let file = &properties["file"];
    assert_eq!(file["format"], "uri", "{file}");
    assert_eq!(file["x-mcp-file"]["maxSize"], 1234, "{file}");
    assert!(properties["path"].get("x-mcp-file").is_none());
    let inspect = tools.iter().find(|t| t.name == "inspect").unwrap();
    assert_eq!(
        inspect.input_schema["properties"]["path"]["type"],
        json!(["string", "null"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_base64_message_has_no_final_period() {
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "file": "data:;base64,YW$j" })).await;
    let message = structured(&result)["message"].as_str().unwrap().to_string();
    assert!(message.contains("base64"), "{message}");
    assert!(
        !message.ends_with('.'),
        "error messages end without a period, as on the CLI: {message}"
    );
}

/// A text reader that runs until its budget stops it, and says whether a cancel did.
struct Slow {
    started: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl Reader for Slow {
    fn id(&self) -> &'static str {
        "slow"
    }
    fn version(&self) -> &'static str {
        "0.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, _opts: &ReadOptions, budget: &Budget) -> ReadOutcome {
        self.started.store(true, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(60);
        while budget.check_time().is_ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.cancelled
            .store(budget.is_cancelled(), Ordering::SeqCst);
        ReadOutcome {
            blobs: Vec::new(),
            targets: Vec::new(),
            document: Document::new(source_info(src)),
            completeness: Completeness::Partial,
        }
    }
}

fn slow_pipeline() -> (Pipeline, Arc<AtomicBool>, Arc<AtomicBool>) {
    let started = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut registry = Registry::new();
    registry.register(Box::new(Slow {
        started: started.clone(),
        cancelled: cancelled.clone(),
    }));
    (Pipeline::new(config(), registry), started, cancelled)
}

async fn wait_for(flag: &AtomicBool, within: Duration) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if flag.load(Ordering::SeqCst) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

fn rez_request(args: Value) -> ClientRequest {
    ClientRequest::CallToolRequest(CallToolRequest::new(
        CallToolRequestParams::new("rez").with_arguments(args.as_object().unwrap().clone()),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_a_long_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let (pipeline, started, cancelled) = slow_pipeline();
    let client = connect_to(pipeline).await;
    let handle = client
        .peer()
        .send_cancellable_request(
            rez_request(json!({ "path": path })),
            PeerRequestOptions::no_options(),
        )
        .await
        .unwrap();
    assert!(
        wait_for(&started, Duration::from_secs(10)).await,
        "the read started"
    );
    handle.cancel(None).await.unwrap();
    assert!(
        wait_for(&cancelled, Duration::from_secs(5)).await,
        "the cancel reached the budget"
    );
    // The server goes on serving.
    let result = call(&client, "formats", json!({})).await;
    assert!(text(&result).contains("slow"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_stops_a_long_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let (pipeline, started, cancelled) = slow_pipeline();
    let client = connect_to(pipeline).await;
    let _handle = client
        .peer()
        .send_cancellable_request(
            rez_request(json!({ "path": path })),
            PeerRequestOptions::no_options(),
        )
        .await
        .unwrap();
    assert!(
        wait_for(&started, Duration::from_secs(10)).await,
        "the read started"
    );
    client.cancel().await.unwrap();
    // rmcp gives running calls up to 5 s to answer after the client is gone.
    assert!(
        wait_for(&cancelled, Duration::from_secs(10)).await,
        "the disconnect reached the budget"
    );
}

/// A text reader that returns a one-sheet workbook with a formula that has LaTeX.
struct Book;

impl Reader for Book {
    fn id(&self) -> &'static str {
        "book"
    }
    fn version(&self) -> &'static str {
        "0.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, _opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        document.source.format = FormatId::Xlsx;
        document.body = vec![Block::Section {
            kind: SectionKind::Sheet,
            title: Some("Calc".into()),
            anchor: Some(Anchor("Calc".into())),
            blocks: Vec::new(),
        }];
        document.facets.formulas = vec![Formula {
            anchor: Anchor("Calc!B1".into()),
            expression: "=A1/2".into(),
            dialect: "excel".into(),
            references: vec![Anchor("Calc!A1".into())],
            cached: None,
            role: None,
            pattern: None,
            latex: Some(r"\frac{\mathrm{A1}}{2}".into()),
            note: None,
            kind: Some(FormulaKind::Cell),
            range: None,
            original: None,
        }];
        ReadOutcome {
            blobs: Vec::new(),
            targets: Vec::new(),
            document,
            completeness: Completeness::Complete,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_math_option_drops_the_math_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let mut registry = Registry::new();
    registry.register(Box::new(Book));
    let client = connect_to(Pipeline::new(config(), registry)).await;
    let with = call(
        &client,
        "rez",
        json!({ "path": path, "sections": ["logic"] }),
    )
    .await;
    assert!(text(&with).contains("| Math |"), "{}", text(&with));
    let without = call(
        &client,
        "rez",
        json!({ "path": path, "sections": ["logic"], "math": false }),
    )
    .await;
    assert_eq!(structured(&without)["status"], "complete");
    assert!(text(&without).contains("`=A1/2`"), "{}", text(&without));
    assert!(!text(&without).contains("Math"), "{}", text(&without));
    let bad = call(&client, "rez", json!({ "path": path, "math": "no" })).await;
    let s = structured(&bad);
    assert_eq!(s["status"], "failed");
    assert!(s["message"].as_str().unwrap().contains("math"), "{s}");
}

/// A text reader that returns two assets, one of them for the calling agent to look at.
struct Pictures;

impl Reader for Pictures {
    fn id(&self) -> &'static str {
        "pictures"
    }
    fn version(&self) -> &'static str {
        "0.0.0"
    }
    fn formats(&self) -> &'static [FormatId] {
        &[FormatId::Text]
    }
    fn read(&self, src: &Source, _opts: &ReadOptions, _budget: &Budget) -> ReadOutcome {
        let mut document = Document::new(source_info(src));
        for (id, needs_vision, shows) in [
            ("page-1", true, None),
            ("page-2", false, None),
            // A picture of a region of text kept as laid out: no picture of the file.
            ("page-2-region-1", true, Some("p2:b1")),
        ] {
            document.assets.push(rezzer_model::Asset {
                id: id.into(),
                path: None,
                sha256: "0".repeat(64),
                mime: "image/png".into(),
                caption: None,
                alt: None,
                needs_vision,
                codes: Vec::new(),
                code_unread: false,
                shows: shows.map(|at| rezzer_model::Anchor(at.into())),
                vision_note: None,
                ..rezzer_model::Asset::default()
            });
        }
        ReadOutcome {
            blobs: Vec::new(),
            targets: Vec::new(),
            document,
            completeness: Completeness::Complete,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_reports_needs_vision_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let mut registry = Registry::new();
    registry.register(Box::new(Pictures));
    let client = connect_to(Pipeline::new(config(), registry)).await;
    let result = call(&client, "rez", json!({ "path": path })).await;
    let s = structured(&result);
    // The pictures of the file: the picture of a region of text is not one of them, but
    // it is listed to be looked at.
    assert_eq!(s["assets"], 2, "{s}");
    assert_eq!(
        s["needs_vision"],
        json!(["page-1", "page-2-region-1"]),
        "{s}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_output_dir_must_be_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let client = connect(config()).await;
    for bad in ["relative/out".to_string(), {
        dir.path().join("missing").to_string_lossy().into_owned()
    }] {
        let result = call(&client, "rez", json!({ "path": path, "output_dir": bad })).await;
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{s}");
        assert!(s["message"].as_str().unwrap().contains("output_dir"), "{s}");
    }
    let ok = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": dir.path().to_string_lossy(), "password": "x" }),
    )
    .await;
    assert_eq!(structured(&ok)["status"], "complete");
}

#[test]
fn params_debug_hides_the_password() {
    let params = rezzer_mcp::tools::RezParams {
        password: Some("hunter2-secret".into()),
        ..Default::default()
    };
    let shown = format!("{params:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_wrong_password_type_is_not_echoed() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "path": path, "password": 1234567 })).await;
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    let message = s["message"].as_str().unwrap();
    assert!(message.contains("password"), "{message}");
    assert!(!message.contains("1234567"), "{message}");
    assert!(!text(&result).contains("1234567"));
}

fn office(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_table_style_and_sheets() {
    let client = connect(config()).await;
    let path = office("formula-across-sheets.ods");
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "table_style": "records", "sheets": ["Calculation", "#3"] }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    let md = text(&result);
    assert!(md.contains("table_style: \"records\"\n"), "{md}");
    assert!(
        md.contains("sheets_selected: [\"Calculation\", \"Data\"]\n"),
        "{md}"
    );
    assert!(md.contains("\n- Row "), "{md}");
    assert!(!md.contains("\n## indiceOrga\n"), "{md}");
    // The default is the table style and every sheet.
    let plain = call(
        &client,
        "rez",
        json!({ "path": path, "table_style": "table" }),
    )
    .await;
    assert!(!text(&plain).contains("table_style"), "{}", text(&plain));
    assert!(!text(&plain).contains("\n- Row "), "{}", text(&plain));
    // JSON is the full model.
    let all = call(&client, "rez", json!({ "path": path, "format": "json" })).await;
    let some = call(
        &client,
        "rez",
        json!({ "path": path, "format": "json", "sheets": ["Data"] }),
    )
    .await;
    assert_eq!(text(&all), text(&some));
    // An unknown sheet is a failed result that names the sheets.
    let unknown = call(&client, "rez", json!({ "path": path, "sheets": ["Nope"] })).await;
    assert_eq!(unknown.is_error, Some(true));
    let s = structured(&unknown);
    assert_eq!(s["status"], "failed", "{s}");
    assert_eq!(
        s["message"],
        "unknown sheet \"Nope\"; the workbook has these sheets: \"indiceOrga\", \"Calculation\", \"Data\""
    );
    // The schema.
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let properties = rez.input_schema["properties"].as_object().unwrap();
    let style = &properties["table_style"];
    assert_eq!(style["type"], "string", "{style}");
    assert_eq!(style["enum"], json!(["table", "records"]), "{style}");
    assert_eq!(style["default"], "table", "{style}");
    let sheets = &properties["sheets"];
    assert_eq!(sheets["items"]["type"], "string", "{sheets}");
}

/// The Markdown with the time of its `generated` line taken out. Each answer stamps the second
/// it was made, so two answers for the same file differ there when a second ends between them
/// (seen once on windows-latest: `at: 2026-12-05T08:23:56Z` against `08:23:57Z`). A test that
/// compares two answers compares them without it; the version in the line still counts.
fn without_generated_time(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| match line.strip_prefix("generated: { by: ") {
            Some(rest) => match rest.split_once(", at: ") {
                Some((by, _)) => format!("generated: {{ by: {by}, at: _ }}"),
                None => line.to_string(),
            },
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The cause of the flake in `rez_notes_reaches_the_renderer`: two answers for one file made
/// in two seconds differ in the time of the `generated` line, and only there.
#[tokio::test(flavor = "multi_thread")]
async fn two_answers_a_second_apart_differ_only_in_the_generated_time() {
    let client = connect(config()).await;
    let args = json!({ "path": office("DataValidations-49244.xlsx") });
    let first = text(&call(&client, "rez", args.clone()).await).to_string();
    // Over a second later the clock has passed at least one full second.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let second = text(&call(&client, "rez", args).await).to_string();
    assert_ne!(first, second, "the generated time moved on");
    assert_eq!(
        without_generated_time(&first),
        without_generated_time(&second)
    );
    let other = first.replacen("generated: { by: rezzer/", "generated: { by: rezzer/9", 1);
    assert_ne!(
        without_generated_time(&first),
        without_generated_time(&other),
        "the version still counts"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_notes_reaches_the_renderer() {
    let client = connect(config()).await;
    let path = office("DataValidations-49244.xlsx");
    let read = |notes: Option<&str>| {
        let mut args = json!({ "path": path });
        if let Some(notes) = notes {
            args["notes"] = json!(notes);
        }
        args
    };
    let full = text(&call(&client, "rez", read(Some("full"))).await).to_string();
    assert!(full.contains("found by rules: empty-row gaps"), "{full}");
    let default = text(&call(&client, "rez", read(None)).await).to_string();
    assert!(!default.contains("empty-row gaps"), "{default}");
    assert!(default.contains("`--notes full` shows them."), "{default}");
    let brief = call(&client, "rez", read(Some("brief"))).await;
    assert_eq!(
        without_generated_time(&default),
        without_generated_time(text(&brief))
    );
    let bad = call(&client, "rez", read(Some("some"))).await;
    assert_eq!(bad.is_error, Some(true));
    let message = structured(&bad)["message"].as_str().unwrap().to_string();
    assert!(message.starts_with("notes"), "{message}");
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let notes = &rez.input_schema["properties"]["notes"];
    assert_eq!(notes["enum"], json!(["full", "brief", "none"]), "{notes}");
    assert_eq!(notes["default"], "brief", "{notes}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_bad_table_style_is_failed() {
    let client = connect(config()).await;
    let path = office("formula-across-sheets.ods");
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "table_style": "ข้อมูล" }),
    )
    .await;
    let message = structured(&result)["message"].as_str().unwrap().to_string();
    assert!(message.contains("\"ข้อมูล\""), "{message}");
    assert!(message.starts_with("table_style"), "{message}");
    for style in [json!("rows"), json!(5), json!(["records"])] {
        let result = call(
            &client,
            "rez",
            json!({ "path": path, "table_style": style }),
        )
        .await;
        assert_eq!(result.is_error, Some(true), "{style}");
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{style}: {s}");
        let message = s["message"].as_str().unwrap();
        assert!(message.starts_with("table_style"), "{style}: {message}");
        assert!(!message.ends_with('.'), "{message}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_sheets_must_be_strings() {
    let client = connect(config()).await;
    let path = office("formula-across-sheets.ods");
    for sheets in [json!([1]), json!("Data"), json!(["Data", null])] {
        let result = call(&client, "rez", json!({ "path": path, "sheets": sheets })).await;
        assert_eq!(result.is_error, Some(true), "{sheets}");
        let s = structured(&result);
        assert_eq!(s["status"], "failed", "{sheets}: {s}");
        let message = s["message"].as_str().unwrap();
        assert!(message.starts_with("sheets"), "{sheets}: {message}");
        assert!(!message.ends_with('.'), "{message}");
    }
    let params = rezzer_mcp::tools::RezParams::from_arguments(
        json!({ "path": "a", "table_style": "records", "sheets": ["Data"] })
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let shown = format!("{params:?}");
    assert!(shown.contains("table_style: Some(\"records\")"), "{shown}");
    assert!(shown.contains("sheets: Some([\"Data\"])"), "{shown}");
}

// ---------------------------------------------------------------------------------------
// Writing files with output_dir: a main document and its parts (spec 8a.4)

/// Markdown far over 10,000 tokens, in chapters.
fn book() -> String {
    let mut text = String::from("# Book\n\n");
    for c in 1..=30 {
        text.push_str(&format!("## Chapter {c}\n\n"));
        for _ in 0..8 {
            text.push_str(&"Words of a chapter that fill its pages. ".repeat(12));
            text.push_str("\n\n");
        }
    }
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_output_dir_returns_main_document() {
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let path = write(src.path(), "book.markdown", &book());
    let client = connect(config()).await;
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path().to_string_lossy() }),
    )
    .await;
    assert_ne!(result.is_error, Some(true));
    let main = out.path().join("book.markdown.md");
    let written = std::fs::read_to_string(&main).unwrap();
    assert_eq!(text(&result), written, "the text is the main document");
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert_eq!(s["pages"], 1);
    assert_eq!(s["main_file"], main.to_string_lossy().as_ref());
    let parts = s["parts"].as_array().unwrap();
    assert!(parts.len() >= 3, "{s}");
    for part in parts {
        let rel = part["path"].as_str().unwrap();
        assert!(rel.starts_with("book.markdown.parts/"), "{rel}");
        assert!(out.path().join(rel).is_file(), "{rel}");
        assert!(written.contains(&format!("]({rel})")), "{rel}");
        assert!(
            part["title"].as_str().unwrap().starts_with("Book: "),
            "{part}"
        );
        assert!(!part["location"].as_str().unwrap().is_empty(), "{part}");
    }
    // part_size 0 writes one file and removes the parts.
    let one = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path().to_string_lossy(), "part_size": 0 }),
    )
    .await;
    assert_eq!(structured(&one)["parts"], json!([]));
    assert!(!out.path().join("book.markdown.parts").exists());
    // The one file is over a page, so the text is its first page.
    let whole = std::fs::read_to_string(&main).unwrap();
    assert!(!whole.contains("](book.markdown.parts/"));
    assert_eq!(structured(&one)["pages"], 2);
    let first = text(&one).split("\n\nPage 1 of 2.").next().unwrap();
    assert!(whole.starts_with(first));
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_without_output_dir_pages_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "book.markdown", &book());
    let direct = Pipeline::new(config(), registry())
        .run_path(Path::new(&path), &rezzer_pipeline::Request::default());
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "path": path, "page": 2 })).await;
    let s = structured(&result);
    assert_eq!(s["pages"], direct.markdown_pages.len(), "{s}");
    assert!(
        text(&result).starts_with(direct.markdown_pages[1].as_str()),
        "the page as the renderer wrote it"
    );
    assert_eq!(s["parts"], json!([]));
    assert_eq!(s["main_file"], Value::Null);
    let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "assets",
            "format",
            "losses",
            "main_file",
            "needs_vision",
            "page",
            "pages",
            "parts",
            "sha256",
            "status",
            "vision_failed",
            "vision_read"
        ]
    );
    assert_eq!(s["vision_read"], json!([]));
    assert_eq!(s["vision_failed"], json!([]));
    // Nothing was written next to the source.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_part_size_needs_output_dir() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let client = connect(config()).await;
    let result = call(&client, "rez", json!({ "path": path, "part_size": 5000 })).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result), "part_size needs output_dir");
    assert_eq!(structured(&result)["status"], "failed");
    let below = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": dir.path().to_string_lossy(), "part_size": 2499 }),
    )
    .await;
    assert_eq!(text(&below), "part_size must be 0 or at least 2500");
    assert!(!dir.path().join("a.txt.md").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_part_size_must_be_integer() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "some text\n");
    let out = dir.path().to_string_lossy().into_owned();
    let client = connect(config()).await;
    for bad in [
        json!("many"),
        json!(2500.5),
        json!(-1),
        json!(true),
        json!([2500]),
    ] {
        let result = call(
            &client,
            "rez",
            json!({ "path": path, "output_dir": out, "part_size": bad }),
        )
        .await;
        assert_eq!(result.is_error, Some(true), "{bad}");
        assert!(
            text(&result).starts_with("part_size must be an integer (0 or higher), not "),
            "{bad}: {}",
            text(&result)
        );
    }
    // Lenient like page: an integral number or a numeric string.
    for good in [json!(2500), json!(2500.0), json!("2500")] {
        let result = call(
            &client,
            "rez",
            json!({ "path": path, "output_dir": out, "part_size": good }),
        )
        .await;
        assert_eq!(structured(&result)["status"], "complete", "{good}");
    }
    let tools = client.list_all_tools().await.unwrap();
    let rez = tools.iter().find(|t| t.name == "rez").unwrap();
    let schema = &rez.input_schema["properties"]["part_size"];
    assert_eq!(schema["minimum"], 0, "{schema}");
    assert_eq!(schema["default"], 10000, "{schema}");
    // Doc comments keep their line breaks; compare the words.
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        words(schema["description"].as_str().unwrap()),
        "Largest part in tokens when output_dir is set. A larger document is written as a main document plus parts, and the main document is returned. 0 writes one file. Default 10000."
    );
    let output_dir = words(
        rez.input_schema["properties"]["output_dir"]["description"]
            .as_str()
            .unwrap(),
    );
    assert!(
        output_dir.contains("The Markdown is written there too, as <file name>.md."),
        "{output_dir}"
    );
    assert!(output_dir.contains("a folder next to it"), "{output_dir}");
    assert!(
        output_dir.contains(
            "and so does a device name like CON. The dots and spaces at the end of a name \
             become '_' too."
        ),
        "{output_dir}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_json_names_parts() {
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let path = write(src.path(), "book.markdown", &book());
    let client = connect(config()).await;
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path().to_string_lossy(), "format": "json" }),
    )
    .await;
    let doc: Value = serde_json::from_str(text(&result)).expect("the text is the model");
    assert!(doc["body"].as_array().unwrap().len() > 30);
    let s = structured(&result);
    let parts = s["parts"].as_array().unwrap();
    assert!(parts.len() >= 3, "{s}");
    let json = std::fs::read_to_string(out.path().join("book.markdown.json")).unwrap();
    assert_eq!(json.trim_end(), text(&result).trim_end());
    assert!(out.path().join("book.markdown.md").is_file());
}

/// A paged result without output_dir, fixed as a snapshot: page 2 of a short document at a
/// small page size, which holds no frontmatter, plus its paging line.
#[tokio::test(flavor = "multi_thread")]
async fn rez_without_output_dir_page_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let mut garden = String::from("# Garden\n\n");
    for (name, plants) in [
        ("Spring", "Tulips, crocus and snowdrops come first."),
        ("Summer", "Roses and lavender need sun and little water."),
        (
            "Autumn",
            "Asters bloom late, and the leaves go on the compost.",
        ),
        ("Winter", "The beds rest under straw until March."),
    ] {
        garden.push_str(&format!("## {name}\n\n"));
        for _ in 0..12 {
            garden.push_str(plants);
            garden.push(' ');
        }
        garden.push_str("\n\n");
    }
    let path = write(dir.path(), "garden.md", &garden);
    let mut cfg = config();
    cfg.limits.page_tokens = 300;
    let client = connect(cfg).await;
    let result = call(&client, "rez", json!({ "path": path, "page": 2 })).await;
    let s = structured(&result);
    assert!(s["pages"].as_u64().unwrap() > 2, "{s}");
    let page = text(&result);
    assert!(
        !page.contains("\n---\n") && !page.starts_with("---"),
        "{page}"
    );
    insta::assert_snapshot!(page);
}

/// `bytes` as a base64 `data:` URI named `name`.
fn base64_uri(name: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:text/plain;name={name};base64,{data}")
}

/// Ends a call that gets no answer, so silence fails the test instead of hanging it.
const ANSWER_WITHIN: Duration = Duration::from_secs(120);

#[tokio::test(flavor = "multi_thread")]
async fn a_data_uri_over_16_mib_is_read() {
    // rmcp's own line transport drops lines over 16 MiB without an answer.
    let line = "Rezzer reads this line again and again.\n";
    let file = line.repeat((13 << 20) / line.len());
    let uri = base64_uri("big.txt", file.as_bytes());
    assert!(uri.len() > 16 << 20);
    let client = connect(config()).await;
    let result = tokio::time::timeout(
        ANSWER_WITHIN,
        call(&client, "rez", json!({ "file": uri, "page": 1 })),
    )
    .await
    .expect("an answer");
    let s = structured(&result);
    assert_eq!(s["status"], "complete", "{s}");
    assert!(text(&result).contains("big.txt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_advertised_max_size_fits_percent_encoded() {
    let mut small = config();
    small.limits.max_inline_bytes = 1 << 20;
    let client = connect(small).await;
    // A file of the largest size, every byte percent-encoded: three bytes per byte.
    let uri = format!("data:text/plain;name=max.txt,{}", "%41".repeat(1 << 20));
    let result = tokio::time::timeout(ANSWER_WITHIN, call(&client, "rez", json!({ "file": uri })))
        .await
        .expect("an answer");
    assert_eq!(structured(&result)["status"], "complete");
    // One byte more is Rezzer's own too-large result.
    let uri = base64_uri("over.txt", &vec![b'a'; (1 << 20) + 1]);
    let result = tokio::time::timeout(ANSWER_WITHIN, call(&client, "rez", json!({ "file": uri })))
        .await
        .expect("an answer");
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    let message = s["message"].as_str().unwrap();
    assert!(message.contains("too large to send inline"), "{s}");
    assert!(message.ends_with("give it by path"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_advertised_max_size_fits_as_json_escapes() {
    let mut small = config();
    small.limits.max_inline_bytes = 1 << 20;
    let client = connect(small).await;
    // Control characters go over the wire as \u00XX: six bytes per byte of the file.
    let uri = format!("data:text/plain;name=esc.txt,{}", "\u{1}".repeat(1 << 20));
    let line = serde_json::to_string(&uri).unwrap().len();
    assert!(line > 6 << 20, "{line}");
    let params = CallToolRequestParams::new("rez".to_string())
        .with_arguments(json!({ "file": uri }).as_object().unwrap().clone());
    let result = tokio::time::timeout(ANSWER_WITHIN, client.call_tool(params))
        .await
        .expect("an answer")
        .expect("a tool result, not the error for a message over the bound");
    let s = structured(&result);
    let message = s["message"].as_str().unwrap_or("");
    assert!(!message.contains("too large"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inline_file_has_its_own_limit_and_a_path_does_not() {
    let mut small = config();
    small.limits.max_inline_bytes = 8;
    let client = connect(small).await;
    let result = call(&client, "rez", json!({ "file": "data:,123456789" })).await;
    let s = structured(&result);
    assert_eq!(s["status"], "failed", "{s}");
    assert!(s["message"].as_str().unwrap().contains("too large"), "{s}");
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "123456789 and more than eight bytes\n");
    let result = call(&client, "rez", json!({ "path": path })).await;
    assert_eq!(structured(&result)["status"], "complete");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_over_the_bound_gets_an_error_answer() {
    let mut small = config();
    small.limits.max_inline_bytes = 1 << 20;
    let max = rezzer_mcp::transport::max_message_bytes(1 << 20);
    let client = connect(small).await;
    let uri = base64_uri("huge.txt", &vec![b'a'; max]);
    let params = CallToolRequestParams::new("rez".to_string())
        .with_arguments(json!({ "file": uri }).as_object().unwrap().clone());
    let answer = tokio::time::timeout(ANSWER_WITHIN, client.call_tool(params))
        .await
        .expect("an answer, not silence");
    let Err(rmcp::ServiceError::McpError(error)) = answer else {
        panic!("a protocol error: {answer:?}");
    };
    assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_REQUEST);
    assert!(error.message.contains(&format!("{max} bytes")), "{error:?}");
    assert!(error.message.contains("by path"), "{error:?}");
    // The connection goes on.
    let result = call(&client, "rez", json!({ "file": "data:,ok" })).await;
    assert_eq!(structured(&result)["status"], "complete");
}

/// A client that speaks raw JSON-RPC lines, so a test chooses the protocol version of the
/// handshake and sees exactly what is on the wire.
struct Raw {
    write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    read: tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    next_id: u64,
    /// The protocol version the server answered to `initialize` with.
    negotiated: String,
    /// The capabilities the server advertised.
    capabilities: Value,
}

impl Raw {
    /// Connects and runs the handshake asking for `version`.
    async fn connect(version: &str) -> Raw {
        let pipeline = Arc::new(Pipeline::new(config(), registry()));
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let (server_read, server_write) = tokio::io::split(server_io);
        tokio::spawn(async move {
            let _ = rezzer_mcp::serve_io(pipeline, no_vision(), server_read, server_write).await;
        });
        let (read, write) = tokio::io::split(client_io);
        let mut raw = Raw {
            write,
            read: tokio::io::BufReader::new(read),
            next_id: 0,
            negotiated: String::new(),
            capabilities: Value::Null,
        };
        let answer = raw
            .request(
                "initialize",
                json!({
                    "protocolVersion": version,
                    "capabilities": {},
                    "clientInfo": { "name": "raw", "version": "0" }
                }),
            )
            .await;
        raw.negotiated = answer["result"]["protocolVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("a protocol version: {answer}"))
            .to_string();
        let expected = if version == "2026-07-28" {
            "2025-11-25"
        } else {
            version
        };
        assert_eq!(raw.negotiated, expected, "asked for {version}");
        raw.capabilities = answer["result"]["capabilities"].clone();
        raw.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        raw
    }

    async fn send(&mut self, message: Value) {
        use tokio::io::AsyncWriteExt;
        let mut line = message.to_string();
        line.push('\n');
        self.write.write_all(line.as_bytes()).await.unwrap();
    }

    /// Sends a request and returns the whole JSON-RPC answer (`result` or `error`).
    async fn request(&mut self, method: &str, params: Value) -> Value {
        use tokio::io::AsyncBufReadExt;
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(ANSWER_WITHIN, self.read.read_line(&mut line))
                .await
                .expect("an answer, not silence")
                .unwrap();
            assert!(n > 0, "the server closed the connection");
            let message: Value = serde_json::from_str(&line).expect("a JSON line");
            if message["id"] == json!(id) {
                return message;
            }
        }
    }
}

/// The versions a client may negotiate over stdio. `2026-07-28` has no `initialize`, so a
/// client that asks for it in the handshake gets the newest version that has one.
const HANDSHAKE_VERSIONS: [&str; 5] = [
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];

#[tokio::test(flavor = "multi_thread")]
async fn every_served_method_answers_after_initialize_in_every_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "hello\n");
    for version in HANDSHAKE_VERSIONS {
        let mut raw = Raw::connect(version).await;
        let ping = raw.request("ping", json!({})).await;
        assert_eq!(ping["result"], json!({}), "{version}: {ping}");
        let list = raw.request("tools/list", json!({})).await;
        let mut names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("{version}: {list}"))
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "formats", "inspect", "job", "list", "overview", "read", "rez"
            ],
            "{version}"
        );
        for (tool, args) in [
            ("rez", json!({ "path": path })),
            ("inspect", json!({ "path": path })),
            ("formats", json!({})),
        ] {
            let answer = raw
                .request("tools/call", json!({ "name": tool, "arguments": args }))
                .await;
            assert!(answer["result"].is_object(), "{version} {tool}: {answer}");
            assert_eq!(
                answer["result"]["isError"],
                json!(false),
                "{version} {tool}"
            );
        }
    }
}

/// The server advertises tools, whose list changes when the vision model is installed or
/// removed, the tasks extension for long vision calls, and resources with the skills extension
/// for the skill that says how to read the output. The skill never changes while the server
/// runs, so resources have no listChanged and no subscribe.
#[tokio::test(flavor = "multi_thread")]
async fn tools_resources_skills_and_tasks_are_advertised() {
    for version in HANDSHAKE_VERSIONS {
        let raw = Raw::connect(version).await;
        let caps = &raw.capabilities;
        let keys: Vec<&String> = caps
            .as_object()
            .unwrap_or_else(|| panic!("{version}: {caps}"))
            .keys()
            .collect();
        assert_eq!(
            keys,
            ["extensions", "resources", "tools"],
            "{version}: {caps}"
        );
        assert_eq!(caps["tools"], json!({ "listChanged": true }), "{version}");
        assert_eq!(caps["resources"], json!({}), "{version}");
        assert_eq!(
            caps["extensions"],
            json!({
                "io.modelcontextprotocol/skills": {},
                "io.modelcontextprotocol/tasks": {}
            }),
            "{version}"
        );
    }
}

/// rmcp 3.11.0 (PR 1446): a method of a capability the server does not advertise answers
/// -32601 (method not found). Before, the default handlers answered an empty success.
#[tokio::test(flavor = "multi_thread")]
async fn methods_of_unadvertised_capabilities_are_method_not_found() {
    for version in HANDSHAKE_VERSIONS {
        let mut raw = Raw::connect(version).await;
        for (method, params) in [
            ("prompts/list", json!({})),
            (
                "completion/complete",
                json!({
                    "ref": { "type": "ref/prompt", "name": "x" },
                    "argument": { "name": "a", "value": "" }
                }),
            ),
        ] {
            let answer = raw.request(method, params).await;
            assert_eq!(
                answer["error"]["code"],
                json!(-32601),
                "{version} {method}: {answer}"
            );
        }
        // The connection goes on, and the advertised capability still answers.
        let list = raw.request("tools/list", json!({})).await;
        assert!(list["result"]["tools"].is_array(), "{version}: {list}");
    }
}

/// What a client of each protocol version receives for each tool: one text block, a
/// structured content that is a JSON object (rmcp 3.11.0 omits a non-object one for
/// versions before 2026-07-28, so an object must pass), and for `rez`, `overview`, `list`
/// and `read` an output schema whose root type is `object`.
#[tokio::test(flavor = "multi_thread")]
async fn tool_results_keep_their_shape_in_every_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.txt", "hello\n");
    for version in HANDSHAKE_VERSIONS {
        let mut raw = Raw::connect(version).await;
        let list = raw.request("tools/list", json!({})).await;
        for tool in list["result"]["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["inputSchema"]["type"], "object", "{version} {name}");
            if ["rez", "overview", "list", "read"].contains(&name) {
                assert_eq!(tool["outputSchema"]["type"], "object", "{version} {name}");
            }
        }
        let names: Vec<String> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for tool in &names {
            // The key every answer of a known tool has; a new tool is still checked for the
            // shape (and needs a line here for its key).
            let (args, key) = match tool.as_str() {
                "rez" => (json!({ "path": path }), Some("status")),
                "inspect" => (json!({ "path": path }), Some("sha256")),
                "formats" => (json!({}), Some("formats")),
                "job" => (json!({}), Some("status")),
                "overview" => (json!({}), Some("status")),
                "list" => (json!({}), Some("status")),
                "read" => (json!({}), Some("status")),
                _ => (json!({}), None),
            };
            let answer = raw
                .request("tools/call", json!({ "name": tool, "arguments": args }))
                .await;
            let result = &answer["result"];
            let content = result["content"]
                .as_array()
                .unwrap_or_else(|| panic!("{answer}"));
            assert_eq!(content.len(), 1, "{version} {tool}: {answer}");
            assert_eq!(content[0]["type"], "text", "{version} {tool}");
            assert!(
                result["structuredContent"].is_object(),
                "{version} {tool}: {answer}"
            );
            if let Some(key) = key {
                assert!(
                    result["structuredContent"].get(key).is_some(),
                    "{version} {tool} lacks {key}: {answer}"
                );
            }
        }
        // A failed result keeps its structured object too.
        let failed = raw
            .request(
                "tools/call",
                json!({ "name": "rez", "arguments": { "path": "/nonexistent/none.txt" } }),
            )
            .await;
        assert_eq!(failed["result"]["isError"], json!(true), "{version}");
        assert_eq!(
            failed["result"]["structuredContent"]["status"], "failed",
            "{version}: {failed}"
        );
    }
}

// ---- One mail file (path form gets the mail layout) ----

fn mail_registry() -> Registry {
    let mut registry = registry();
    registry.register(Box::new(rezzer_read_mail::MailReader));
    registry
}

async fn connect_mail() -> RunningService<RoleClient, ()> {
    connect_to(Pipeline::new(config(), mail_registry())).await
}

/// A mail from Anne to Bert with one text attachment, built here.
fn eml() -> String {
    "From: Anne <anne@example.org>\r\n\
     To: Bert <bert@example.org>\r\n\
     Subject: Quarterly notes\r\n\
     Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
     Message-ID: <task15mcp@example.org>\r\n\
     MIME-Version: 1.0\r\n\
     Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
     \r\n\
     --b1\r\n\
     Content-Type: text/plain; charset=utf-8\r\n\
     \r\n\
     Hello Bert, the notes are attached.\r\n\
     --b1\r\n\
     Content-Type: text/plain; charset=utf-8; name=\"notes.txt\"\r\n\
     Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
     \r\n\
     The attached notes say pineapple.\r\n\
     --b1--\r\n"
        .to_string()
}

fn key_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_eml_with_output_dir() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let path = write(src.path(), "notes.eml", &eml());
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path() }),
    )
    .await;
    let s = structured(&result);
    assert_ne!(result.is_error, Some(true), "{s}");
    let mails = key_files(&out.path().join("mail"));
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert!(mails[0].ends_with(".md"), "{mails:?}");
    assert!(
        text(&result).contains(&format!("mail/{}", mails[0])),
        "{}",
        text(&result)
    );
    assert_eq!(key_files(&out.path().join("attachment")).len(), 1);
    assert_eq!(s["status"], "complete", "{s}");
    let main = s["main_file"].as_str().expect("the mail file is named");
    // An absolute path of the system, with its own separator.
    assert!(
        std::path::Path::new(main).ends_with(std::path::Path::new("mail").join(&mails[0])),
        "{main} {mails:?}"
    );
    assert!(!out.path().join("notes.eml.md").exists());
    // The layout root is named.
    assert_eq!(
        s["output_dir"],
        out.path().to_string_lossy().as_ref(),
        "{s}"
    );
}

/// An mbox file of two mails: the second is `eml()` with its own Message-ID and body.
fn mbox_of_two() -> String {
    let second = eml()
        .replace("<task15mcp@example.org>", "<task15mcp-2@example.org>")
        .replace("Hello Bert, the notes", "Hello again, the notes");
    let mut text = String::new();
    for m in [eml(), second] {
        text.push_str("From anne@example.org Mon Dec  7 09:30:00 2026\r\n");
        text.push_str(&m);
        text.push_str("\r\n");
    }
    text
}

/// Final wave C (Task 20 review N1): an mbox path with output_dir stays a stateless read, no
/// job: every mail in `mail/`, no job id, no run folder and no journal. Pins present behaviour.
#[tokio::test(flavor = "multi_thread")]
async fn rez_mbox_with_output_dir_stays_stateless() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let path = write(src.path(), "box.mbox", &mbox_of_two());
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path() }),
    )
    .await;
    let s = structured(&result);
    assert_ne!(result.is_error, Some(true), "{s}");
    assert!(s["job_id"].is_null(), "{s}");
    assert!(s["address"].is_null(), "{s}");
    let mails = key_files(&out.path().join("mail"));
    assert_eq!(mails.len(), 2, "{mails:?}");
    for m in &mails {
        assert!(
            text(&result).contains(&format!("mail/{m}")),
            "{}",
            text(&result)
        );
    }
    // Only the mail layout: no run folder, no `.rezzer` state, no overview.
    assert_eq!(key_files(out.path()), ["attachment", "mail"]);
}

/// Final wave C (Task 20 review N4): an mbox mailbox without output_dir names the MCP remedy,
/// output_dir, not the command line, in the text and in the structured message.
#[tokio::test(flavor = "multi_thread")]
async fn rez_mbox_without_output_dir_names_output_dir() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let path = write(src.path(), "box.mbox", &mbox_of_two());
    let result = call(&client, "rez", json!({ "path": path })).await;
    let s = structured(&result);
    assert_eq!(result.is_error, Some(true), "{s}");
    let message = s["message"].as_str().expect("a message");
    for said in [text(&result), message] {
        assert!(said.contains("is an mbox mailbox with 2 mails"), "{said}");
        assert!(said.contains("output_dir"), "{said}");
        assert!(!said.contains("rezzer convert"), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_eml_without_output_dir_shows_attachment_sections() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let path = write(src.path(), "notes.eml", &eml());
    let result = call(&client, "rez", json!({ "path": path })).await;
    assert_ne!(result.is_error, Some(true));
    assert!(
        text(&result).contains("Attachment: notes.txt"),
        "{}",
        text(&result)
    );
    assert!(text(&result).contains("pineapple"));
    let json_result = call(&client, "rez", json!({ "path": path, "format": "json" })).await;
    assert!(!text(&json_result).contains("pineapple"));
    assert!(text(&json_result).contains("Hello Bert"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_eml_as_file_says_to_use_path() {
    let client = connect_mail().await;
    let out = tempfile::tempdir().unwrap();
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, eml());
    let file = format!("data:message/rfc822;name=notes.eml;base64,{data}");
    let result = call(
        &client,
        "rez",
        json!({ "file": file, "output_dir": out.path() }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{}", text(&result));
    assert!(
        text(&result)
            .contains("a mail given as file is not written in the mail layout: give it as path"),
        "{}",
        text(&result)
    );
    // Read as today: one document in the output folder, no mail layout.
    assert!(out.path().join("notes.eml.md").exists());
    assert!(!out.path().join("mail").exists());
    // The attachment is not written, so no link points to it; a loss says why.
    let md = std::fs::read_to_string(out.path().join("notes.eml.md")).unwrap();
    assert!(!md.contains("has_attachment"), "{md}");
    assert!(!md.contains("attachment/"), "{md}");
    assert!(md.contains("not read as a document of its own"), "{md}");
    // Without output_dir the line is not added.
    let plain = call(&client, "rez", json!({ "file": file })).await;
    assert!(!text(&plain).contains("give it as path"));
}

/// RFC 2046's example sent as data with output_dir: its forwarded mail is not written, so the
/// file links no part (no `[[mail/`, no `[[attachment/`, no `link:`), and a loss counts it.
/// (Without a reader for parts the plain read derives only the forward.)
#[tokio::test(flavor = "multi_thread")]
async fn rez_mail_as_file_links_no_unwritten_forward() {
    let client = connect_mail().await;
    let out = tempfile::tempdir().unwrap();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/mail/eml-rfc2046-multipart-example.eml");
    let data = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        std::fs::read(corpus).unwrap(),
    );
    let file = format!("data:message/rfc822;name=example.eml;base64,{data}");
    let result = call(
        &client,
        "rez",
        json!({ "file": file, "output_dir": out.path() }),
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{}", text(&result));
    let md = std::fs::read_to_string(out.path().join("example.eml.md")).unwrap();
    for absent in ["[[mail/", "[[attachment/", "link: "] {
        assert!(!md.contains(absent), "{absent} in {md}");
    }
    assert!(
        md.contains("1 part it holds is not read as a document of its own"),
        "{md}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_eml_takes_account_addresses() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let path = write(src.path(), "notes.eml", &eml());
    let tags = |out: &Path| {
        let name = key_files(&out.join("mail")).remove(0);
        let md = std::fs::read_to_string(out.join("mail").join(name)).unwrap();
        md.lines()
            .find(|l| l.starts_with("tags:"))
            .unwrap()
            .to_string()
    };
    let none = tempfile::tempdir().unwrap();
    call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": none.path() }),
    )
    .await;
    assert!(!tags(none.path()).contains("\"received\""));
    let given = tempfile::tempdir().unwrap();
    call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": given.path(), "account_addresses": ["bert@example.org"] }),
    )
    .await;
    assert!(tags(given.path()).contains("\"received\""));
    let bad = call(
        &client,
        "rez",
        json!({ "path": path, "account_addresses": "bert@example.org" }),
    )
    .await;
    assert_eq!(bad.is_error, Some(true));
    assert!(!text(&bad).contains("bert@example.org"), "{}", text(&bad));
}

#[tokio::test(flavor = "multi_thread")]
async fn rez_eml_refused_output_folder_is_passed_on() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let refused = out.path().join("mail");
    std::fs::create_dir(&refused).unwrap();
    let path = write(src.path(), "notes.eml", &eml());
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": refused }),
    )
    .await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(structured(&result)["status"], "failed");
    assert!(text(&result).contains("mail"), "{}", text(&result));
    assert!(!refused.join("mail").exists());
}

/// A folder holding a Maildir store is a job, as any folder is; its summary counts the mails,
/// the attachments and the copies, and the job's text names them.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[tokio::test(flavor = "multi_thread")]
async fn rez_maildir_store_starts_a_job() {
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let store = src.path().join("Mail");
    for sub in ["cur", "new", "tmp", ".Sent/cur", ".Sent/new", ".Sent/tmp"] {
        std::fs::create_dir_all(store.join(sub)).unwrap();
    }
    std::fs::write(store.join("cur/1.host:2,S"), eml()).unwrap();
    let sent = eml().replace(
        "Hello Bert, the notes are attached.",
        "Hello Bert, the notes are attached (sent).",
    );
    std::fs::write(store.join(".Sent/cur/2.host:2,S"), sent).unwrap();
    let result = call(
        &client,
        "rez",
        json!({ "path": store, "output_dir": out.path() }),
    )
    .await;
    let s = structured(&result);
    assert_ne!(result.is_error, Some(true), "{s}");
    assert_eq!(s["status"], "started", "{s}");
    // `mail` is a folder of the output root, so the run folder gets another name.
    assert!(
        s["address"]
            .as_str()
            .is_some_and(|a| a.starts_with("Mail-")),
        "{s}"
    );
    let id = s["job_id"].as_str().expect("a job id").to_string();
    let result = call(&client, "job", json!({ "job_id": id, "wait_seconds": 50 })).await;
    let s = structured(&result);
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["summary"]["mails"], 1, "{s}");
    assert_eq!(s["summary"]["attachments"], 1, "{s}");
    assert_eq!(s["summary"]["copies"], 1, "{s}");
    assert!(
        text(&result).contains("; 1 mail, 1 attachment, 1 copy\n"),
        "{}",
        text(&result)
    );
    assert_eq!(key_files(&out.path().join("mail")).len(), 1);
}

/// A mail with a picture sent as an attachment: every `rez` path names the picture in the
/// structured answer (assets and needs_vision), not only in the Markdown. With output_dir the
/// picture is named by its written file.
#[tokio::test(flavor = "multi_thread")]
async fn rez_mail_with_a_picture_names_it_for_vision_on_every_path() {
    const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";
    let mail = format!(
        "From: Anne <anne@example.org>\r\nTo: Bert <bert@example.org>\r\nSubject: Fish\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\nMessage-ID: <fishmcp@example.org>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nHere is the fish.\r\n--b1\r\n\
         Content-Type: image/gif; name=\"fish.gif\"\r\nContent-Transfer-Encoding: base64\r\n\
         Content-Disposition: attachment; filename=\"fish.gif\"\r\n\r\n{GIF}\r\n--b1--\r\n"
    );
    let client = connect_mail().await;
    let src = tempfile::tempdir().unwrap();
    let path = write(src.path(), "fish.eml", &mail);
    // Path and output_dir: the mail layout.
    let out = tempfile::tempdir().unwrap();
    let result = call(
        &client,
        "rez",
        json!({ "path": path, "output_dir": out.path() }),
    )
    .await;
    let s = structured(&result);
    assert_eq!(s["assets"], 1, "{s}");
    let vision = s["needs_vision"].as_array().expect("a list").clone();
    assert_eq!(vision.len(), 1, "{s}");
    let file = vision[0].as_str().unwrap();
    assert!(
        file.starts_with("mail/") && file.ends_with(".assets/mail-2.gif"),
        "{file}"
    );
    assert!(out.path().join(file).is_file(), "{file}");
    // Path without output_dir, and data with and without output_dir.
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &mail);
    let file = format!("data:message/rfc822;name=fish.eml;base64,{data}");
    let out = tempfile::tempdir().unwrap();
    for args in [
        json!({ "path": path }),
        json!({ "file": file }),
        json!({ "file": file, "output_dir": out.path() }),
    ] {
        let result = call(&client, "rez", args.clone()).await;
        let s = structured(&result);
        assert_eq!(s["assets"], 1, "{args} {s}");
        assert_eq!(s["needs_vision"], json!(["mail-2"]), "{args} {s}");
    }
}
