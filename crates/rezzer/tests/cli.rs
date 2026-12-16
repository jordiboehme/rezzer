// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end tests of the `rezzer` binary. Every command runs with HOME, XDG_CONFIG_HOME
//! and the cache dir inside a temp dir, so the user's real config and cache are never used.

use std::path::PathBuf;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use rezzer_model::Document;
use tempfile::TempDir;

const AT: &str = "2026-10-19T08:30:00Z";

struct Env {
    root: TempDir,
}

impl Env {
    fn new() -> Env {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config/rezzer");
        std::fs::create_dir_all(&config).unwrap();
        let cache = root.path().join("cache");
        std::fs::write(
            config.join("config.toml"),
            format!("cache_dir = {:?}\n", cache.to_str().unwrap()),
        )
        .unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        Env { root }
    }

    fn cmd(&self) -> Command {
        let mut cmd = cargo_bin_cmd!("rezzer");
        cmd.env("HOME", self.root.path().join("home"))
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("REZZER_GENERATED_AT", AT)
            .current_dir(self.root.path());
        cmd
    }

    fn file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.root.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn cache_entries(&self) -> usize {
        std::fs::read_dir(self.root.path().join("cache"))
            .map(|d| d.count())
            .unwrap_or(0)
    }
}

fn broken_csv() -> String {
    let mut csv = String::from("id,qty,price\n");
    for i in 1..=30 {
        match i {
            3 => csv.push_str("3,4\n"),
            4 => csv.push_str("4,7,8,9\n"),
            _ => csv.push_str(&format!("{i},{},{}\n", i * 3 % 7, i * 5 % 11)),
        }
    }
    csv
}

const MARKDOWN: &[u8] = b"# Notes\n\nSome text with *emphasis*.\n\n## Part\n\nMore.\n";

#[test]
fn read_markdown_prints_frontmatter() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    env.cmd()
        .arg("read")
        .arg(&md)
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("---\ntype: source\n"))
        .stdout(predicate::str::contains(AT))
        .stdout(predicate::str::contains("Some text with"));
    assert_eq!(env.cache_entries(), 1, "the cache lives in the temp dir");
}

#[test]
fn rez_alias_works() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    let read = env.cmd().arg("read").arg(&md).output().unwrap();
    let rez = env.cmd().arg("rez").arg(&md).output().unwrap();
    assert!(rez.status.success());
    assert_eq!(read.stdout, rez.stdout);
}

#[test]
fn missing_path_exits_1() {
    let env = Env::new();
    env.cmd()
        .args(["read", "does-not-exist.md"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::starts_with("rezzer: "))
        .stderr(predicate::str::contains("not found"))
        .stderr(predicate::function(|s: &str| s.lines().count() == 1));
}

#[test]
fn web_address_path_is_refused_without_a_request() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let env = Env::new();
    for scheme in ["http", "https", "HTTP", "hTTps"] {
        let address = format!("{scheme}://127.0.0.1:{port}/page.html");
        env.cmd()
            .args(["read", &address])
            .assert()
            .code(1)
            .stdout("")
            .stderr(format!("rezzer: {}\n", rezzer_pipeline::NO_FETCH_TEXT));
    }
    // Leading white space is trimmed as MCP does, and the address is refused before a
    // password is read.
    let address = format!("  https://127.0.0.1:{port}/page.html");
    env.cmd()
        .args(["read", &address])
        .assert()
        .code(1)
        .stderr(format!("rezzer: {}\n", rezzer_pipeline::NO_FETCH_TEXT));
    env.cmd()
        .args(["read", "--password-stdin", &address])
        .assert()
        .code(1)
        .stderr(format!("rezzer: {}\n", rezzer_pipeline::NO_FETCH_TEXT));
    let err = listener.accept().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(env.cache_entries(), 0);
}

#[test]
fn broken_csv_exits_2() {
    let env = Env::new();
    let csv = env.file("broken.csv", broken_csv().as_bytes());
    env.cmd()
        .arg("read")
        .arg(&csv)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("completeness: partial"));
}

#[test]
fn unknown_format_exits_2_and_says_so() {
    let env = Env::new();
    let bytes: Vec<u8> = (0..512u32).map(|i| (i * 7 % 256) as u8).collect();
    let blob = env.file("blob.bin", &bytes);
    env.cmd()
        .arg("read")
        .arg(&blob)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("Rezzer doesn't know this format."));
}

#[test]
fn json_output_is_model() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    let out = env
        .cmd()
        .arg("read")
        .arg(&md)
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success());
    let doc: Document = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc.model_version, 1);
    assert_eq!(doc.source.name, "notes.md");
}

#[test]
fn page_prints_one_page_and_the_count() {
    let env = Env::new();
    let mut text = String::new();
    for i in 0..30 {
        text.push_str(&format!("## Section {i}\n\n"));
        text.push_str(&"Words in a paragraph that fills the page. ".repeat(20));
        text.push_str("\n\n");
    }
    let md = env.file("long.md", text.as_bytes());
    let config = env.root.path().join("config/rezzer/config.toml");
    let mut cfg = std::fs::read_to_string(&config).unwrap();
    cfg.push_str("\n[limits]\npage_tokens = 500\n");
    std::fs::write(&config, cfg).unwrap();

    let all = env.cmd().arg("read").arg(&md).output().unwrap();
    let first = env
        .cmd()
        .arg("read")
        .arg(&md)
        .args(["--page", "1"])
        .output()
        .unwrap();
    let second = env
        .cmd()
        .arg("read")
        .arg(&md)
        .args(["--page", "2"])
        .output()
        .unwrap();
    assert!(first.status.success());
    let stderr = String::from_utf8(first.stderr).unwrap();
    assert!(stderr.starts_with("page 1 of "), "{stderr}");
    let total: usize = stderr.trim()["page 1 of ".len()..].parse().unwrap();
    assert!(total > 1);
    assert!(first.stdout.starts_with(b"---\n"));
    assert!(!second.stdout.starts_with(b"---\n"));
    assert!(all.stdout.starts_with(&first.stdout));

    env.cmd()
        .arg("read")
        .arg(&md)
        .args(["--page", &(total + 1).to_string()])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(format!("has {total} pages")));
    env.cmd()
        .arg("read")
        .arg(&md)
        .args(["--page", "0"])
        .assert()
        .code(1);
}

#[test]
fn sections_limit_the_output() {
    let env = Env::new();
    let csv = env.file("broken.csv", broken_csv().as_bytes());
    let out = env
        .cmd()
        .arg("read")
        .arg(&csv)
        .args(["--sections", "not_read"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("## Not read"), "{text}");
    assert!(!text.contains("## Overview"), "{text}");
    env.cmd()
        .arg("read")
        .arg(&csv)
        .args(["--sections", "content,bogus"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("bogus"));
}

#[cfg(feature = "fmt-xlsx")]
#[test]
fn no_math_drops_the_math_column() {
    let env = Env::new();
    let book = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office/tunnel_design_calculations.xlsx");
    let logic = |extra: &[&str]| {
        let out = env
            .cmd()
            .arg("read")
            .arg(&book)
            .args(["--sections", "logic"])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8(out.stdout).unwrap()
    };
    let with = logic(&[]);
    assert!(with.contains("| Value | Math |"), "{with}");
    assert!(with.contains("$`"), "{with}");
    // The second run renders the cached model: math is no part of the cache key.
    let without = logic(&["--no-math"]);
    assert_eq!(env.cache_entries(), 1);
    assert!(without.contains("### Structural_Lining"), "{without}");
    assert!(!without.contains("Math"), "{without}");
    assert!(!without.contains("$`"), "{without}");
}

#[test]
fn output_dir_writes_markdown_and_json() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    let dir = env.root.path().join("out/nested");
    env.cmd()
        .arg("read")
        .arg(&md)
        .arg("-o")
        .arg(&dir)
        .arg("--json")
        .assert()
        .code(0)
        .stdout("");
    // Named after the whole file name, so notes.md and notes.csv never overwrite each other.
    let written = std::fs::read_to_string(dir.join("notes.md.md")).unwrap();
    assert!(written.starts_with("---\ntype: source\n"));
    let json = std::fs::read(dir.join("notes.md.json")).unwrap();
    serde_json::from_slice::<Document>(&json).unwrap();

    let csv = env.file("notes.csv", b"a,b\n1,2\n3,4\n");
    env.cmd()
        .arg("read")
        .arg(&csv)
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0);
    assert!(dir.join("notes.csv.md").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("notes.md.md")).unwrap(),
        written
    );
}

/// Markdown far over 10,000 tokens, in chapters.
fn long_markdown() -> String {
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

#[test]
fn part_size_flag_needs_output_dir() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    env.cmd()
        .arg("read")
        .arg(&md)
        .args(["--part-size", "5000"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--output-dir"));
}

#[test]
fn part_size_below_minimum_fails() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    let dir = env.root.path().join("out");
    for bad in ["100", "2499", "-1", "many"] {
        let out = env
            .cmd()
            .arg("read")
            .arg(&md)
            .arg("-o")
            .arg(&dir)
            .arg(format!("--part-size={bad}"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{bad}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("--part-size"), "{bad}: {stderr}");
    }
    env.cmd()
        .arg("read")
        .arg(&md)
        .arg("-o")
        .arg(&dir)
        .args(["--part-size", "100"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "part_size must be 0 or at least 2500",
        ));
    assert!(!dir.exists());
}

#[test]
fn output_dir_writes_main_and_parts() {
    let env = Env::new();
    let book = env.file("book.markdown", long_markdown().as_bytes());
    let dir = env.root.path().join("out");
    env.cmd()
        .arg("read")
        .arg(&book)
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0)
        .stdout("");
    let main = std::fs::read_to_string(dir.join("book.markdown.md")).unwrap();
    assert!(main.starts_with("---\ntype: source\n"), "{main}");
    let parts: Vec<String> = std::fs::read_dir(dir.join("book.markdown.parts"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(parts.len() >= 3, "{parts:?}");
    for part in &parts {
        assert!(
            main.contains(&format!("](book.markdown.parts/{part})")),
            "{part}"
        );
    }
    // A larger part size, then 0: one file, and the parts folder is gone.
    for (size, many) in [("50000", false), ("0", false), ("2500", true)] {
        env.cmd()
            .arg("read")
            .arg(&book)
            .arg("-o")
            .arg(&dir)
            .args(["--part-size", size])
            .assert()
            .code(0);
        assert_eq!(dir.join("book.markdown.parts").exists(), many, "{size}");
    }
}

#[test]
fn output_dir_can_be_the_source_folder() {
    // The parts and pictures folders never take the source's own name.
    let env = Env::new();
    let book = env.file("book.markdown", long_markdown().as_bytes());
    for _ in 0..2 {
        env.cmd()
            .arg("read")
            .arg(&book)
            .arg("-o")
            .arg(env.root.path())
            .assert()
            .code(0)
            .stdout("");
    }
    assert_eq!(std::fs::read_to_string(&book).unwrap(), long_markdown());
    assert!(env.root.path().join("book.markdown.md").is_file());
    assert!(env.root.path().join("book.markdown.parts").is_dir());
}

#[test]
fn resource_is_the_canonical_absolute_path() {
    let env = Env::new();
    env.file("notes.md", MARKDOWN);
    // Without the Windows verbatim prefix, and quoted as the frontmatter quotes it (a
    // backslash doubled).
    let root = rezzer_pipeline::strip_verbatim(std::fs::canonicalize(env.root.path()).unwrap());
    let shown = root.join("notes.md").display().to_string();
    let expected = format!("resource: \"{}\"", shown.replace('\\', "\\\\"));
    env.cmd()
        .args(["read", "./notes.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(expected));
}

#[test]
fn no_cache_leaves_the_cache_empty() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    env.cmd()
        .arg("read")
        .arg(&md)
        .arg("--no-cache")
        .assert()
        .code(0);
    assert_eq!(env.cache_entries(), 0);
}

#[test]
fn bad_config_is_one_line_error() {
    let env = Env::new();
    // Built one name at a time, as Rezzer builds it, so the error shows the same separators.
    let config = env
        .root
        .path()
        .join("config")
        .join("rezzer")
        .join("config.toml");
    std::fs::write(&config, "colour = \"red\"\n").unwrap();
    let md = env.file("notes.md", MARKDOWN);
    env.cmd()
        .arg("read")
        .arg(&md)
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("rezzer: "))
        .stderr(predicate::str::contains("colour"))
        .stderr(predicate::str::contains(config.to_str().unwrap()))
        .stderr(predicate::function(|s: &str| s.lines().count() == 1));
}

#[test]
fn inspect_shows_format_and_sha() {
    let env = Env::new();
    let csv = env.file("t.csv", b"a,b\n1,2\n3,4\n");
    env.cmd()
        .arg("inspect")
        .arg(&csv)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: csv"))
        .stdout(predicate::str::contains("confidence: "))
        .stdout(predicate::str::contains("evidence: "))
        .stdout(predicate::str::contains("size: 12 bytes"))
        .stdout(predicate::str::contains(
            "sha256: b9485148546419a0f6a85e8d708c923557c15d7f3c7d078ef1fa7f7c0f57d5a5",
        ))
        .stdout(predicate::str::contains("reader: csv"));
    env.cmd()
        .args(["inspect", "nope.bin"])
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("rezzer: file not found: "));
    std::fs::create_dir_all(env.root.path().join("sub")).unwrap();
    env.cmd()
        .args(["inspect", "sub"])
        .assert()
        .code(1)
        .stderr(predicate::str::starts_with("rezzer: not a regular file: "));
}

#[test]
fn formats_lists_text_markdown_csv() {
    let env = Env::new();
    let out = env.cmd().arg("formats").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let rows: Vec<Vec<&str>> = text
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(rows[0], ["format", "reader", "version"]);
    let version = env!("CARGO_PKG_VERSION");
    for (format, reader) in [
        ("text", "text"),
        ("markdown", "markdown"),
        ("csv", "csv"),
        ("tsv", "csv"),
    ] {
        assert!(
            rows.iter().any(|r| r[..] == [format, reader, version]),
            "{format}: {text}"
        );
    }
}

/// `rezzer skill` prints the skill the MCP server serves, byte for byte, without the config: a
/// broken config file does not stop it.
#[test]
fn rezzer_skill_prints_the_skill() {
    let env = Env::new();
    env.cmd()
        .arg("skill")
        .assert()
        .code(0)
        .stdout(predicate::eq(rezzer_mcp::skill::SKILL_MD))
        .stderr(predicate::str::is_empty());
    let config = env.root.path().join("config/rezzer/config.toml");
    std::fs::write(&config, "colour = \"red\"\n").unwrap();
    env.cmd()
        .arg("skill")
        .assert()
        .code(0)
        .stdout(predicate::eq(rezzer_mcp::skill::SKILL_MD));
}

/// Every command (`rezzer ...`) the skill names runs, and every flag (`--...` or `-o`) it names
/// is in the help of `rezzer read`.
#[test]
fn the_skill_names_only_commands_and_flags_that_exist() {
    let env = Env::new();
    let out = env.cmd().args(["read", "--help"]).output().expect("help");
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout).to_string();
    let spans: Vec<&str> = rezzer_mcp::skill::SKILL_MD
        .split('`')
        .skip(1)
        .step_by(2)
        .collect();
    let mut checked = 0;
    for span in spans {
        if let Some(command) = span.strip_prefix("rezzer ") {
            let mut args: Vec<&str> = command.split_whitespace().collect();
            args.push("--help");
            env.cmd().args(&args).assert().code(0);
            checked += 1;
        } else if span.starts_with('-') {
            let flag = span.split('=').next().unwrap();
            let listed = help
                .split_whitespace()
                .any(|w| w.trim_end_matches(',') == flag || w.starts_with(&format!("{flag}[")));
            assert!(listed, "{flag} is not a flag of rezzer read");
            checked += 1;
        }
    }
    assert!(checked > 0, "the skill names commands");
    // The two lines of `rezzer model status` the skill quotes.
    let skill = rezzer_mcp::skill::SKILL_MD;
    let out = env
        .cmd()
        .args(["model", "status"])
        .output()
        .expect("status");
    let status = String::from_utf8_lossy(&out.stdout).to_string();
    for (line, quoted) in [
        ("Vision model: ", "\"Vision model: installed and verified\""),
        ("This build has vision: ", "\"This build has vision: yes\""),
    ] {
        assert!(status.contains(line), "{status}");
        assert!(skill.contains(quoted), "the skill quotes {quoted}");
    }
}

#[test]
fn version_and_help_exit_0() {
    let env = Env::new();
    let expected = format!(
        "rezzer {}\nCopyright (C) 2026 Jordi Böhme - MPL-2.0\nhttps://github.com/jordiboehme/rezzer\n",
        env!("CARGO_PKG_VERSION")
    );
    for flag in ["--version", "-V"] {
        env.cmd()
            .arg(flag)
            .assert()
            .code(0)
            .stdout(predicate::eq(expected.clone()));
    }
    env.cmd().arg("--help").assert().code(0);
}

/// `rezzer read --help` names `--part-size` and says where the parts of a large document go.
/// clap wraps by terminal width, so both sides are compared with their whitespace joined.
#[test]
fn help_mentions_part_size() {
    let env = Env::new();
    let out = env.cmd().args(["read", "--help"]).output().expect("help");
    assert!(out.status.success());
    let join = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let help = join(&String::from_utf8_lossy(&out.stdout));
    assert!(help.contains("--part-size"), "{help}");
    let sentence = join(
        "A document over the part size is written as <file name>.md plus parts in a folder
         next to it, <file name>.parts.",
    );
    assert!(help.contains(&sentence), "{help}");
}

/// `rezzer read --help` names `--notes` with its levels, its default and why it helps.
#[test]
fn help_describes_the_notes_option() {
    let env = Env::new();
    let out = env.cmd().args(["read", "--help"]).output().expect("help");
    assert!(out.status.success());
    let join = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let help = join(&String::from_utf8_lossy(&out.stdout));
    assert!(help.contains("--notes <full|brief|none>"), "{help}");
    for sentence in [
        "Notes cost tokens, and many only say how something was read.",
        "Default from the config file, else brief.",
        "Where it leaves out rows of \"Not read\", one line there says how many.",
        "none shows no notes and says so in one line where it leaves something out.",
        "It changes only the Markdown: --json prints the full model",
    ] {
        assert!(help.contains(sentence), "{sentence}: {help}");
    }
}

#[test]
fn notes_flag_sets_the_level() {
    let env = Env::new();
    let book = env.file("book.xlsx", &corpus("DataValidations-49244.xlsx"));
    let read = |level: &str| {
        let out = env
            .cmd()
            .args(["read", "--notes", level])
            .arg(&book)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        stdout_of(&out)
    };
    assert!(read("full").contains("found by rules: empty-row gaps"));
    let brief = read("BRIEF");
    assert!(!brief.contains("empty-row gaps"), "{brief}");
    assert!(brief.contains("`--notes full` shows them."), "{brief}");
    env.cmd()
        .args(["read", "--notes", "some"])
        .arg(&book)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("full, brief or none"));
}

#[test]
fn usage_errors_exit_1_not_2() {
    let env = Env::new();
    env.cmd().arg("frobnicate").assert().code(1);
    env.cmd().arg("read").assert().code(1);
}

#[test]
fn mcp_serves_on_stdio_and_writes_only_the_protocol() {
    let env = Env::new();
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n",
    );
    let output = env.cmd().arg("mcp").write_stdin(input).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let replies: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("every stdout line is JSON-RPC"))
        .collect();
    assert_eq!(replies.len(), 2, "{stdout}");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "rezzer");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 7, "{stdout}");
}

#[test]
fn mcp_ends_cleanly_when_stdin_closes_before_a_session() {
    let env = Env::new();
    env.cmd()
        .arg("mcp")
        .write_stdin("")
        .assert()
        .code(0)
        .stdout("");
}

fn corpus(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/office")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn rezzer_formats_lists_sheet_reader() {
    let env = Env::new();
    let out = env.cmd().arg("formats").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let rows: Vec<Vec<&str>> = text
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    let version = env!("CARGO_PKG_VERSION");
    for format in ["xlsx", "xlsm", "xlsb", "ods"] {
        assert!(
            rows.iter().any(|r| r[..] == [format, "sheet", version]),
            "{format}: {text}"
        );
    }
}

#[test]
fn xlsx_end_to_end_exit_0() {
    let env = Env::new();
    let book = env.file("book.xlsx", &corpus("one-variable.xlsx"));
    env.cmd()
        .arg("read")
        .arg(&book)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: xlsx"))
        .stdout(predicate::str::contains("## Logic"));
}

#[test]
fn ods_end_to_end_exit_0() {
    let env = Env::new();
    let book = env.file("book.ods", &corpus("formula-across-sheets.ods"));
    env.cmd()
        .arg("read")
        .arg(&book)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: ods"))
        .stdout(predicate::str::contains("## Logic"));
}

#[test]
fn xlsm_end_to_end_exit_0() {
    let env = Env::new();
    let book = env.file("macros.xlsx", &corpus("testNames.xlsm"));
    env.cmd()
        .arg("read")
        .arg(&book)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: xlsm").and(predicate::str::contains("## Logic")));
}

#[test]
fn xlsx_named_csv_still_reads_as_xlsx() {
    let env = Env::new();
    let book = env.file("data.csv", &corpus("one-variable.xlsx"));
    env.cmd()
        .arg("read")
        .arg(&book)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: xlsx"))
        .stdout(predicate::str::contains("## Logic"));
}

#[test]
fn password_stdin_sets_password() {
    let env = Env::new();
    let md = env.file("notes.md", MARKDOWN);
    // A run with a password is never cached, which shows the password reached the request.
    env.cmd()
        .arg("read")
        .arg(&md)
        .arg("--password-stdin")
        .write_stdin("secret\r\nignored\n")
        .assert()
        .code(0);
    assert_eq!(env.cache_entries(), 0);
    env.cmd().arg("read").arg(&md).assert().code(0);
    assert_eq!(env.cache_entries(), 1);
}

#[test]
fn password_stdin_with_dash_is_error() {
    let env = Env::new();
    env.cmd()
        .args(["read", "-", "--password-stdin"])
        .write_stdin("secret\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "--password-stdin needs a file path",
        ));
}

#[cfg(feature = "fmt-pdf")]
fn pdf_corpus(name: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/pdf")
        .join(name)
}

/// The user password of `pdf/qpdf-user-password.pdf` (see the corpus MANIFEST).
#[cfg(feature = "fmt-pdf")]
const PDF_PASSWORD: &str = "view";

/// The text without the paths of the checkout and of the test's own folder, and without the
/// word "overview", in lower case: the password `view` must not be in what is left. A path
/// may hold the password by chance (a folder named "review"); what Rezzer writes must not.
#[cfg(feature = "fmt-pdf")]
fn scrubbed(text: &str, env: &Env) -> String {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths: Vec<std::path::PathBuf> = vec![
        manifest.clone(),
        manifest.join("../.."),
        env.root.path().to_path_buf(),
    ];
    let canonical: Vec<std::path::PathBuf> = paths
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .flat_map(|p| [p.clone(), rezzer_pipeline::strip_verbatim(p)])
        .collect();
    paths.extend(canonical);
    // Each path also as a quoted value shows it, with a backslash doubled (Windows).
    let mut paths: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .flat_map(|p| [p.replace('\\', "\\\\"), p])
        .collect();
    // The longest first, so a path inside another goes as a whole.
    paths.sort_by_key(|p| std::cmp::Reverse(p.len()));
    let mut text = text.to_string();
    for p in paths {
        text = text.replace(&p, "<path>");
    }
    text.to_lowercase().replace("overview", "")
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn rezzer_formats_lists_pdf_reader() {
    let env = Env::new();
    let out = env.cmd().arg("formats").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        text.lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .any(|r| r[..] == ["pdf", "pdf", version]),
        "{text}"
    );
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn pdf_end_to_end_exit_0() {
    let env = Env::new();
    // Named .txt: the format is found by content.
    let file = env.file(
        "form.txt",
        &std::fs::read(pdf_corpus("pdfjs-text-field-calc.pdf")).unwrap(),
    );
    env.cmd()
        .arg("read")
        .arg(&file)
        .assert()
        .code(0)
        .stdout(predicate::str::contains("format: pdf"))
        .stdout(predicate::str::contains("completeness: complete"))
        .stdout(predicate::str::contains("### Form"));
    assert_eq!(env.cache_entries(), 1);
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn pdf_with_user_password_exits_1_without_password() {
    let env = Env::new();
    env.cmd()
        .arg("read")
        .arg(pdf_corpus("qpdf-user-password.pdf"))
        .assert()
        .code(1)
        .stdout(predicate::str::contains("completeness: failed"))
        .stdout(predicate::str::contains(
            "This PDF is protected with a password and is not read.",
        ));
    // A wrong password says so and fails too.
    env.cmd()
        .arg("read")
        .arg(pdf_corpus("qpdf-user-password.pdf"))
        .arg("--password-stdin")
        .write_stdin("wrong\n")
        .assert()
        .code(1)
        .stdout(predicate::str::contains(
            "The given password does not open this PDF.",
        ));
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn password_stdin_reads_protected_pdf() {
    let env = Env::new();
    env.cmd()
        .arg("read")
        .arg(pdf_corpus("qpdf-user-password.pdf"))
        .arg("--password-stdin")
        .write_stdin(format!("{PDF_PASSWORD}\n"))
        .assert()
        .code(0)
        .stdout(predicate::str::contains("completeness: complete"))
        .stdout(predicate::str::contains("encrypted: true"))
        .stdout(predicate::str::contains("pages: 30"));
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn password_never_in_output_or_cache() {
    let env = Env::new();
    let file = pdf_corpus("qpdf-user-password.pdf");
    let dir = env.root.path().join("out");
    let mut seen = Vec::new();
    for extra in [
        &[][..],
        &["--json"][..],
        &["-o", dir.to_str().unwrap(), "--json"][..],
    ] {
        let out = env
            .cmd()
            .arg("read")
            .arg(&file)
            .arg("--password-stdin")
            .args(extra)
            .write_stdin(format!("{PDF_PASSWORD}\n"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{extra:?}");
        seen.push(String::from_utf8(out.stdout).unwrap());
        seen.push(String::from_utf8(out.stderr).unwrap());
    }
    // The JSON on stdout is the model; it is complete and holds no password.
    let doc: Document = serde_json::from_str(&seen[2]).unwrap();
    assert!(!doc.body.is_empty());
    for entry in std::fs::read_dir(&dir).unwrap() {
        seen.push(std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    for text in &seen {
        assert!(!scrubbed(text, &env).contains(PDF_PASSWORD), "{text}");
    }
    // A read with a password is never cached.
    assert_eq!(env.cache_entries(), 0);
}

#[cfg(feature = "fmt-pdf")]
#[test]
fn o_bundle_holds_page_png() {
    let env = Env::new();
    let dir = env.root.path().join("out");
    env.cmd()
        .arg("read")
        .arg(pdf_corpus("scan-truman-letter-nara.pdf"))
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0)
        .stdout("");
    let md = std::fs::read_to_string(dir.join("scan-truman-letter-nara.pdf.md")).unwrap();
    assert!(
        md.contains("scan-truman-letter-nara.pdf.assets/page-1.png"),
        "{md}"
    );
    let png = std::fs::read(dir.join("scan-truman-letter-nara.pdf.assets/page-1.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    // Reads that extract assets bypass the cache.
    assert_eq!(env.cache_entries(), 0);
}

/// With every log level on, the password shows up neither on stderr nor in the MCP
/// replies, for the CLI and for the MCP `rez` tool.
#[cfg(feature = "fmt-pdf")]
#[test]
fn password_never_in_logs() {
    let env = Env::new();
    let file = pdf_corpus("qpdf-user-password.pdf");
    let out = env
        .cmd()
        .env("RUST_LOG", "trace")
        .env("RUST_BACKTRACE", "1")
        .arg("read")
        .arg(&file)
        .arg("--password-stdin")
        .write_stdin(format!("{PDF_PASSWORD}\n"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!scrubbed(&stderr, &env).contains(PDF_PASSWORD), "{stderr}");
    // Rezzer logs nothing today, even with RUST_LOG=trace. Empty stderr guards a logger added
    // later: it must not start to write the password, or anything else, here.
    assert_eq!(stderr, "", "a read writes nothing to stderr");

    let call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "rez",
            "arguments": { "path": file.to_str().unwrap(), "password": PDF_PASSWORD }
        }
    });
    let input = format!(
        "{}\n{}\n{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        call
    );
    let out = env
        .cmd()
        .env("RUST_LOG", "trace")
        .arg("mcp")
        .write_stdin(input)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stdout.contains("encrypted: true"), "{stdout}");
    for text in [&stdout, &stderr] {
        assert!(!scrubbed(text, &env).contains(PDF_PASSWORD), "{text}");
    }
    // The same guard for the server: it logs nothing to stderr.
    assert_eq!(stderr, "", "the server writes nothing to stderr");
    assert_eq!(env.cache_entries(), 0);
}

// ---------------------------------------------------------------------------------------
// The table style and sheet selection

fn stdout_of(out: &std::process::Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn sheet_selection_by_name_and_position() {
    let env = Env::new();
    let book = env.file("book.ods", &corpus("formula-across-sheets.ods"));
    let out = env
        .cmd()
        .args(["read", "--sheet", "Data", "--sheet", "#1"])
        .arg(&book)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let md = stdout_of(&out);
    assert!(md.contains("\n## indiceOrga\n"), "{md}");
    assert!(md.contains("\n## Data\n"), "{md}");
    assert!(!md.contains("\n## Calculation\n"), "{md}");
    assert!(
        md.contains("sheets_selected: [\"indiceOrga\", \"Data\"]\n"),
        "{md}"
    );
    assert!(md.contains("| Calculation | sheet |"), "{md}");
    assert!(md.contains(", not selected |"), "{md}");
    // The JSON is the full model either way.
    let all = env
        .cmd()
        .args(["read", "--json"])
        .arg(&book)
        .output()
        .unwrap();
    let some = env
        .cmd()
        .args(["read", "--json", "--sheet", "Data"])
        .arg(&book)
        .output()
        .unwrap();
    assert_eq!(some.status.code(), Some(0));
    assert_eq!(stdout_of(&some), stdout_of(&all));
}

#[test]
fn unknown_sheet_lists_names() {
    let env = Env::new();
    let book = env.file("book.ods", &corpus("formula-across-sheets.ods"));
    env.cmd()
        .args(["read", "--sheet", "Nope"])
        .arg(&book)
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            "rezzer: unknown sheet \"Nope\"; the workbook has these sheets: \"indiceOrga\", \"Calculation\", \"Data\"\n",
        );
    let text = env.file("a.md", MARKDOWN);
    env.cmd()
        .args(["read", "--sheet", "#1"])
        .arg(&text)
        .assert()
        .code(1)
        .stderr("rezzer: this file has no sheets to select\n");
}

#[test]
fn table_style_records_flag() {
    let env = Env::new();
    let book = env.file("book.xlsx", &corpus("table-multiple.xlsx"));
    let out = env
        .cmd()
        .args(["read", "--table-style", "records"])
        .arg(&book)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let md = stdout_of(&out);
    assert!(md.contains("\n- Row "), "{md}");
    assert!(md.contains("empty cells are left out of records"), "{md}");
    let table = env
        .cmd()
        .args(["read", "--table-style", "TABLE"])
        .arg(&book)
        .output()
        .unwrap();
    assert_eq!(table.status.code(), Some(0));
    assert!(!stdout_of(&table).contains("\n- Row "));
    env.cmd()
        .args(["read", "--table-style", "rows"])
        .arg(&book)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("table style"));
}

#[test]
fn frontmatter_records_options() {
    let env = Env::new();
    let book = env.file("book.ods", &corpus("formula-across-sheets.ods"));
    let out = env
        .cmd()
        .args(["read", "--table-style", "records", "--sheet", "Calculation"])
        .arg(&book)
        .output()
        .unwrap();
    let md = stdout_of(&out);
    let front = &md[..md[4..].find("\n---\n").unwrap() + 4];
    assert!(
        front.contains(
            "losses: 1\ntable_style: \"records\"\nsheets_selected: [\"Calculation\"]\nauthors: "
        ),
        "{front}"
    );
}

#[test]
fn default_output_has_no_new_keys() {
    let env = Env::new();
    let book = env.file("book.ods", &corpus("formula-across-sheets.ods"));
    for args in [vec!["read"], vec!["read", "--table-style", "table"]] {
        let out = env.cmd().args(&args).arg(&book).output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        let md = stdout_of(&out);
        assert!(!md.contains("table_style"), "{args:?}: {md}");
        assert!(!md.contains("sheets_selected"), "{args:?}: {md}");
        assert!(!md.contains("not selected"), "{args:?}: {md}");
    }
}

#[test]
fn derez_is_hidden() {
    let env = Env::new();
    for args in [vec!["--help"], vec!["help"]] {
        let out = env.cmd().args(&args).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        let text = stdout_of(&out);
        assert!(!text.contains("derez"), "{args:?}: {text}");
    }
    let help_dere = env.cmd().args(["help", "dere"]).output().unwrap();
    assert_eq!(help_dere.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&help_dere.stdout).contains("derez"));
    assert!(!String::from_utf8_lossy(&help_dere.stderr).contains("derez"));
    let dere = env.cmd().arg("dere").output().unwrap();
    assert_eq!(dere.status.code(), Some(1));
    let dere_err = String::from_utf8(dere.stderr).unwrap();
    assert!(!dere_err.contains("derez"), "{dere_err}");
    // `dere` is close to the visible `overview`, so clap rightly tips that. The control
    // `overveiw` gets the same tip natively from clap (it is not close to `derez`).
    assert!(dere_err.contains("tip:"), "{dere_err}");
    assert!(dere_err.contains("'overview'"), "{dere_err}");
    let control = env.cmd().arg("overveiw").output().unwrap();
    assert_eq!(control.status.code(), Some(1));
    let control_err = String::from_utf8(control.stderr).unwrap();
    assert!(control_err.contains("'overview'"), "{control_err}");
    assert_eq!(dere_err.replace("dere", "overveiw"), control_err);
    // `deres` is close to `derez` only: no tip at all, as for a word near nothing.
    let deres = env.cmd().arg("deres").output().unwrap();
    assert_eq!(deres.status.code(), Some(1));
    let deres_err = String::from_utf8(deres.stderr).unwrap();
    assert!(!deres_err.contains("tip:"), "{deres_err}");
    let zzzzz = env.cmd().arg("zzzzz").output().unwrap();
    let zzzzz_err = String::from_utf8(zzzzz.stderr).unwrap();
    assert!(!zzzzz_err.contains("tip:"), "{zzzzz_err}");
    assert_eq!(deres_err.replace("deres", "zzzzz"), zzzzz_err);
    // Without the stripping clap suggests `derez` with `read` for `eread` and with `rez` for
    // `reez`; the other suggestion stays.
    for (input, other) in [("eread", "'read'"), ("reez", "'rez'")] {
        let out = env.cmd().arg(input).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains(other), "{input}: {err}");
        assert!(!err.contains("derez"), "{input}: {err}");
    }
}

#[test]
fn derez_needs_a_terminal() {
    let env = Env::new();
    let notes = env.file("notes.txt", b"Some invented notes.\n");
    let runs: [Vec<std::ffi::OsString>; 3] = [
        vec!["derez".into()],
        vec!["derez".into(), notes.into()],
        vec!["derez".into(), "missing.pdf".into()],
    ];
    for args in runs {
        env.cmd()
            .args(&args)
            .assert()
            .code(1)
            .stdout("")
            .stderr("rezzer: derez needs a terminal\n");
    }
}

#[test]
fn derez_checks_the_terminal_before_the_config() {
    let env = Env::new();
    let config = env.root.path().join("config/rezzer/config.toml");
    std::fs::write(&config, "colour = \"red\"\n").unwrap();
    for args in [vec!["derez"], vec!["derez", "missing.pdf"]] {
        env.cmd()
            .args(&args)
            .assert()
            .code(1)
            .stdout("")
            .stderr("rezzer: derez needs a terminal\n");
    }
    // Stdin is refused before the terminal is checked, and before the config too.
    env.cmd()
        .args(["derez", "-"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("rezzer: derez needs a file path, not stdin\n");
}

#[test]
fn derez_refuses_stdin() {
    let env = Env::new();
    env.cmd()
        .args(["derez", "-"])
        .assert()
        .code(1)
        .stdout("")
        .stderr("rezzer: derez needs a file path, not stdin\n");
}

#[test]
fn mhtml_is_named_and_read() {
    let env = Env::new();
    let page = env.file(
        "page.mhtml",
        b"From: <Saved by Blink>\n\
Snapshot-Content-Location: https://example.org/notes/\n\
Subject: Field notes\n\
Date: Tue, 28 Oct 2026 09:12:44 +0100\n\
MIME-Version: 1.0\n\
Content-Type: multipart/related;\n\
\ttype=\"text/html\";\n\
\tboundary=\"----MultipartBoundary--Xq3Lk9----\"\n\
\n\
------MultipartBoundary--Xq3Lk9----\n\
Content-Type: text/html\n\
\n\
<html><body><h1>Field notes</h1></body></html>\n\
------MultipartBoundary--Xq3Lk9------\n",
    );
    env.cmd()
        .arg("read")
        .arg(&page)
        .assert()
        .success()
        .stdout(predicate::str::contains("format: mhtml\n"))
        .stdout(predicate::str::contains("description: \"MHTML,"))
        .stdout(predicate::str::contains("# Field notes"))
        .stdout(predicate::str::contains("Rezzer can't read this format yet.").not())
        .stdout(predicate::str::contains("format: eml").not())
        .stdout(predicate::str::contains("\"eml\"").not());
}

/// CRC-32 (IEEE), bit by bit: enough for the few bytes of a hand-built archive.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A stored archive written by hand, so each entry can carry an extra field the zip
/// writer would not make: `(name, data, extra field id, extra field data)`. The extra field
/// is in the local header and in the central directory.
fn hand_built(entries: &[(&str, &[u8], u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, id, field) in entries {
        let offset = u32::try_from(out.len()).unwrap();
        let mut extra = Vec::new();
        extra.extend_from_slice(&id.to_le_bytes());
        extra.extend_from_slice(&u16::try_from(field.len()).unwrap().to_le_bytes());
        extra.extend_from_slice(field);
        let crc = crc32(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        let extra_len = u16::try_from(extra.len()).unwrap();
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u32.to_le_bytes()); // time and date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&extra_len.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&extra);
        out.extend_from_slice(data);
        // Central directory header.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&extra_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
        central.extend_from_slice(&extra);
    }
    let start = u32::try_from(out.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&u32::try_from(central.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn a_short_alignment_field_is_a_named_loss() {
    // A real workbook, written again by hand with an alignment extra field (0xa11e) of
    // 1 byte on its workbook part. The field always holds 2 bytes, so the package is
    // damaged: the output says so and names the reason, and the run exits 1.
    use std::io::Read;
    let book = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/office/Formatting.xlsx"),
    )
    .unwrap();
    let mut source = zip::ZipArchive::new(std::io::Cursor::new(book)).unwrap();
    let mut parts = Vec::new();
    for i in 0..source.len() {
        let mut entry = source.by_index(i).unwrap();
        let name = entry.name().unwrap().to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        parts.push((name, data));
    }
    let entries: Vec<(&str, &[u8], u16, &[u8])> = parts
        .iter()
        .map(|(name, data)| {
            let field: &[u8] = if name == "xl/workbook.xml" {
                &[4]
            } else {
                &[4, 0]
            };
            (name.as_str(), data.as_slice(), 0xa11e, field)
        })
        .collect();
    let bytes = hand_built(&entries);

    let env = Env::new();
    let file = env.file("aligned.xlsx", &bytes);
    env.cmd()
        .arg("read")
        .arg(&file)
        .assert()
        .code(1)
        .stdout(predicate::str::contains("format: xlsx\n"))
        .stdout(predicate::str::contains("completeness: failed\n"))
        .stdout(predicate::str::contains(
            "| document | the whole file: the package could not be opened: damaged ZIP archive: Alignment extra field too short | damaged | error |",
        ));
}

/// Standard base64, for the mail test below.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out.as_bytes()
        .chunks(76)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// The shape of CPython's `msg_07.txt`: a text part and `dingusfish.gif`, written with
/// example.com names.
fn msg_07() -> Vec<u8> {
    let mut gif = b"GIF89a".to_vec();
    gif.extend((0..3506u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
    let head = "MIME-Version: 1.0\r\n\
        From: Barry <barry@example.com>\r\n\
        To: Dingus Lovers <cravindogs@example.com>\r\n\
        Subject: Here is your dingus fish\r\n\
        Date: Fri, 20 Apr 2001 19:35:02 -0400\r\n\
        Message-ID: <msg07@example.com>\r\n\
        Content-Type: multipart/mixed; boundary=\"BOUNDARY\"\r\n\r\n\
        --BOUNDARY\r\n\
        Content-Type: text/plain; charset=\"us-ascii\"\r\n\
        Content-Transfer-Encoding: 7bit\r\n\r\n\
        Hi there,\r\n\r\nThis is the dingus fish.\r\n\r\n\
        --BOUNDARY\r\n\
        Content-Type: image/gif; name=\"dingusfish.gif\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        content-disposition: attachment; filename=\"dingusfish.gif\"\r\n\r\n";
    format!("{head}{}\r\n--BOUNDARY--\r\n", base64(&gif)).into_bytes()
}

#[cfg(feature = "fmt-mail")]
#[test]
fn rezzer_read_eml_prints_a_mail() {
    let env = Env::new();
    let eml = env.file("dingus.eml", &msg_07());
    let out = env.cmd().arg("read").arg(&eml).output().unwrap();
    let text = stdout_of(&out);
    assert!(out.status.success(), "{text}");
    let front = text
        .strip_prefix("---\n")
        .and_then(|t| t.split("\n---\n").next())
        .expect("frontmatter");
    assert!(front.lines().any(|l| l.starts_with("mail_key:")), "{front}");
    let tags = front
        .lines()
        .find(|l| l.starts_with("tags:"))
        .expect("tags line");
    let tags: Vec<&str> = tags
        .trim_start_matches("tags:")
        .trim()
        .trim_matches(['[', ']'])
        .split(',')
        .map(|t| t.trim().trim_matches('"'))
        .collect();
    assert!(tags.contains(&"mail") && tags.contains(&"eml"), "{front}");
    // The parts table names the attachment in its row for part 2.
    assert!(
        text.lines()
            .any(|l| l.starts_with("| 2 ") && l.contains("dingusfish.gif")),
        "{text}"
    );
}

/// Two 4 by 4 PNG pictures, red and blue: big enough not to be spacers.
const PNG_A: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGP4z8AARwzEcQCukw/x0F8jngAAAABJRU5ErkJggg==";
const PNG_B: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGNgYPiPhIjiAACOsw/xs6MvMwAAAABJRU5ErkJggg==";

/// The names in a folder, sorted.
fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[cfg(feature = "fmt-html")]
#[test]
fn a_second_html_read_removes_the_pictures_the_page_no_longer_has() {
    let env = Env::new();
    let dir = env.root.path().join("out");
    let page = |pics: &[&str]| {
        let imgs: String = pics
            .iter()
            .map(|p| format!("<p><img alt=\"x\" src=\"data:image/png;base64,{p}\"></p>"))
            .collect();
        format!("<!DOCTYPE html><title>T</title><h1>T</h1>{imgs}")
    };
    let file = env.file("page.html", page(&[PNG_A, PNG_B]).as_bytes());
    env.cmd()
        .arg("read")
        .arg(&file)
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0);
    let assets = dir.join("page.html.assets");
    assert_eq!(names_in(&assets), ["pic1.png", "pic2.png"]);
    // A file of the user's own stays.
    std::fs::write(assets.join("logo.png"), b"mine").unwrap();
    env.file("page.html", page(&[PNG_A]).as_bytes());
    env.cmd()
        .arg("read")
        .arg(&file)
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0);
    assert_eq!(names_in(&assets), ["logo.png", "pic1.png"]);
}

#[cfg(feature = "fmt-html")]
#[test]
fn an_html_svg_picture_is_written_as_svg() {
    let env = Env::new();
    let dir = env.root.path().join("out");
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'>\
               <rect width='40' height='40'/></svg>";
    let file = env.file(
        "page.html",
        format!("<!DOCTYPE html><title>T</title><h1>T</h1><p><img alt=\"logo\" src=\"data:image/svg+xml,{svg}\"></p>")
            .as_bytes(),
    );
    env.cmd()
        .arg("read")
        .arg(&file)
        .arg("-o")
        .arg(&dir)
        .assert()
        .code(0);
    assert_eq!(names_in(&dir.join("page.html.assets")), ["pic1.svg"]);
    let md = std::fs::read_to_string(dir.join("page.html.md")).unwrap();
    // No Crystalline import takes an SVG file: it is named in code, never linked, and a note
    // says so.
    assert!(md.contains("`page.html.assets/pic1.svg`"), "{md}");
    assert!(!md.contains("](page.html.assets/pic1.svg"), "{md}");
    assert!(
        md.contains("an import into Crystalline takes no file of this type"),
        "{md}"
    );
    assert!(
        md.contains("not linked, since an import into Crystalline takes no image/svg+xml file"),
        "{md}"
    );
}

/// An environment whose config file points `[vision] model_dir` at a temp folder.
fn vision_env() -> (Env, PathBuf) {
    let env = Env::new();
    let models = env.root.path().join("models");
    let config = env
        .root
        .path()
        .join("config")
        .join("rezzer")
        .join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(&format!(
        "[vision]\nmodel_dir = {:?}\n",
        models.to_str().unwrap()
    ));
    std::fs::write(&config, text).unwrap();
    (env, models)
}

#[test]
fn model_status_says_not_installed() {
    let (env, models) = vision_env();
    let vision = if cfg!(feature = "vision") {
        "yes"
    } else {
        "no"
    };
    env.cmd()
        .args(["model", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("not installed"))
        .stdout(predicate::str::contains(models.to_str().unwrap()))
        .stdout(predicate::str::contains(format!(
            "This build has vision: {vision}"
        )));
    // No subcommand is status.
    env.cmd()
        .arg("model")
        .assert()
        .success()
        .stdout(predicate::str::contains("not installed"));
}

#[test]
fn model_path_prints_the_folder() {
    let (env, models) = vision_env();
    env.cmd()
        .args(["model", "path"])
        .assert()
        .success()
        .stdout(format!("{}\n", models.display()));
}

#[test]
fn model_remove_without_files_succeeds() {
    let (env, _) = vision_env();
    env.cmd().args(["model", "remove"]).assert().success();
}

#[cfg(not(feature = "vision"))]
#[test]
fn model_verify_in_a_build_without_vision_says_so() {
    let (env, _) = vision_env();
    env.cmd()
        .args(["model", "verify"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "This build of Rezzer has no vision.",
        ));
}

#[cfg(feature = "vision")]
#[test]
fn model_pull_without_a_terminal_and_without_yes_names_yes() {
    let (env, models) = vision_env();
    // A proxy that would see any download: ureq reads these variables. The listener never
    // answers, so a wrong connection fails the check below instead of reaching the internet.
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let out = env
        .cmd()
        .args(["model", "pull"])
        .env("HTTPS_PROXY", &proxy_url)
        .env("https_proxy", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        // An empty pipe: not a terminal, and at its end at once.
        .write_stdin("")
        // Only a guard so a wrong build cannot hang the test run; nothing is timed.
        .timeout(std::time::Duration::from_secs(120))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    for f in pagevision::model::ALL_FILES {
        assert!(stdout.contains(f.local), "{stdout}");
    }
    assert!(stdout.contains("Apache-2.0"), "{stdout}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains(
            "rezzer model pull needs your yes to the licences: run it in a terminal, or pass --yes to accept them."
        ),
        "{stderr}"
    );
    let empty = std::fs::read_dir(&models).map_or(true, |mut d| d.next().is_none());
    assert!(empty, "the model folder is not empty");
    proxy.set_nonblocking(true).unwrap();
    assert_eq!(
        proxy.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "pull made a connection"
    );
}

#[cfg(not(feature = "vision"))]
#[test]
fn model_pull_in_a_build_without_vision_says_so() {
    let (env, models) = vision_env();
    env.cmd()
        .args(["model", "pull", "--yes"])
        // An empty pipe: not a terminal, and at its end at once.
        .write_stdin("")
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "This build of Rezzer has no vision.",
        ));
    assert!(!models.exists());
}

#[test]
fn a_bad_vision_config_is_one_line_error() {
    let (env, _) = vision_env();
    let config = env
        .root
        .path()
        .join("config")
        .join("rezzer")
        .join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("colour = \"red\"\n");
    std::fs::write(&config, text).unwrap();
    env.cmd()
        .args(["model", "path"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("colour"));
}

// --vision. A usage error exits 1 in this CLI (2 always means a partial read).

#[cfg(not(feature = "vision"))]
#[test]
fn vision_in_a_build_without_vision_says_so() {
    let env = Env::new();
    let file = env.file("a.csv", b"a,b\n1,2\n");
    env.cmd()
        .arg("read")
        .arg(&file)
        .arg("--vision")
        .assert()
        .code(1)
        .stdout("")
        .stderr("rezzer: This build of Rezzer has no vision.\n");
}

#[cfg(feature = "vision")]
#[test]
fn vision_without_the_model_says_how_to_install() {
    let env = Env::new();
    let file = env.file("a.csv", b"a,b\n1,2\n");
    env.cmd()
        .arg("read")
        .arg(&file)
        .arg("--vision")
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            "rezzer: The vision model is not installed. Run `rezzer model pull` in a terminal.\n",
        );
}

/// The install is checked before the file is read, as over MCP: a missing model says so even
/// when the file is missing too, and nothing is read or rendered first.
#[cfg(feature = "vision")]
#[test]
fn vision_checks_the_install_before_the_file_is_read() {
    let env = Env::new();
    env.cmd()
        .args(["read", "missing.pdf", "--vision"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            "rezzer: The vision model is not installed. Run `rezzer model pull` in a terminal.\n",
        );
}

#[test]
fn vision_values_parse() {
    // The parse is checked by clap before anything is read, so a missing file shows that
    // the value was accepted: the error is about the install or the file, not about the
    // value.
    let env = Env::new();
    for args in [
        &["--vision"][..],
        &["--vision", "all"],
        &["--vision=needs"],
        &["--vision", "page-3,page-7-pic-2"],
    ] {
        env.cmd()
            .args(["read", "missing.pdf"])
            .args(args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("neither needs").not());
    }
    env.cmd()
        .args(["read", "missing.pdf", "--vision", ""])
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains(
            "neither needs, all nor a list of IDs",
        ));
}

#[test]
fn page_and_vision_are_separate() {
    let env = Env::new();
    env.cmd()
        .args(["read", "missing.pdf", "--page", "2", "--vision", "page-3"])
        .assert()
        .stderr(predicate::str::contains("cannot be used with").not())
        .stderr(predicate::str::contains("unexpected argument").not());
}

#[test]
fn vision_never_swallows_the_path() {
    let env = Env::new();
    let file = env.file("scan.pdf", b"%PDF-1.4\n");
    env.cmd()
        .arg("read")
        .arg("--vision")
        .arg(&file)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("required arguments"))
        .stderr(predicate::str::contains("<PATH>"));
    env.cmd()
        .args(["read", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--vision=needs"));
}
