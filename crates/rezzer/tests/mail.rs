// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One mail file given to `rezzer read` and `rezzer convert`. Every mail is built here with
//! example.org addresses; the commands run with HOME and the config inside a temp dir.

#![cfg(feature = "fmt-mail")]

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use tempfile::TempDir;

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
            .env("REZZER_GENERATED_AT", "2026-12-07T10:00:00Z")
            .current_dir(self.root.path());
        cmd
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn eml(&self) -> PathBuf {
        let path = self.path("notes.eml");
        std::fs::write(&path, mail()).unwrap();
        path
    }
}

/// A mail from Anne to Bert with one text attachment.
fn mail() -> Vec<u8> {
    "From: Anne <anne@example.org>\r\n\
     To: Bert <bert@example.org>\r\n\
     Subject: Quarterly notes\r\n\
     Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
     Message-ID: <task15@example.org>\r\n\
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
        .as_bytes()
        .to_vec()
}

/// The `.md` files directly in `dir`, sorted.
fn md_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .collect();
    files.sort();
    files
}

fn tags_line(markdown: &str) -> &str {
    markdown
        .lines()
        .find(|line| line.starts_with("tags:"))
        .unwrap_or_else(|| panic!("no tags line in {markdown}"))
}

#[test]
fn read_eml_with_output_dir_writes_mail_and_attachment() {
    let env = Env::new();
    let eml = env.eml();
    let out = env.path("out");
    let assert = env
        .cmd()
        .args(["read"])
        .arg(&eml)
        .arg("-o")
        .arg(&out)
        .assert()
        .success();
    let mails = md_files(&out.join("mail"));
    assert_eq!(mails.len(), 1, "{mails:?}");
    let key = mails[0].file_stem().unwrap().to_string_lossy().into_owned();
    // The answer names the mail file; no document is printed.
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(stdout.contains(&format!("mail/{key}.md")), "{stdout}");
    assert!(!stdout.contains("pineapple"), "{stdout}");
    let attachments = md_files(&out.join("attachment"));
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    let attachment = std::fs::read_to_string(&attachments[0]).unwrap();
    assert!(attachment.contains("pineapple"), "{attachment}");
    // No `notes.eml.md` of the plain file read is written next to them.
    assert!(!out.join("notes.eml.md").exists());
}

#[test]
fn read_eml_inline_shows_attachment_sections() {
    let env = Env::new();
    env.cmd()
        .args(["read"])
        .arg(env.eml())
        .assert()
        .success()
        .stdout(predicate::str::contains("Hello Bert"))
        .stdout(predicate::str::contains("Attachment: notes.txt"))
        .stdout(predicate::str::contains("pineapple"));
}

#[test]
fn read_eml_json_is_the_mail_alone() {
    let env = Env::new();
    let assert = env
        .cmd()
        .args(["read", "--json"])
        .arg(env.eml())
        .assert()
        .success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("one JSON document");
    assert!(json.is_object(), "{stdout}");
    assert!(stdout.contains("Hello Bert"), "{stdout}");
    // The attachment is not merged into the mail's model.
    assert!(!stdout.contains("pineapple"), "{stdout}");
}

#[test]
fn account_address_marks_received() {
    let env = Env::new();
    let eml = env.eml();
    let read = |out: &Path, extra: &[&str]| {
        env.cmd()
            .args(["read"])
            .arg(&eml)
            .arg("-o")
            .arg(out)
            .args(extra)
            .assert()
            .success();
        let mails = md_files(&out.join("mail"));
        std::fs::read_to_string(&mails[0]).unwrap()
    };
    let none = read(&env.path("none"), &[]);
    assert!(!tags_line(&none).contains("\"received\""), "{none}");
    let given = read(
        &env.path("given"),
        &["--account-address", "bert@example.org"],
    );
    assert!(tags_line(&given).contains("\"received\""), "{given}");
    // The flag can be repeated; a second address changes nothing here.
    let twice = read(
        &env.path("twice"),
        &[
            "--account-address",
            "other@example.org",
            "--account-address",
            "bert@example.org",
        ],
    );
    assert!(tags_line(&twice).contains("\"received\""), "{twice}");
}

#[test]
fn convert_takes_account_address() {
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), "plain text\n").unwrap();
    env.cmd()
        .args(["convert"])
        .arg(&src)
        .arg("-o")
        .arg(env.path("out"))
        .args(["--quiet", "--account-address", "bert@example.org"])
        .assert()
        .success();
}

#[test]
fn account_address_never_appears_in_an_error() {
    let env = Env::new();
    // A refused output folder name is passed on unchanged and does not echo the addresses.
    let assert = env
        .cmd()
        .args(["read"])
        .arg(env.eml())
        .arg("-o")
        .arg(env.path("mail"))
        .args(["--account-address", "secret.person@example.org"])
        .assert()
        .failure();
    let stderr = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(stderr.starts_with("rezzer: "), "{stderr}");
    assert!(!stderr.contains("secret.person"), "{stderr}");
    assert!(!env.path("mail").join("mail").exists());
}

#[test]
fn json_with_output_dir_says_it_does_not_apply_to_a_mail() {
    let env = Env::new();
    let out = env.path("out");
    env.cmd()
        .args(["read", "--json"])
        .arg(env.eml())
        .arg("-o")
        .arg(&out)
        .assert()
        .success()
        .stderr(predicate::str::contains("--json"));
    assert_eq!(md_files(&out.join("mail")).len(), 1);
}
