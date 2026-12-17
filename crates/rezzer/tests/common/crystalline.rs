// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `crystalline` binary for the import tests, with its config, state, data and index
//! inside a temp folder, so no real domain or index is ever touched, and the mail import
//! helpers. Included with `#[path]` by `okf.rs` and `corpus.rs`; each uses every item.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Each Crystalline call ends after this long.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// `crystalline` from `PATH`, found without any helper program.
pub fn crystalline_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("crystalline"))
        .find(|file| is_executable(file))
}

#[cfg(unix)]
fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(file: &Path) -> bool {
    file.is_file()
}

/// A `crystalline` binary whose config, state, data and index all live inside one temp folder.
pub struct Isolated {
    bin: PathBuf,
    pub root: PathBuf,
    db: PathBuf,
}

impl Isolated {
    pub fn new(bin: PathBuf, root: &Path) -> Isolated {
        for dir in ["home", "config", "state", "data"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Isolated {
            bin,
            root: root.to_path_buf(),
            db: root.join("index.db"),
        }
    }

    /// Runs `crystalline <args> --db <index>`; returns stdout, fails with stderr on a
    /// non-zero exit or after [`CALL_TIMEOUT`].
    pub fn run(&self, args: &[&str]) -> String {
        let (ok, stdout, stderr) = self.call(args, true);
        assert!(ok, "crystalline {}: {stderr}\n{stdout}", args.join(" "));
        stdout
    }

    pub fn call(&self, args: &[&str], db: bool) -> (bool, String, String) {
        let out = self.root.join("stdout");
        let err = self.root.join("stderr");
        let mut cmd = Command::new(&self.bin);
        cmd.args(args);
        if db {
            cmd.arg("--db").arg(&self.db);
        }
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env(
                "CRYSTALLINE_CONFIG",
                self.root.join("config/crystalline.toml"),
            )
            .env("TMPDIR", &self.root)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(std::fs::File::create(&err).unwrap());
        let mut child = cmd.spawn().unwrap();
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > CALL_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                panic!("crystalline {} took over {CALL_TIMEOUT:?}", args.join(" "));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        (
            status.success(),
            std::fs::read_to_string(out).unwrap(),
            std::fs::read_to_string(err).unwrap(),
        )
    }
}

/// The version on the first line of `crystalline --version` (`crystalline X.Y.Z`); a
/// `-suffix` after the patch number is ignored.
pub fn crystalline_version(text: &str) -> Option<(u32, u32, u32)> {
    let version = text.lines().next()?.strip_prefix("crystalline ")?.trim();
    let version = version.split_once('-').map_or(version, |(v, _)| v);
    let mut numbers = version.split('.').map(|n| n.parse::<u32>().ok());
    let found = (numbers.next()??, numbers.next()??, numbers.next()??);
    numbers.next().is_none().then_some(found)
}

/// The oldest Crystalline the mail tests rely on: late wikilink binding (spec section 5),
/// checked on 0.34.1.
pub const MIN_CRYSTALLINE_MAIL: (u32, u32, u32) = (0, 34, 1);

/// Fails the test when the `crystalline` of `cr` is older than `min`; returns what
/// `crystalline --version` printed.
pub fn require_version(cr: &Isolated, min: (u32, u32, u32)) -> String {
    let (_, text, _) = cr.call(&["--version"], false);
    let version = crystalline_version(&text);
    let found = match version {
        Some((major, minor, patch)) => format!("{major}.{minor}.{patch}"),
        None => format!("{:?}", text.lines().next().unwrap_or("")),
    };
    assert!(
        version.is_some_and(|v| v >= min),
        "crystalline on PATH is {found}; Rezzer's output needs {}.{}.{} or later: update it or \
         take it off PATH",
        min.0,
        min.1,
        min.2
    );
    text
}

/// Starts the mail tests: skips without `crystalline`, otherwise checks the version and prints
/// it as the first output line.
pub fn mail_crystalline(tmp: &Path) -> Option<Isolated> {
    let Some(bin) = crystalline_on_path() else {
        println!("skipped: crystalline is not on PATH");
        return None;
    };
    let cr = Isolated::new(bin, &tmp.join("crystalline"));
    let version = require_version(&cr, MIN_CRYSTALLINE_MAIL);
    println!("{}", version.lines().next().unwrap_or(""));
    Some(cr)
}

/// Creates the scratch domain `mail` once, in the scratch config of `cr`.
pub fn mail_domain(cr: &Isolated) {
    let dom = cr.root.join("mail-dom");
    let dom_arg = dom.to_str().unwrap();
    cr.run(&["domain", "init", dom_arg, "--name", "mail"]);
    cr.run(&["domain", "add", "mail", dom_arg]);
}

/// Writes `files` into the fresh output folder `name` and imports it into the scratch domain
/// `mail`, then syncs. Returns what `import --json` printed.
pub fn mail_import(cr: &Isolated, name: &str, files: &[(&str, String)]) -> Value {
    let src = cr.root.join(name);
    std::fs::create_dir_all(&src).unwrap();
    for (path, text) in files {
        let file = src.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let out = cr.run(&[
        "import",
        "--domain",
        "mail",
        "--json",
        src.to_str().unwrap(),
    ]);
    println!("import {name}: {out}");
    cr.run(&["sync", "--domain", "mail"]);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("import printed no JSON ({e}): {out}"))
}

/// `crystalline read <permalink> --json` in the scratch domain `mail`.
pub fn mail_read(cr: &Isolated, permalink: &str) -> Value {
    let out = cr.run(&["read", permalink, "--domain", "mail", "--json"]);
    println!("read {permalink}: {out}");
    serde_json::from_str(&out).unwrap()
}

/// The import converted exactly `converted` files and reported no warning, so an import that
/// silently did nothing fails.
pub fn assert_no_import_errors(import: &Value, converted: u64) {
    let text = import.to_string();
    assert_eq!(
        import["files_converted"].as_u64(),
        Some(converted),
        "files_converted: {text}"
    );
    assert_eq!(
        import["warnings"].as_array().map(Vec::len),
        Some(0),
        "warnings: {text}"
    );
    for file in import["files"].as_array().into_iter().flatten() {
        let action = file["action"].as_str().unwrap_or("");
        assert!(!action.contains("error"), "import error: {file}");
    }
    for key in ["errors", "error_count"] {
        if let Some(n) = import.get(key) {
            let zero = n.as_u64() == Some(0) || n.as_array().is_some_and(Vec::is_empty);
            assert!(zero, "import reports {key}: {text}");
        }
    }
}

pub fn relation_state(engram: &Value, rel: &str) -> Option<(String, bool)> {
    engram["relations"]
        .as_array()?
        .iter()
        .find(|r| r["rel_type"] == rel)
        .map(|r| {
            (
                r["target"]["target"].as_str().unwrap_or("").to_string(),
                r["resolved"] == true,
            )
        })
}
