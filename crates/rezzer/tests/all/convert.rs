// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end tests of `rezzer convert`. Every command runs with HOME, XDG_CONFIG_HOME and
//! the cache dir inside a temp dir, so the user's real config and cache are never used.

use std::path::PathBuf;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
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

    /// A folder `name` with `n` small text files.
    fn source(&self, name: &str, n: usize) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            std::fs::write(
                dir.join(format!("note-{i:03}.txt")),
                format!("Note {i}.\n\nA small text for the run.\n"),
            )
            .unwrap();
        }
        dir
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn convert_writes_the_collection_and_a_summary() {
    let env = Env::new();
    env.source("src", 3);
    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(env.path("out/src/_overview.md").is_file());
    assert_eq!(
        text(&out.stdout),
        "converted src: 3 read, 0 unchanged, 0 removed, 0 not read\n"
    );
    assert_eq!(text(&out.stderr), "");
}

#[test]
fn a_second_convert_finds_everything_unchanged() {
    let env = Env::new();
    env.source("src", 3);
    for (read, unchanged) in [(3, 0), (0, 3)] {
        let out = env
            .cmd()
            .args(["convert", "src", "-o", "out", "--quiet"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout),
            format!("converted src: {read} read, {unchanged} unchanged, 0 removed, 0 not read\n")
        );
    }
}

#[cfg(unix)]
#[test]
fn not_read_lines_give_exit_two() {
    let env = Env::new();
    let src = env.source("src", 2);
    std::os::unix::fs::symlink(src.join("note-000.txt"), src.join("link.txt")).unwrap();
    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "converted src: 2 read, 0 unchanged, 0 removed, 1 not read\n"
    );
}

#[test]
fn progress_on_a_pipe_is_plain_lines() {
    let env = Env::new();
    env.source("src", 3);
    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(!stderr.contains('\r'), "{stderr:?}");
    assert!(stderr.ends_with('\n'), "{stderr:?}");
    let last = stderr.lines().last().unwrap_or_default();
    assert_eq!(
        last, "done: 3 of 3 items, 0 unchanged, 0 not read",
        "{stderr:?}"
    );
    assert_eq!(
        text(&out.stdout),
        "converted src: 3 read, 0 unchanged, 0 removed, 0 not read\n"
    );
}

#[test]
fn convert_reads_a_zip_archive() {
    let env = Env::new();
    let zip = zip_of(&[
        ("a.txt", b"Alpha.\n".as_slice()),
        ("docs/b.txt", b"Beta.\n".as_slice()),
    ]);
    std::fs::write(env.path("docs.zip"), zip).unwrap();
    let leaf = rezzer_collection::plan_run(
        &rezzer_collection::ConvertSource::Path(env.path("docs.zip")),
        &env.path("out"),
    )
    .unwrap();
    let out = env
        .cmd()
        .args(["convert", "docs.zip", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        format!("converted {leaf}: 2 read, 0 unchanged, 0 removed, 0 not read\n")
    );
    assert!(env.path("out").join(&leaf).join("_overview.md").is_file());
}

#[test]
fn two_converts_on_one_output_refuse_the_second() {
    let env = Env::new();
    env.source("src", 2);
    env.cmd()
        .args(["convert", "src", "-o", "out", "--quiet"])
        .assert()
        .code(0);
    let state = rezzer_pipeline::Folder::open(&env.path("out/src/.rezzer"))
        .unwrap()
        .unwrap();
    let _held = rezzer_collection::RunLock::acquire(&state).unwrap();
    // Not quiet: a refused run shows no progress line, only why.
    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.starts_with("rezzer: another Rezzer run is using"),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert_eq!(text(&out.stdout), "");
}

#[test]
fn convert_of_a_plain_file_points_to_read() {
    let env = Env::new();
    std::fs::write(env.path("note.txt"), "Just one file.\n").unwrap();
    let out = env
        .cmd()
        .args(["convert", "note.txt", "-o", "out"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        text(&out.stderr),
        "rezzer: note.txt is one file: read it with rezzer read note.txt -o <dir>\n"
    );
    assert_eq!(text(&out.stdout), "");
}

#[test]
fn usage_errors_exit_one() {
    let env = Env::new();
    env.source("src", 1);
    for args in [
        vec!["convert", "src"],
        vec!["convert", "src", "-o", "out", "--jobs", "0"],
        vec!["convert", "src", "-o", "out", "--jobs", "257"],
        vec!["convert", "src", "-o", "out", "--part-size", "10"],
    ] {
        let out = env.cmd().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    for jobs in ["1", "256"] {
        env.cmd()
            .args(["convert", "src", "-o", "out", "--quiet", "--jobs", jobs])
            .assert()
            .code(0);
    }
}

#[test]
fn convert_help_says_what_it_does_in_plain_words() {
    let env = Env::new();
    let out = env.cmd().args(["convert", "--help"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let help = text(&out.stdout);
    for flag in [
        "--output-dir",
        "--jobs",
        "--quiet",
        "--include-hidden",
        "--part-size",
        "--table-style",
        "--notes",
    ] {
        assert!(help.contains(flag), "{flag}: {help}");
    }
    assert!(help.contains("run the same command again"), "{help}");
    assert!(
        !help.contains('\u{2014}') && !help.contains('\u{2013}'),
        "{help}"
    );
    let top = text(&env.cmd().arg("--help").output().unwrap().stdout);
    assert!(top.contains("convert"), "{top}");
}

/// A ZIP archive of `entries` (name, bytes), deflated.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// The journal lines of the run folder `run`. A torn last line (the run was killed while it
/// wrote it) is left out.
#[cfg(unix)]
fn journal(run: &std::path::Path) -> Vec<serde_json::Value> {
    let Ok(bytes) = std::fs::read(run.join(".rezzer/journal.jsonl")) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The addresses of the units the journal holds as read complete.
#[cfg(unix)]
fn complete_units(run: &std::path::Path) -> std::collections::BTreeSet<String> {
    journal(run)
        .into_iter()
        .filter(|v| {
            v["kind"] == "unit"
                && v["completeness"] == "complete"
                && v.get("time_cut").is_none_or(|t| t == false)
        })
        .map(|v| v["address"].as_str().unwrap().to_string())
        .collect()
}

/// A run of `rezzer convert src -o out --jobs 1` as a child process, parked at the read of
/// unit [`PAUSE_AT`] by the test gate `REZZER_TEST_PAUSE_AT` (debug builds only) until the
/// test stops it. With `quiet` it gets `--quiet`. Its output is piped when `piped` is set (a
/// few lines at most: plain lines come every 10 s), else thrown away.
#[cfg(unix)]
fn spawn_convert(env: &Env, quiet: bool, piped: bool) -> std::process::Child {
    spawn_gated(env, &PAUSE_AT.to_string(), quiet, piped)
}

/// As [`spawn_convert`], with the gate at `at`: a unit number, or `end` for the end of the
/// run (after it is over and before its summary).
#[cfg(unix)]
fn spawn_gated(env: &Env, at: &str, quiet: bool, piped: bool) -> std::process::Child {
    let out = || {
        if piped {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        }
    };
    let gate = env.path("gate");
    std::fs::create_dir_all(&gate).unwrap();
    let mut args = vec!["convert", "src", "-o", "out", "--jobs", "1"];
    if quiet {
        args.push("--quiet");
    }
    std::process::Command::new(assert_cmd::cargo::cargo_bin!("rezzer"))
        .args(args)
        .env("HOME", env.path("home"))
        .env("XDG_CONFIG_HOME", env.path("config"))
        .env("REZZER_GENERATED_AT", AT)
        .env("REZZER_TEST_PAUSE_AT", format!("{at}:{}", gate.display()))
        .current_dir(env.root.path())
        .stdin(std::process::Stdio::null())
        .stdout(out())
        .stderr(out())
        .spawn()
        .unwrap()
}

/// The files of the run in the source folder.
#[cfg(unix)]
const RUN_FILES: usize = 200;

/// The unit whose read the gate holds: the units before it are done when the test stops the
/// run, far fewer than [`RUN_FILES`].
#[cfg(unix)]
const PAUSE_AT: usize = 20;

/// The longest time the test waits for the child. It is no measure: it only ends a test whose
/// child hangs. The child cannot get past the gate, so a slow machine only makes the wait
/// longer, up to this.
#[cfg(unix)]
const WAIT_AT_MOST: std::time::Duration = std::time::Duration::from_secs(300);

/// Waits until the child is parked at the gate and the journal holds the units before it.
/// The gate holds the run there, so nothing here races with it.
#[cfg(unix)]
fn wait_parked(env: &Env, child: &mut std::process::Child) {
    let run = env.path("out/src");
    let parked = env.path("gate/parked");
    let start = std::time::Instant::now();
    while !parked.exists() || complete_units(&run).len() < PAUSE_AT - 1 {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the run ended ({status}) at no gate: is it a debug build?");
        }
        assert!(
            start.elapsed() < WAIT_AT_MOST,
            "the run did not reach the gate"
        );
        std::thread::yield_now();
    }
    assert_eq!(complete_units(&run).len(), PAUSE_AT - 1);
}

/// Every Markdown file in the run folder (outside `.rezzer/`) has frontmatter that parses as
/// YAML.
#[cfg(unix)]
fn assert_units_parse(run: &std::path::Path) {
    let mut seen = 0;
    let mut stack = vec![run.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_name() == ".rezzer" {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                let text = std::fs::read_to_string(&path).unwrap();
                let rest = text
                    .strip_prefix("---\n")
                    .unwrap_or_else(|| panic!("{}: no frontmatter", path.display()));
                let end = rest.find("\n---\n").unwrap();
                for event in saphyr_parser::Parser::new_from_str(&rest[..=end]) {
                    if let Err(e) = event {
                        panic!("{}: {e}", path.display());
                    }
                }
                seen += 1;
            }
        }
    }
    assert!(seen > RUN_FILES, "{seen} Markdown files");
}

#[cfg(unix)]
#[test]
fn a_killed_run_resumes_where_it_stopped() {
    let env = Env::new();
    env.source("src", RUN_FILES);
    let mut child = spawn_convert(&env, true, false);
    wait_parked(&env, &mut child);
    // SIGKILL: the run gets no chance to clean up.
    child.kill().unwrap();
    child.wait().unwrap();
    let done = complete_units(&env.path("out/src")).len();
    assert_eq!(done, PAUSE_AT - 1);

    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let read = RUN_FILES - done;
    assert_eq!(
        text(&out.stdout),
        format!("converted src: {read} read, {done} unchanged, 0 removed, 0 not read\n")
    );
    assert_units_parse(&env.path("out/src"));
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_the_run_and_says_how_to_resume() {
    let env = Env::new();
    env.source("src", RUN_FILES);
    // Not quiet: the progress lines are checked too.
    let mut child = spawn_convert(&env, false, true);
    // The stop handler is set up before the first unit, so it is there at the gate.
    wait_parked(&env, &mut child);
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::INT,
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", out.status);
    let stderr = text(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    // The last progress line of a stopped run says so, never `done`, and the stopped line
    // comes once, last.
    let n = lines.len();
    assert!(n >= 2, "{stderr}");
    assert_eq!(
        lines[n - 1],
        "rezzer: stopped; run the same command again to resume",
        "{stderr}"
    );
    assert!(
        lines[n - 2].starts_with(&format!("stopped: {} of {RUN_FILES} items", PAUSE_AT - 1)),
        "{stderr}"
    );
    assert!(!lines.iter().any(|l| l.starts_with("done")), "{stderr}");
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("rezzer: stopped"))
            .count(),
        1,
        "{stderr}"
    );
    let run: serde_json::Value =
        serde_json::from_slice(&std::fs::read(env.path("out/src/.rezzer/run.json")).unwrap())
            .unwrap();
    assert_eq!(run["status"], "stopped", "{run}");
    let tmp = std::fs::read_dir(env.path("out/src/.rezzer/tmp")).unwrap();
    assert_eq!(tmp.count(), 0);
    // The unit at the gate was cut by the stop: it is not journalled and not read.
    let done = complete_units(&env.path("out/src")).len();
    assert_eq!(done, PAUSE_AT - 1);
    let summary = text(&out.stdout);
    assert!(
        summary.starts_with(&format!("converted src: {done} read, 0 unchanged")),
        "{summary}"
    );

    let out = env
        .cmd()
        .args(["convert", "src", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let read = RUN_FILES - done;
    assert_eq!(
        text(&out.stdout),
        format!("converted src: {read} read, {done} unchanged, 0 removed, 0 not read\n")
    );
}

/// A Ctrl-C that comes once the run is over and the CLI is ending it (for example while the
/// summary waits for a full stdout pipe) ends the process at once with 1 and says nothing
/// more.
#[cfg(unix)]
#[test]
fn a_ctrl_c_while_the_run_ends_exits_at_once() {
    let env = Env::new();
    env.source("src", 3);
    let mut child = spawn_gated(&env, "end", true, true);
    let parked = env.path("gate/parked");
    let start = std::time::Instant::now();
    while !parked.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the run ended ({status}) at no gate: is it a debug build?");
        }
        assert!(
            start.elapsed() < WAIT_AT_MOST,
            "the run did not reach the gate"
        );
        std::thread::yield_now();
    }
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::INT,
    )
    .unwrap();
    // The child stays at the gate until it is ended: without the exit it would wait for
    // ever, so the wait is bounded (60 s, far more than an exit takes even on a loaded
    // machine) and the child killed when it is passed.
    let start = std::time::Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > std::time::Duration::from_secs(60) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("a Ctrl-C after the run did not end the process");
        }
        std::thread::yield_now();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", out.status);
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "");
}

/// A mail with the Message-ID `id` and the body `body`, delivered at `hour`; with `attachment`
/// a text attachment of that name.
#[cfg(feature = "fmt-mail")]
fn mail(id: &str, hour: u32, body: &str, attachment: Option<&str>) -> String {
    let head = format!(
        "Received: from mx.example.org by mail.example.org; Tue, 2 Jan 2024 {hour:02}:00:00 +0000\n\
         From: Anne <anne@example.org>\n\
         To: bert@example.org\n\
         Subject: Notes {id}\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0200\n\
         Message-ID: <{id}>\n"
    );
    match attachment {
        None => format!("{head}Content-Type: text/plain; charset=utf-8\n\n{body}\n"),
        Some(name) => format!(
            "{head}MIME-Version: 1.0\n\
             Content-Type: multipart/mixed; boundary=\"b\"\n\n\
             --b\n\
             Content-Type: text/plain; charset=utf-8\n\n\
             {body}\n\
             --b\n\
             Content-Type: text/plain; name=\"{name}\"\n\
             Content-Disposition: attachment; filename=\"{name}\"\n\n\
             The attached notes.\n\
             --b--\n"
        ),
    }
}

/// `message` as a message of an mbox: a separator line before it, an empty line after it.
#[cfg(feature = "fmt-mail")]
fn in_mbox(message: &str) -> String {
    format!("From anne@example.org Mon Jan  1 10:00:00 2024\n{message}\n")
}

/// The `.md` files in `dir`.
#[cfg(feature = "fmt-mail")]
fn documents(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter(|e| {
                    e.as_ref()
                        .is_ok_and(|e| e.path().extension().is_some_and(|x| x == "md"))
                })
                .count()
        })
        .unwrap_or(0)
}

/// An mbox file is converted like a ZIP archive: a run folder named after it, the mails in
/// mail/ and attachment/ of the output, and a summary that counts them. Two copies of one
/// mail in it are one mail and one copy.
#[cfg(feature = "fmt-mail")]
#[test]
fn convert_mbox_file() {
    let env = Env::new();
    let mbox = [
        mail("one@example.org", 8, "See the notes.", Some("notes.txt")),
        mail("two@example.org", 9, "Second.", None),
        mail("two@example.org", 10, "Second, again.", None),
    ]
    .iter()
    .map(|m| in_mbox(m))
    .collect::<String>();
    std::fs::write(env.path("inbox.mbox"), mbox).unwrap();
    let leaf = rezzer_collection::plan_run(
        &rezzer_collection::ConvertSource::Path(env.path("inbox.mbox")),
        &env.path("out"),
    )
    .unwrap();
    for (read, unchanged) in [(2, 0), (0, 2)] {
        let out = env
            .cmd()
            .args(["convert", "inbox.mbox", "-o", "out", "--quiet"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout),
            format!(
                "converted {leaf}: {read} read, {unchanged} unchanged, 0 removed, 0 not read; \
                 2 mails, 1 attachment, 1 copy\n"
            )
        );
    }
    assert!(env.path("out").join(&leaf).join("_overview.md").is_file());
    assert_eq!(documents(&env.path("out/mail")), 2);
    assert_eq!(documents(&env.path("out/attachment")), 1);
}

/// A Maildir store (INBOX and .Sent) is converted as a folder, and the summary counts its
/// mails and the sent copy of one of them.
#[cfg(feature = "fmt-mail")]
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn convert_maildir_store() {
    let env = Env::new();
    let store = env.path("Mail");
    for sub in ["cur", "new", "tmp", ".Sent/cur", ".Sent/new", ".Sent/tmp"] {
        std::fs::create_dir_all(store.join(sub)).unwrap();
    }
    std::fs::write(
        store.join("cur/1.host:2,S"),
        mail("plan@example.org", 8, "The plan.", None),
    )
    .unwrap();
    std::fs::write(
        store.join("cur/2.host:2,S"),
        mail("notes@example.org", 9, "The notes.", Some("notes.txt")),
    )
    .unwrap();
    std::fs::write(
        store.join(".Sent/cur/3.host:2,S"),
        mail("plan@example.org", 7, "The plan, sent.", None),
    )
    .unwrap();
    // `mail` is a folder of the output root, so the run folder gets another name.
    let leaf = rezzer_collection::plan_run(
        &rezzer_collection::ConvertSource::Path(store),
        &env.path("out"),
    )
    .unwrap();
    let out = env
        .cmd()
        .args(["convert", "Mail", "-o", "out", "--quiet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        format!(
            "converted {leaf}: 2 read, 0 unchanged, 0 removed, 0 not read; 2 mails, 1 \
             attachment, 1 copy\n"
        )
    );
    assert_eq!(documents(&env.path("out/mail")), 2);
    assert_eq!(documents(&env.path("out/attachment")), 1);
}
