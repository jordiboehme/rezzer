// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end tests of `rezzer overview`, `rezzer list` and `rezzer read <DIR> <ADDRESS>`.
//! Every command runs with HOME, XDG_CONFIG_HOME and the cache dir inside a temp dir.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use rezzer_collection::{ConvertOptions, ConvertSource, ProgressCell, TestHooks, convert};
use rezzer_model::Registry;
use rezzer_pipeline::{Config, Pipeline, Request};
use rezzer_render::LABEL_NOT_FINISHED;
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

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn cmd(&self) -> Command {
        let mut cmd = cargo_bin_cmd!("rezzer");
        cmd.env("HOME", self.root.path().join("home"))
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("REZZER_GENERATED_AT", AT)
            .current_dir(self.root.path());
        cmd
    }

    /// A source folder `src` with a.txt, sub/b.txt and sub/c.txt.
    fn source(&self) -> PathBuf {
        let src = self.path("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), "Alpha text.\n").unwrap();
        std::fs::write(src.join("sub/b.txt"), "Bravo text.\n").unwrap();
        std::fs::write(src.join("sub/c.txt"), "Charlie text.\n").unwrap();
        src
    }

    /// Converts `src` into `out` in process. `stop_at` stops the run at that read.
    fn convert(&self, stop_at: Option<u64>) {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        let config = Config {
            cache: false,
            ..Config::default()
        };
        let pipeline = Pipeline::new(config, registry);
        let request = Request {
            generated_at: Some(AT.to_string()),
            ..Request::default()
        };
        let cancel = request.cancel.clone();
        let seen = std::sync::atomic::AtomicU64::new(0);
        let hooks = TestHooks {
            before_read: stop_at.map(|n| {
                Arc::new(move |_: &str| {
                    if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == n {
                        cancel.cancel();
                    }
                }) as Arc<dyn Fn(&str) + Send + Sync>
            }),
            ..TestHooks::default()
        };
        let options = ConvertOptions {
            source: ConvertSource::Path(self.path("src")),
            output: self.path("out"),
            request,
            workers: 1,
            include_hidden: false,
            progress: Arc::new(ProgressCell::new()),
            hooks,
        };
        convert(&pipeline, &options).unwrap();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn run(env: &Env, args: &[&str]) -> (Option<i32>, String, String) {
    let out = env.cmd().args(args).output().unwrap();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn list_then_read_walks_a_converted_folder() {
    let env = Env::new();
    env.source();
    env.convert(None);
    let (code, out, err) = run(&env, &["list", "out", "src"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("src/a.txt"), "{out}");
    assert!(out.contains("src/sub"), "{out}");
    let (code, out, err) = run(&env, &["list", "out", "src/sub"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("src/sub/b.txt"), "{out}");
    let (code, out, err) = run(&env, &["read", "out", "src/a.txt"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("Alpha text."), "{out}");
    let (code, out, err) = run(&env, &["overview", "out", "src"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("a.txt"), "{out}");
    let (code, out, err) = run(&env, &["overview", "out"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("src"), "{out}");
}

#[test]
fn read_with_one_argument_still_reads_a_file() {
    let env = Env::new();
    let file = env.path("a.txt");
    std::fs::write(&file, "Alpha text.\n").unwrap();
    let (code, out, err) = run(&env, &["read", "a.txt"]);
    assert_eq!(code, Some(0), "{err}");
    let doc = rezzer_pipeline_read(&env, &file);
    assert_eq!(out, doc);
    assert!(out.contains("Alpha text."), "{out}");
}

/// The Markdown the pipeline gives for a file: what `rezzer read` printed before this task.
fn rezzer_pipeline_read(env: &Env, file: &Path) -> String {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    let pipeline = Pipeline::new(config, registry);
    let request = Request {
        generated_at: Some(AT.to_string()),
        ..Request::default()
    };
    let _ = env;
    pipeline.run_path(file, &request).markdown_pages.concat()
}

#[test]
fn read_of_a_folder_with_one_argument_explains_both_ways() {
    let env = Env::new();
    env.source();
    let (code, out, err) = run(&env, &["read", "src"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "");
    assert_eq!(
        err,
        "rezzer: src is a folder: give an address to read (rezzer list src), or convert it with rezzer convert\n"
    );
}

#[test]
fn page_past_the_end_names_the_page_count() {
    let env = Env::new();
    env.source();
    env.convert(None);
    let (code, out, err) = run(&env, &["list", "out", "src", "--page", "4"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "");
    assert!(err.starts_with("rezzer: "), "{err}");
    assert!(err.contains("has 1 page; page 4 is not there"), "{err}");
    assert!(!err.contains("PageOutOfRange"), "{err}");
}

#[test]
fn page_past_the_end_of_a_multi_page_list_says_page_count() {
    let env = Env::new();
    // 205 files in one folder: a list page holds 100 items, so three pages.
    let many = env.path("src/many");
    std::fs::create_dir_all(&many).unwrap();
    for i in 0..205 {
        std::fs::write(many.join(format!("f{i:03}.txt")), format!("Text {i}.\n")).unwrap();
    }
    env.convert(None);
    let (code, out, err) = run(&env, &["list", "out", "src/many", "--page", "3"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("f204.txt"), "{out}");
    assert!(out.contains("Page 3 of 3, 205 items"), "{out}");
    let (code, out, err) = run(&env, &["list", "out", "src/many", "--page", "4"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "");
    assert!(err.contains("has 3 pages; page 4 is not there"), "{err}");
}

#[test]
fn navigation_works_while_a_run_is_stopped() {
    let env = Env::new();
    env.source();
    env.convert(Some(2));
    let (code, out, err) = run(&env, &["overview", "out"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains(LABEL_NOT_FINISHED), "{out}");
}

#[test]
fn list_of_a_stopped_run_shows_its_subfolders() {
    let env = Env::new();
    env.source();
    env.convert(Some(2));
    let (code, out, err) = run(&env, &["list", "out", "src"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("src/sub"), "{out}");
}

#[test]
fn two_positionals_refuse_the_read_options() {
    let env = Env::new();
    env.source();
    env.convert(None);
    for opt in [
        &["--json"][..],
        &["-o", "x"],
        &["--no-math"],
        &["--sections", "content"],
    ] {
        let mut args = vec!["read", "out", "src/a.txt"];
        args.extend_from_slice(opt);
        let (code, out, err) = run(&env, &args);
        assert_eq!(code, Some(1), "{opt:?}: {err}");
        assert_eq!(out, "");
        assert!(err.starts_with("rezzer: "), "{err}");
        assert!(
            err.contains("rezzer read <DIR> <ADDRESS> [--page N]"),
            "{err}"
        );
    }
}

#[test]
fn a_wrong_address_is_one_plain_line() {
    let env = Env::new();
    env.source();
    env.convert(None);
    let (code, out, err) = run(&env, &["read", "out", "src/nope.txt"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "");
    assert!(err.starts_with("rezzer: nothing is at "), "{err}");
    assert_eq!(err.lines().count(), 1, "{err}");
}

#[test]
fn a_cut_page_of_a_unit_says_so_on_stdout() {
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    let body: String = (0..200)
        .map(|i| format!("Paragraph number {i} of the text and some more words.\n\n"))
        .collect();
    std::fs::write(src.join("big.txt"), body).unwrap();
    env.convert(None);
    // Pages are cut when the unit is read, with the page size of the reading config.
    let config = env.path("config/rezzer/config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[limits]\npage_tokens = 300\n");
    std::fs::write(&config, text).unwrap();
    let (code, out, err) = run(&env, &["read", "out", "src/big.txt"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("page 1 of "), "{err}");
    assert!(out.contains("\nPage 1 of "), "{out}");
}

#[test]
fn read_with_an_address_refuses_vision() {
    let env = Env::new();
    env.source();
    env.convert(None);
    // Written with an equals sign, so the flag does not take the address as its value.
    let (code, out, err) = run(&env, &["read", "out", "src/a.txt", "--vision=needs"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "");
    assert!(
        err.starts_with("rezzer: --vision cannot be used with an address."),
        "{err}"
    );
}
