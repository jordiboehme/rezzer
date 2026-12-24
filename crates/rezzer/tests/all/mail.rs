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

/// A 1x1 PNG.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xff\xff?\0\x05\xfe\x02\xfe\xa7\x35\x81\x84\0\0\0\0IEND\xaeB`\x82";

/// [`mail`] with an inline picture between the text and the attachment.
fn mail_with_picture() -> Vec<u8> {
    let png = base64_of(PNG);
    format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: Notes with a picture\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <task23@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Hello Bert, the notes are attached.\r\n\
         --b1\r\n\
         Content-Type: image/png\r\n\
         Content-Disposition: inline; filename=\"dot.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {png}\r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
         \r\n\
         The attached notes say pineapple.\r\n\
         --b1--\r\n"
    )
    .into_bytes()
}

fn base64_of(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The mail reader alone, without the cache: the pipeline paths read no part as a document.
fn mail_pipeline() -> rezzer_pipeline::Pipeline {
    let mut registry = rezzer_model::Registry::new();
    registry.register(Box::new(rezzer_read_mail::MailReader));
    let config = rezzer_pipeline::Config {
        cache: false,
        ..rezzer_pipeline::Config::default()
    };
    rezzer_pipeline::Pipeline::new(config, registry)
}

/// Every file below `dir`, relative, sorted.
fn files_below(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                // With `/` on every system, as Rezzer names its outputs.
                let rel = p.strip_prefix(dir).unwrap().components();
                let parts: Vec<String> = rel
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                out.push(parts.join("/"));
            }
        }
    }
    out.sort();
    out
}

/// The lines of `md` that show the parts of the mail: its parts table rows and its
/// `mail_attachments` entries without the link.
fn part_lines(md: &str) -> Vec<String> {
    md.lines()
        .filter(|l| l.starts_with("| 2 |") || l.starts_with("| 3 |") || l.starts_with("  - {"))
        .map(|l| match l.find(", link: ") {
            Some(at) => format!("{} }}", &l[..at]),
            None => l.to_string(),
        })
        .collect()
}

/// The picture link of `md` (`![dot.png](<target>)`): its target, which must name a file
/// written next to `md`.
fn picture_target(md: &str) -> &str {
    let at = md
        .find("![dot.png](")
        .unwrap_or_else(|| panic!("no picture: {md}"))
        + 11;
    &md[at..at + md[at..].find(')').unwrap()]
}

/// The CLI folder convert, `run_path` (MCP `rez` with a path into an output folder) and
/// `run_bytes` (MCP `rez` with data) agree on a mail with a picture and an attachment: the
/// same parts rows and attachment entries, the picture written with its bytes and linked where
/// it is, and the attachment text in the one place each path writes it. The folder convert
/// writes `attachment/<key>.md` with the text and links it; the two pipeline paths write no
/// document for a part, link none and say so in a loss (`UNWRITTEN_PARTS`).
#[test]
fn cli_convert_run_path_and_run_bytes_agree_on_parts_and_files() {
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("notes.eml"), mail_with_picture()).unwrap();
    let cli = env.path("cli");
    env.cmd()
        .args(["convert"])
        .arg(&src)
        .arg("-o")
        .arg(&cli)
        .arg("--quiet")
        .assert()
        .success();
    let mails = md_files(&cli.join("mail"));
    assert_eq!(mails.len(), 1, "{mails:?}");
    let cli_md = std::fs::read_to_string(&mails[0]).unwrap();
    let rows = part_lines(&cli_md);
    assert_eq!(rows.len(), 3, "{cli_md}");
    let picture = cli.join("mail").join(picture_target(&cli_md));
    assert_eq!(
        std::fs::read(&picture).unwrap(),
        PNG,
        "{}",
        picture.display()
    );
    let attachments = md_files(&cli.join("attachment"));
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    let attachment = std::fs::read_to_string(&attachments[0]).unwrap();
    assert!(
        attachment.contains("The attached notes say pineapple."),
        "{attachment}"
    );
    let key = attachments[0]
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        cli_md.contains(&format!("[[attachment/{key}]]")),
        "{cli_md}"
    );
    let cli_files: Vec<String> = files_below(&cli)
        .into_iter()
        .filter(|f| f.starts_with("mail") || f.starts_with("attachment"))
        .collect();
    assert_eq!(cli_files.len(), 3, "{cli_files:?}");

    let p = mail_pipeline();
    for mode in ["run_path", "run_bytes"] {
        let out = env.path(mode);
        let req = rezzer_pipeline::Request {
            output: rezzer_pipeline::OutputKind::Markdown,
            output_dir: Some(out.clone()),
            generated_at: Some("2026-12-07T10:00:00Z".into()),
            ..rezzer_pipeline::Request::default()
        };
        if mode == "run_path" {
            p.run_path(&src.join("notes.eml"), &req)
        } else {
            p.run_bytes("notes.eml", mail_with_picture(), None, &req)
        };
        assert_eq!(
            files_below(&out),
            ["notes.eml.assets/mail-2.png", "notes.eml.md"],
            "{mode}"
        );
        let md = std::fs::read_to_string(out.join("notes.eml.md")).unwrap();
        assert_eq!(part_lines(&md), rows, "{mode}");
        assert_eq!(picture_target(&md), "notes.eml.assets/mail-2.png", "{mode}");
        assert_eq!(
            std::fs::read(out.join("notes.eml.assets/mail-2.png")).unwrap(),
            PNG,
            "{mode}"
        );
        assert!(!md.contains("[[attachment/"), "{mode}: {md}");
        assert!(!md.contains("pineapple"), "{mode}: {md}");
        assert!(
            md.contains("1 part it holds is not read as a document of its own"),
            "{mode}: {md}"
        );
    }
}

/// The first frame of a GIF of one pixel: real picture bytes.
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\x04\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

/// A mail with a text body and a GIF sent as an attachment (the shape of CPython's msg07).
fn mail_with_attached_gif() -> Vec<u8> {
    let gif = base64_of(GIF);
    format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: The fish\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <fish@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Here is the fish.\r\n\
         --b1\r\n\
         Content-Type: image/gif; name=\"fish.gif\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         Content-Disposition: attachment; filename=\"fish.gif\"\r\n\
         \r\n\
         {gif}\r\n\
         --b1--\r\n"
    )
    .into_bytes()
}

/// The vision row of `md` for the attached picture: its file target, which must name a file
/// written next to `md`.
fn vision_target(md: &str) -> String {
    let row = md
        .lines()
        .skip_while(|l| *l != "### Pictures that need vision")
        .find(|l| l.starts_with("| mail-2 |"))
        .unwrap_or_else(|| panic!("no vision row: {md}"));
    let at = row
        .find("](")
        .unwrap_or_else(|| panic!("no file link: {row}"))
        + 2;
    row[at..at + row[at..].find(')').unwrap()]
        .trim_matches(['<', '>'])
        .to_string()
}

/// A picture sent as an attachment is written as a file, shown where it stands and listed
/// under "Pictures that need vision" on every path: CLI convert and read -o (the mail
/// layout), `run_path` and `run_bytes` (MCP `rez` with a path or with data, the plain file
/// read) and a read without an output folder. No path writes an attachment document for it
/// or says that Rezzer does not know its format.
#[test]
fn an_attached_picture_is_written_and_listed_for_vision_on_every_path() {
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("fish.eml"), mail_with_attached_gif()).unwrap();
    let check = |md: &str, dir: &Path, what: &str| {
        assert!(md.contains("Here is the fish."), "{what}: {md}");
        assert!(md.contains("![fish.gif]("), "{what}: {md}");
        let file = dir.join(vision_target(md));
        assert_eq!(
            std::fs::read(&file).unwrap_or_else(|e| panic!("{what}: {}: {e}", file.display())),
            GIF,
            "{what}"
        );
        assert!(file.extension().is_some_and(|e| e == "gif"), "{what}");
        assert!(!md.contains("doesn't know"), "{what}: {md}");
        assert!(!md.contains("no reader for its format"), "{what}: {md}");
        assert!(!md.contains("[[attachment/"), "{what}: {md}");
        assert!(md.contains("| 2 | image/gif | fish.gif |"), "{what}: {md}");
    };
    for cmd in ["convert", "read"] {
        let out = env.path(cmd);
        let mut run = env.cmd();
        run.arg(cmd);
        if cmd == "convert" {
            run.arg(&src).arg("--quiet");
        } else {
            run.arg(src.join("fish.eml"));
        }
        run.arg("-o").arg(&out).assert().success();
        let mails = md_files(&out.join("mail"));
        assert_eq!(mails.len(), 1, "{cmd}: {mails:?}");
        let md = std::fs::read_to_string(&mails[0]).unwrap();
        check(&md, &out.join("mail"), cmd);
        assert!(!out.join("attachment").exists(), "{cmd}");
    }
    let p = mail_pipeline();
    for mode in ["run_path", "run_bytes"] {
        let out = env.path(mode);
        let req = rezzer_pipeline::Request {
            output: rezzer_pipeline::OutputKind::Markdown,
            output_dir: Some(out.clone()),
            generated_at: Some("2026-12-07T10:00:00Z".into()),
            ..rezzer_pipeline::Request::default()
        };
        if mode == "run_path" {
            p.run_path(&src.join("fish.eml"), &req)
        } else {
            p.run_bytes("fish.eml", mail_with_attached_gif(), None, &req)
        };
        let md = std::fs::read_to_string(out.join("fish.eml.md")).unwrap();
        check(&md, &out, mode);
        assert!(
            !md.contains("not read as a document of its own"),
            "{mode}: {md}"
        );
    }
    // A read without an output folder extracts nothing, but lists the picture for vision.
    let read = env
        .cmd()
        .arg("read")
        .arg(src.join("fish.eml"))
        .assert()
        .success();
    let md = String::from_utf8(read.get_output().stdout.clone()).unwrap();
    assert!(md.contains("### Pictures that need vision"), "{md}");
    assert!(md.contains("| mail-2 |"), "{md}");
    assert!(!md.contains("no reader for its format"), "{md}");
}

/// An mbox of two mails.
fn two_mail_mbox() -> Vec<u8> {
    "From anne@example.org Mon Dec  7 09:30:00 2026\n\
     From: Anne <anne@example.org>\n\
     To: Bert <bert@example.org>\n\
     Subject: One\n\
     Message-ID: <one@example.org>\n\
     \n\
     First.\n\
     \n\
     From bert@example.org Mon Dec  7 10:30:00 2026\n\
     From: Bert <bert@example.org>\n\
     To: Anne <anne@example.org>\n\
     Subject: Two\n\
     Message-ID: <two@example.org>\n\
     \n\
     Second.\n"
        .as_bytes()
        .to_vec()
}

/// An mbox file given as one file (`run_path`, `run_bytes`: MCP `rez` with data) and `rezzer
/// inspect` name the same reason: an mbox is a mailbox, read from its path by convert and
/// read. None of them says that Rezzer can't read the format, which convert and read -o do.
#[test]
fn an_mbox_given_as_one_file_names_where_it_is_read() {
    let env = Env::new();
    let mbox = env.path("box.mbox");
    std::fs::write(&mbox, two_mail_mbox()).unwrap();
    let p = mail_pipeline();
    for mode in ["run_path", "run_bytes"] {
        let out = env.path(mode);
        let req = rezzer_pipeline::Request {
            output: rezzer_pipeline::OutputKind::Markdown,
            output_dir: Some(out.clone()),
            generated_at: Some("2026-12-07T10:00:00Z".into()),
            ..rezzer_pipeline::Request::default()
        };
        if mode == "run_path" {
            p.run_path(&mbox, &req)
        } else {
            p.run_bytes("box.mbox", two_mail_mbox(), None, &req)
        };
        let md = std::fs::read_to_string(out.join("box.mbox.md")).unwrap();
        assert!(
            md.contains(rezzer_read_mail::MBOX_ELSEWHERE),
            "{mode}: {md}"
        );
        assert!(!md.contains("can't read this format"), "{mode}: {md}");
    }
    env.cmd()
        .arg("inspect")
        .arg(&mbox)
        .assert()
        .success()
        .stdout(predicate::str::contains("format: mbox\n"))
        .stdout(predicate::str::contains(format!(
            "reader: none ({})",
            rezzer_read_mail::MBOX_ELSEWHERE
        )));
    // Convert reads both mails.
    let out = env.path("out");
    env.cmd()
        .arg("convert")
        .arg(&mbox)
        .arg("-o")
        .arg(&out)
        .arg("--quiet")
        .assert()
        .success();
    assert_eq!(md_files(&out.join("mail")).len(), 2);
}

/// A HEIC picture sent as an attachment (as an iPhone sends it): Rezzer can't confirm the
/// type, so it is written (as `.bin`, a type Crystalline can't take) and listed for vision,
/// with a note. It is no attachment document.
#[test]
fn an_attached_heic_is_written_and_listed_for_vision() {
    let mut heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
    heic.resize(60, 1);
    let mail = String::from_utf8(mail_with_attached_gif())
        .unwrap()
        .replace(
            "image/gif; name=\"fish.gif\"",
            "image/heic; name=\"fish.heic\"",
        )
        .replace("filename=\"fish.gif\"", "filename=\"fish.heic\"")
        .replace(&base64_of(GIF), &base64_of(&heic));
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("fish.eml"), mail).unwrap();
    let out = env.path("out");
    env.cmd()
        .arg("convert")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .arg("--quiet")
        .assert()
        .success();
    let mails = md_files(&out.join("mail"));
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert!(!out.join("attachment").exists());
    let md = std::fs::read_to_string(&mails[0]).unwrap();
    let stem = mails[0].file_stem().unwrap().to_string_lossy().into_owned();
    let file = out
        .join("mail")
        .join(format!("{stem}.assets"))
        .join("mail-2.bin");
    assert_eq!(std::fs::read(&file).unwrap(), heic, "{md}");
    let row = md
        .lines()
        .skip_while(|l| *l != "### Pictures that need vision")
        .find(|l| l.starts_with("| mail-2 |"));
    assert!(row.is_some(), "{md}");
    assert!(md.contains("cannot confirm the type"), "{md}");
}

/// An SVG picture sent as an attachment: its bytes carry the SVG signature, so the pipeline
/// confirms the type and writes it as `.svg`. The mail reader uses the same rule: no note
/// that the type cannot be confirmed. No Crystalline import takes an SVG file, so it is named
/// in code, not linked. A HEIC attachment keeps its note (see above).
#[test]
fn an_attached_svg_is_confirmed_and_named_not_linked() {
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"><rect width=\"4\" height=\"4\"/></svg>";
    let mail = String::from_utf8(mail_with_attached_gif())
        .unwrap()
        .replace(
            "image/gif; name=\"fish.gif\"",
            "image/svg+xml; name=\"fish.svg\"",
        )
        .replace("filename=\"fish.gif\"", "filename=\"fish.svg\"")
        .replace(&base64_of(GIF), &base64_of(svg));
    let env = Env::new();
    let src = env.path("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("fish.eml"), mail).unwrap();
    let out = env.path("out");
    env.cmd()
        .arg("convert")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .arg("--quiet")
        .assert()
        .success();
    let mails = md_files(&out.join("mail"));
    assert_eq!(mails.len(), 1, "{mails:?}");
    let md = std::fs::read_to_string(&mails[0]).unwrap();
    let stem = mails[0].file_stem().unwrap().to_string_lossy().into_owned();
    let path = format!("{stem}.assets/mail-2.svg");
    assert_eq!(
        std::fs::read(out.join("mail").join(&path)).unwrap(),
        svg,
        "{md}"
    );
    assert!(!md.contains("cannot confirm the type"), "{md}");
    assert!(md.contains(&format!("`{path}`")), "{md}");
    assert!(!md.contains(&format!("]({path}")), "{md}");
}

/// An HTML page with a canonical link and a saved-from comment.
const SAVED_PAGE: &str = "<!-- saved from url=(0030)https://example.org/saved.html -->\n\
<html><head><link rel=\"canonical\" href=\"https://example.org/canonical\"></head>\n\
<body><p>Hello from the page.</p></body></html>\n";

/// A mail whose body is [`SAVED_PAGE`].
fn html_page_mail(subject: &str, id: &str) -> String {
    format!(
        "From: Anne <anne@example.org>\nTo: Bert <bert@example.org>\nSubject: {subject}\n\
         Date: Mon, 7 Dec 2026 09:30:00 +0000\nMessage-ID: <{id}@example.org>\n\
         MIME-Version: 1.0\nContent-Type: text/html; charset=utf-8\n\n{SAVED_PAGE}"
    )
}

/// Checks the mail documents of [`an_html_body_gives_no_page_keys_to_the_mail`]: no page key
/// in a frontmatter, no address the body does not show, and at least one body read as HTML.
fn assert_no_page_keys(name: &str, mails: &[PathBuf]) {
    assert!(!mails.is_empty(), "{name}");
    let mut bodies = 0;
    for m in mails {
        let md = std::fs::read_to_string(m).unwrap();
        let front = md.split("\n---\n").next().unwrap();
        for key in ["source_url:", "source_url_from:", "canonical_url:"] {
            assert!(!front.contains(key), "{name}: {key}\n{md}");
        }
        assert!(!md.contains("the whole page"), "{name}\n{md}");
        // The body does not show the addresses, so the Overview does not either.
        for line in [
            "Source address",
            "Canonical address",
            "example.org/saved.html",
        ] {
            assert!(!md.contains(line), "{name}: {line}\n{md}");
        }
        if md.contains("Main content: the whole body") {
            bodies += 1;
        }
    }
    assert!(bodies >= 1, "{name}: {mails:?}");
}

/// The Markdown files in `dir` and its folders.
fn md_below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(md_below(&path));
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
    out
}

/// A mail's frontmatter describes the mail: the page keys of an HTML body (where the page
/// was saved from, its canonical address) never go into it, and the Overview speaks of the
/// body, not of a page. This holds for an EML, an EMLX, an mbox, a Maildir and a forwarded mail. The
/// same page read on its own keeps its page keys and words.
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn an_html_body_gives_no_page_keys_to_the_mail() {
    let env = Env::new();
    let eml = html_page_mail("Page", "page");
    let forward = format!(
        "From: Bert <bert@example.org>\nTo: Cy <cy@example.org>\nSubject: Fwd: Page\n\
         Date: Mon, 7 Dec 2026 10:30:00 +0000\nMessage-ID: <fwd@example.org>\n\
         MIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"b\"\n\n--b\n\
         Content-Type: text/plain\n\nSee below.\n--b\nContent-Type: message/rfc822\n\n{}\n--b--\n",
        html_page_mail("Inner", "inner")
    );
    let mbox = format!(
        "From anne@example.org Mon Dec  7 09:30:00 2026\n{}\n",
        html_page_mail("Boxed", "boxed")
    );
    let emlx = format!("{}\n{eml}", eml.len());
    let files = [
        ("page.eml", eml.clone()),
        ("page.emlx", emlx),
        ("box.mbox", mbox),
        ("forward.eml", forward),
    ];
    for (name, text) in files {
        let src = env.path(name);
        std::fs::write(&src, text).unwrap();
        let out = env.path(&format!("out-{name}"));
        env.cmd()
            .arg("read")
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .assert()
            .success();
        assert_no_page_keys(name, &md_files(&out.join("mail")));
    }
    // A Maildir store, converted as a folder.
    let store = env.path("Store");
    for sub in ["cur", "new", "tmp"] {
        std::fs::create_dir_all(store.join(sub)).unwrap();
    }
    std::fs::write(store.join("cur/1.host:2,S"), &eml).unwrap();
    env.cmd()
        .args(["convert", "Store", "-o", "maildir-out", "--quiet"])
        .assert()
        .success();
    assert_no_page_keys("Maildir", &md_below(&env.path("maildir-out")));
    // The page on its own: its keys and its words.
    let page = env.path("page.html");
    std::fs::write(&page, SAVED_PAGE).unwrap();
    let out = env.cmd().arg("read").arg(&page).assert().success();
    let md = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(
        md.contains("source_url: \"https://example.org/saved.html\""),
        "{md}"
    );
    assert!(
        md.contains("canonical_url: \"https://example.org/canonical\""),
        "{md}"
    );
    assert!(md.contains("Main content: the whole page"), "{md}");
    assert!(
        md.contains("Source address: https://example.org/saved.html"),
        "{md}"
    );
    assert!(
        md.contains("Canonical address: https://example.org/canonical"),
        "{md}"
    );
}
