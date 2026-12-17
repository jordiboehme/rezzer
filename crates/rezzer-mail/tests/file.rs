// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One mail file given alone: converted into the layout of a store run, or read inline. Every
//! mail is built in code with example.org addresses.

use std::path::{Path, PathBuf};

use rezzer_mail::{
    ATTACHMENT_DIR, AttachmentFiles, DerivedBytes, FileReport, MAIL_DIR, MailError, MailOut,
    convert_file, read_derived, read_inline, read_mail, reads_for, refused_output_message,
};
use rezzer_model::{Block, Completeness, Registry, SectionKind, Severity};
use rezzer_pipeline::{Config, Folder, Pipeline, Request, Written};
use rezzer_read_mail::{DerivedKind, MessageContext, PartialError, PartialFiles, SourceFormat};

fn pipeline_with(set: impl FnOnce(&mut rezzer_limits::Limits)) -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    let mut config = Config {
        cache: false,
        ..Config::default()
    };
    set(&mut config.limits);
    Pipeline::new(config, registry)
}

fn pipeline() -> Pipeline {
    pipeline_with(|_| {})
}

fn request() -> Request {
    Request {
        generated_at: Some("2026-12-07T10:00:00Z".to_string()),
        ..Request::default()
    }
}

/// The head of a mail: From, To, Subject, Date, Message-ID and `more` header lines.
fn head(id: &str, subject: &str, more: &str) -> String {
    format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: {subject}\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <{id}>\r\n\
         {more}\
         MIME-Version: 1.0\r\n"
    )
}

/// A mail with a text body and the given text attachments (name, text), CRLF line ends.
fn mail(id: &str, attachments: &[(&str, &str)]) -> Vec<u8> {
    let mut text = head(id, "Quarterly notes", "");
    text.push_str(
        "Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Hello Bert, the notes are attached.\r\n",
    );
    for (name, body) in attachments {
        text.push_str(&format!(
            "--b1\r\n\
             Content-Type: text/plain; charset=utf-8; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\
             \r\n\
             {body}\r\n"
        ));
    }
    text.push_str("--b1--\r\n");
    text.into_bytes()
}

/// A mail with one binary attachment `name` of type `mime`, base64.
fn mail_with_file(id: &str, name: &str, mime: &str, bytes: &[u8]) -> Vec<u8> {
    let mut text = head(id, "A file", "");
    text.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"b\"\r\n\
         \r\n\
         --b\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         The file.\r\n\
         --b\r\n\
         Content-Type: {mime}; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\
         --b--\r\n",
        base64(bytes)
    ));
    text.into_bytes()
}

/// A mail `id` that forwards `inner` as `message/rfc822`, with a text body.
fn forwarding(id: &str, inner: &[u8]) -> Vec<u8> {
    let mut text = head(id, "Fwd: plans", "");
    text.push_str(
        "Content-Type: multipart/mixed; boundary=\"f\"\r\n\
         \r\n\
         --f\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         See the forwarded mail.\r\n\
         --f\r\n\
         Content-Type: message/rfc822\r\n\
         \r\n",
    );
    let mut bytes = text.into_bytes();
    bytes.extend_from_slice(inner);
    bytes.extend_from_slice(b"\r\n--f--\r\n");
    bytes
}

/// A mail `id` with the mail `inner` attached as `application/octet-stream` under `name`.
fn with_attached_mail(id: &str, name: &str, inner: &[u8]) -> Vec<u8> {
    let mut text = head(id, "Outer", "");
    text.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"o\"\r\n\
         \r\n\
         --o\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         See attached.\r\n\
         --o\r\n\
         Content-Type: application/octet-stream; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         \r\n"
    ));
    let mut bytes = text.into_bytes();
    bytes.extend_from_slice(inner);
    bytes.extend_from_slice(b"\r\n--o--\r\n");
    bytes
}

/// Base64 of `bytes`, in lines of 76 characters with CRLF ends.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    let mut lines = String::new();
    for line in out.as_bytes().chunks(76) {
        lines.push_str(std::str::from_utf8(line).unwrap());
        lines.push_str("\r\n");
    }
    lines
}

/// A ZIP of `(name, bytes)` members, stored.
fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in members {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// An `.emlx` file of `message` with the given Apple Mail flags in its property list.
fn emlx(message: &[u8], flags: u64) -> Vec<u8> {
    let mut file = format!("{}\n", message.len()).into_bytes();
    file.extend_from_slice(message);
    file.extend_from_slice(
        format!(
            "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict><key>flags</key>\
             <integer>{flags}</integer></dict></plist>\n"
        )
        .as_bytes(),
    );
    file
}

/// An mbox of `messages`, each after a dated separator line.
fn mbox_of(messages: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for m in messages {
        out.extend_from_slice(b"From anne@example.org Mon Dec  7 09:30:00 2026\n");
        out.extend_from_slice(m);
        out.extend_from_slice(b"\n");
    }
    out
}

fn write(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The lines of the leading `---` block.
fn frontmatter(markdown: &str) -> Vec<&str> {
    markdown
        .lines()
        .skip(1)
        .take_while(|l| *l != "---")
        .collect()
}

/// The frontmatter line that starts with `key`.
fn line<'a>(md: &'a str, key: &str) -> &'a str {
    frontmatter(md)
        .into_iter()
        .find(|l| l.starts_with(key))
        .unwrap_or_else(|| panic!("no {key} in {md}"))
}

/// Every file below `dir` with its bytes, sorted by relative path.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    // Rezzer names written files with `/` on every system.
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// The mail document of `report` in `out`.
fn mail_md(out: &Path, key: &str) -> String {
    text(&out.join(MAIL_DIR).join(format!("{key}.md")))
}

fn converted(p: &Pipeline, path: &Path, out: &Path) -> FileReport {
    convert_file(p, path, &request(), out).unwrap_or_else(|e| panic!("{e}"))
}

/// The targets of every `has_attachment`, `replies_to` and other wikilink of `md`.
fn links(md: &str) -> Vec<String> {
    md.split("[[")
        .skip(1)
        .filter_map(|s| s.split("]]").next())
        .map(|s| s.split('|').next().unwrap().to_string())
        .collect()
}

/// Asserts that every `has_attachment` target of every document below `out` is a file there.
fn every_part_link_has_a_target(out: &Path) {
    for (rel, bytes) in snapshot(out) {
        if !rel.ends_with(".md") {
            continue;
        }
        let md = String::from_utf8(bytes).unwrap();
        for l in md.lines().filter(|l| l.starts_with("- has_attachment [[")) {
            let target = &links(l)[0];
            let path = out.join(format!("{target}.md"));
            assert!(path.exists(), "{rel} links {target}, which is not there");
        }
    }
}

/// The section titles of a document body, in order.
fn section_titles(blocks: &[Block]) -> Vec<String> {
    blocks
        .iter()
        .filter_map(|b| match b {
            Block::Section {
                kind: SectionKind::Part,
                title: Some(t),
                ..
            } => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn pipeline_case_writes_the_store_layout() {
    let dir = tempfile::tempdir().unwrap();
    let message = mail("store@example.org", &[("notes.txt", "Q4 went well.")]);
    let path = write(&dir.path().join("in/note.eml"), &message);
    let out = dir.path().join("out");
    let p = pipeline();
    let report = converted(&p, &path, &out);
    assert_eq!(report.message, None);
    assert_eq!(report.completeness, Completeness::Complete);
    let key = report.mail.clone();
    assert!(!key.is_empty());
    assert_eq!(report.mails, vec![key.clone()]);
    let md = mail_md(&out, &key);
    assert!(md.contains("Hello Bert"), "{md}");
    assert_eq!(
        line(&md, "source_size:"),
        format!("source_size: {}", message.len())
    );
    let attachment = links(&md)
        .into_iter()
        .find(|l| l.starts_with("attachment/"))
        .unwrap_or_else(|| panic!("no attachment link in {md}"));
    let att = text(&out.join(format!("{attachment}.md")));
    assert!(att.contains("Q4 went well."), "{att}");
    assert_eq!(
        line(&att, "attachment_names:"),
        "attachment_names: [\"notes.txt\"]"
    );
    assert!(
        line(&att, "resource:").starts_with("resource: \"attachment:"),
        "{att}"
    );
    // The report names every file relative to the output folder.
    let paths: Vec<&str> = report.written.iter().map(|w| w.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![format!("{MAIL_DIR}/{key}.md"), format!("{attachment}.md")]
    );
    assert_eq!(report.losses, 0);
    // The file's own facts never reach the documents.
    assert!(!md.contains("note.eml") && !md.contains("in/"), "{md}");
    // Converted again, nothing changes: no state is kept between calls.
    let before = snapshot(&out);
    let again = converted(&p, &path, &out);
    assert!(
        again
            .written
            .iter()
            .all(|w| w.written == Written::Unchanged),
        "{:?}",
        again.written
    );
    assert_eq!(snapshot(&out), before);
}

#[test]
fn saved_mail_with_a_from_line_converts() {
    let dir = tempfile::tempdir().unwrap();
    let message = mail("saved@example.org", &[]);
    let path = write(&dir.path().join("saved.eml"), &mbox_of(&[&message]));
    let p = pipeline();
    // The key of the same mail read from an `.eml`.
    let eml = write(&dir.path().join("plain.eml"), &message);
    let eml_out = dir.path().join("eml-out");
    let key = converted(&p, &eml, &eml_out).mail;
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    assert_eq!(report.message, None);
    assert_eq!(report.mails, vec![key.clone()]);
    let names: Vec<String> = snapshot(&out).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, vec![format!("{MAIL_DIR}/{key}.md")]);
    let md = mail_md(&out, &key);
    assert!(md.contains("Hello Bert"), "{md}");
    assert!(frontmatter(&md).iter().any(|l| l.contains("mbox")), "{md}");
    // Inline: the mail.
    let inline = read_inline(&p, &path, &request(), false);
    assert_eq!(inline.message, None);
    let doc = inline.document.as_ref().unwrap();
    assert_eq!(doc.facets.mail.as_ref().unwrap().key, key);
    assert!(inline.markdown_pages.concat().contains("Hello Bert"));
}

#[test]
fn an_mbox_file_writes_every_mail_once() {
    let dir = tempfile::tempdir().unwrap();
    let first = mail("one@example.org", &[]);
    let second = mail("two@example.org", &[("t.txt", "Two.")]);
    let path = write(
        &dir.path().join("saved.mbox"),
        &mbox_of(&[&first, &second, &first]),
    );
    let p = pipeline();
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    assert_eq!(report.mails.len(), 2, "{report:?}");
    for key in &report.mails {
        assert!(out.join(MAIL_DIR).join(format!("{key}.md")).exists());
    }
    // The third message is a copy of the first: said, not written twice.
    let message = report.message.clone().unwrap_or_default();
    assert!(
        message.contains("message 3") && message.contains(&report.mails[0]),
        "{message}"
    );
    every_part_link_has_a_target(&out);
    // Inline, a mailbox of more than one mail is to be converted.
    let inline = read_inline(&p, &path, &request(), true);
    assert_eq!(inline.completeness, Completeness::Failed);
    let shown = path.display().to_string();
    assert_eq!(
        inline.message.as_deref(),
        Some(
            format!(
                "{shown} is an mbox mailbox with 3 mails: convert it with rezzer convert \
                 {shown} -o <dir>"
            )
            .as_str()
        )
    );
}

#[test]
fn reply_in_a_second_output_links_by_key() {
    let dir = tempfile::tempdir().unwrap();
    let original = mail("orig@example.org", &[]);
    let mut reply = head(
        "reply@example.org",
        "Re: Quarterly notes",
        "In-Reply-To: <orig@example.org>\r\nReferences: <orig@example.org>\r\n",
    );
    reply.push_str("Content-Type: text/plain\r\n\r\nThanks, Anne.\r\n");
    let original = write(&dir.path().join("a/orig.eml"), &original);
    let reply = write(&dir.path().join("b/reply.eml"), reply.as_bytes());
    let p = pipeline();
    let out_a = dir.path().join("out-a");
    let out_b = dir.path().join("out-b");
    let orig_key = converted(&p, &original, &out_a).mail;
    let before = snapshot(&out_a);
    let reply_report = converted(&p, &reply, &out_b);
    let md = mail_md(&out_b, &reply_report.mail);
    assert!(
        md.contains(&format!("- replies_to [[mail/{orig_key}]]")),
        "{md}"
    );
    assert_eq!(snapshot(&out_a), before, "out-a was touched");
    assert!(!out_b.join(MAIL_DIR).join(format!("{orig_key}.md")).exists());
}

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn folder_from_the_maildir_layout() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("box@example.org", &[]);
    // A Maildir needs `cur/`, `new/` and `tmp/`.
    std::fs::create_dir_all(dir.path().join("Archive/new")).unwrap();
    std::fs::create_dir_all(dir.path().join("Archive/tmp")).unwrap();
    let in_box = write(
        &dir.path().join("Archive/cur/1700000000.M1P2.host:2,S"),
        &message,
    );
    let out = dir.path().join("out");
    let key = converted(&p, &in_box, &out).mail;
    let md = mail_md(&out, &key);
    assert_eq!(line(&md, "mail_folders:"), "mail_folders: [\"Archive\"]");
    assert!(md.contains("folder-archive"), "{md}");
    assert!(md.contains("maildir"), "{md}");
    // A mailbox of another role: received, never sent.
    let tags = line(&md, "tags:");
    assert!(
        tags.contains("\"received\"") && !tags.contains("\"sent\""),
        "{tags}"
    );
    // A loose file shows no folder.
    let loose = write(&dir.path().join("loose/note.eml"), &message);
    let loose_out = dir.path().join("loose-out");
    converted(&p, &loose, &loose_out);
    let md = mail_md(&loose_out, &key);
    assert!(
        !frontmatter(&md)
            .iter()
            .any(|l| l.starts_with("mail_folders:")),
        "{md}"
    );
    assert!(!md.contains("folder-"), "{md}");
    // `cur/` without `new/` is no Maildir.
    let half = write(&dir.path().join("Half/cur/1.eml"), &message);
    let half_out = dir.path().join("half-out");
    converted(&p, &half, &half_out);
    let md = mail_md(&half_out, &key);
    assert!(!md.contains("mail_folders:"), "{md}");
    // Nor are `cur/` and `new/` without `tmp/`: a project can have them.
    std::fs::create_dir_all(dir.path().join("Proj/new")).unwrap();
    let proj = write(&dir.path().join("Proj/cur/1.eml"), &message);
    let proj_out = dir.path().join("proj-out");
    converted(&p, &proj, &proj_out);
    let md = mail_md(&proj_out, &key);
    assert!(!md.contains("mail_folders:"), "{md}");
}

#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn folder_from_a_maildirpp_and_an_apple_layout() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("layout@example.org", &[]);
    for sub in [
        "Maildir/cur",
        "Maildir/new",
        "Maildir/tmp",
        "Maildir/.Archive.2019/new",
        "Maildir/.Archive.2019/tmp",
        "Maildir/.Sent/new",
        "Maildir/.Sent/tmp",
    ] {
        std::fs::create_dir_all(dir.path().join(sub)).unwrap();
    }
    let archived = write(
        &dir.path().join("Maildir/.Archive.2019/cur/1.host:2,S"),
        &message,
    );
    let out = dir.path().join("out");
    let key = converted(&p, &archived, &out).mail;
    let md = mail_md(&out, &key);
    assert_eq!(
        line(&md, "mail_folders:"),
        "mail_folders: [\"Archive/2019\"]"
    );
    assert!(!line(&md, "tags:").contains("\"sent\""), "{md}");
    // The Sent mailbox gives the role: sent.
    let sent = write(&dir.path().join("Maildir/.Sent/cur/2.host:2,S"), &message);
    let sent_out = dir.path().join("sent-out");
    converted(&p, &sent, &sent_out);
    let md = mail_md(&sent_out, &key);
    assert_eq!(line(&md, "mail_folders:"), "mail_folders: [\"Sent\"]");
    let tags = line(&md, "tags:");
    assert!(
        tags.contains("\"sent\"") && !tags.contains("\"received\""),
        "{tags}"
    );
    // The Maildir++ root itself is INBOX.
    let inbox = write(&dir.path().join("Maildir/new/3.host"), &message);
    let inbox_out = dir.path().join("inbox-out");
    converted(&p, &inbox, &inbox_out);
    let md = mail_md(&inbox_out, &key);
    assert_eq!(line(&md, "mail_folders:"), "mail_folders: [\"INBOX\"]");
    // Apple Mail: `<name>.mbox/Messages/<n>.emlx`, also below `<uuid>/Data/<d>/`.
    let apple = write(
        &dir.path().join("V10/Box.mbox/Messages/7.emlx"),
        &emlx(&message, 1),
    );
    let apple_out = dir.path().join("apple-out");
    converted(&p, &apple, &apple_out);
    let md = mail_md(&apple_out, &key);
    assert_eq!(line(&md, "mail_folders:"), "mail_folders: [\"Box\"]");
    let deep = write(
        &dir.path()
            .join("V10/Deep.mbox/1A2B3C4D-0000-1111-2222-333344445555/Data/3/Messages/8.emlx"),
        &emlx(&message, 1),
    );
    let deep_out = dir.path().join("deep-out");
    converted(&p, &deep, &deep_out);
    let md = mail_md(&deep_out, &key);
    assert_eq!(line(&md, "mail_folders:"), "mail_folders: [\"Deep\"]");
}

/// A mail whose part 2 Apple Mail keeps outside the file (`X-Apple-Content-Length`, no body).
fn partial_message(id: &str, declared: usize) -> Vec<u8> {
    let mut text = head(id, "Big notes", "");
    text.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"P\"\r\n\
         \r\n\
         --P\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         The notes are outside.\r\n\
         --P\r\n\
         Content-Type: text/plain; name=\"big.txt\"\r\n\
         Content-Transfer-Encoding: 7bit\r\n\
         Content-Disposition: attachment; filename=\"big.txt\"\r\n\
         X-Apple-Content-Length: {declared}\r\n\
         \r\n\
         \r\n\
         --P--\r\n"
    ));
    text.into_bytes()
}

const PARTIAL_TEXT: &str = "The big notes, kept by Apple Mail.";

#[test]
fn partial_emlx_reads_its_attachment_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = partial_message("partial@example.org", PARTIAL_TEXT.len() + 2);
    let path = write(
        &dir.path().join("Box.mbox/Messages/7.partial.emlx"),
        &emlx(&message, 1),
    );
    write(
        &dir.path().join("Box.mbox/Attachments/7/2/big.txt"),
        PARTIAL_TEXT.as_bytes(),
    );
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    assert!(!md.contains("are missing"), "{md}");
    let target = links(&md)
        .into_iter()
        .find(|l| l.starts_with("attachment/"))
        .unwrap_or_else(|| panic!("no attachment in {md}"));
    let att = text(&out.join(format!("{target}.md")));
    assert!(att.contains(PARTIAL_TEXT), "{att}");
    assert_eq!(
        line(&att, "attachment_names:"),
        "attachment_names: [\"big.txt\"]"
    );
    // Inline the same.
    let inline = read_inline(&p, &path, &request(), true);
    assert!(inline.markdown_pages.concat().contains(PARTIAL_TEXT));
}

#[test]
fn partial_emlx_without_one_clear_file_names_the_part() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = partial_message("unclear@example.org", PARTIAL_TEXT.len() + 2);
    let path = write(
        &dir.path().join("Box.mbox/Messages/9.partial.emlx"),
        &emlx(&message, 1),
    );
    // Two files: which one is the part is not known.
    write(&dir.path().join("Box.mbox/Attachments/9/2/a.txt"), b"A");
    write(&dir.path().join("Box.mbox/Attachments/9/2/b.txt"), b"B");
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    assert!(md.contains("are missing: there are 2 files"), "{md}");
    assert!(
        !links(&md).iter().any(|l| l.starts_with("attachment/")),
        "{md}"
    );
    // A symlink in the part folder is never followed.
    #[cfg(unix)]
    symlink_in_the_part_folder(&p, dir.path(), &out);
}

#[cfg(unix)]
fn symlink_in_the_part_folder(p: &Pipeline, dir: &Path, out: &Path) {
    let secret = write(&dir.join("secret.txt"), PARTIAL_TEXT.as_bytes());
    let path = write(
        &dir.join("Box.mbox/Messages/10.partial.emlx"),
        &emlx(
            &partial_message("link@example.org", PARTIAL_TEXT.len() + 2),
            1,
        ),
    );
    std::fs::create_dir_all(dir.join("Box.mbox/Attachments/10/2")).unwrap();
    std::os::unix::fs::symlink(&secret, dir.join("Box.mbox/Attachments/10/2/big.txt")).unwrap();
    let report = converted(p, &path, out);
    let md = mail_md(out, &report.mail);
    assert!(md.contains("there is no regular file"), "{md}");
    assert!(!md.contains(PARTIAL_TEXT), "{md}");
}

#[test]
fn forward_in_a_partial_emlx_reads_its_attachment_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let inner = partial_message("inner-partial@example.org", PARTIAL_TEXT.len() + 2);
    let outer = forwarding("outer-partial@example.org", &inner);
    let path = write(
        &dir.path().join("Box.mbox/Messages/11.partial.emlx"),
        &emlx(&outer, 1),
    );
    // The forward is part 2; its own part 2 is 2.2 in the outer mail.
    write(
        &dir.path().join("Box.mbox/Attachments/11/2.2/big.txt"),
        PARTIAL_TEXT.as_bytes(),
    );
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    let forward = links(&md)
        .into_iter()
        .find(|l| l.starts_with("mail/"))
        .unwrap_or_else(|| panic!("no forward in {md}"));
    let fwd = text(&out.join(format!("{forward}.md")));
    assert!(!fwd.contains("are missing"), "{fwd}");
    let target = links(&fwd)
        .into_iter()
        .find(|l| l.starts_with("attachment/"))
        .unwrap_or_else(|| panic!("no attachment in {fwd}"));
    assert!(text(&out.join(format!("{target}.md"))).contains(PARTIAL_TEXT));
    every_part_link_has_a_target(&out);
    // Inline the same.
    let inline = read_inline(&p, &path, &request(), true);
    let all = inline.markdown_pages.concat();
    assert!(all.contains(PARTIAL_TEXT), "{all}");
}

#[test]
fn inline_read_appends_attachments_as_sections() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let inner = mail("inner@example.org", &[("plan.txt", "The plan.")]);
    let zip = zip_of(&[(".hidden/a.txt", b"hidden"), ("b.txt", b"Beta.")]);
    // Notes, a ZIP and a forward.
    let mut message = head("inline@example.org", "Three parts", "");
    message.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"m\"\r\n\
         \r\n\
         --m\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         Three parts follow.\r\n\
         --m\r\n\
         Content-Type: text/plain; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
         \r\n\
         Q4 went well.\r\n\
         --m\r\n\
         Content-Type: application/zip; name=\"pack.zip\"\r\n\
         Content-Disposition: attachment; filename=\"pack.zip\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\
         --m\r\n\
         Content-Type: message/rfc822\r\n\
         \r\n",
        base64(&zip)
    ));
    let mut bytes = message.into_bytes();
    bytes.extend_from_slice(&inner);
    bytes.extend_from_slice(b"\r\n--m--\r\n");
    let path = write(&dir.path().join("three.eml"), &bytes);
    let result = read_inline(&p, &path, &request(), true);
    assert_eq!(result.message, None);
    let doc = result.document.as_ref().unwrap();
    assert_eq!(
        section_titles(&doc.body),
        vec![
            "Attachment: notes.txt".to_string(),
            "Attachment: pack.zip".to_string(),
            "Forwarded mail: Quarterly notes".to_string(),
        ]
    );
    // The sections come after the mail's own body.
    let first = doc
        .body
        .iter()
        .position(|b| matches!(b, Block::Section { .. }))
        .unwrap();
    assert!(
        doc.body[first..]
            .iter()
            .all(|b| matches!(b, Block::Section { .. })),
        "{:#?}",
        doc.body
    );
    let all = result.markdown_pages.concat();
    for needle in [
        "Three parts follow.",
        "Q4 went well.",
        "b.txt",
        "Hello Bert",
    ] {
        assert!(all.contains(needle), "{needle} in {all}");
    }
    // The forward's own attachment is a section inside its section.
    let Block::Section { blocks, .. } = doc.body.last().unwrap() else {
        unreachable!()
    };
    assert_eq!(
        section_titles(blocks),
        vec!["Attachment: plan.txt".to_string()]
    );
    // The ZIP's own loss keeps its place, under the attachment's name.
    let hidden = doc
        .losses
        .iter()
        .find(|l| l.what.contains(".hidden/a.txt"))
        .unwrap_or_else(|| panic!("{:#?}", doc.losses));
    assert!(
        hidden.location.starts_with("attachment pack.zip: "),
        "{}",
        hidden.location
    );
    // The members are not read inline: said.
    assert!(
        doc.losses
            .iter()
            .any(|l| l.location == "attachment pack.zip: members"
                && l.what.contains("not read in an inline read")),
        "{:#?}",
        doc.losses
    );
}

#[test]
fn inline_part_assets_get_their_prefix() {
    // A forwarded mail with a picture in its body: the picture is an asset of its section.
    let mut inner = head("pictured@example.org", "A chart", "");
    inner.push_str(
        "Content-Type: multipart/mixed; boundary=\"MIX\"\r\n\
         \r\n\
         --MIX\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Before the picture.\r\n\
         --MIX\r\n\
         Content-Type: image/png; name=\"chart.png\"\r\n\
         Content-Disposition: inline; filename=\"chart.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         iVBORw0KGgo=\r\n\
         --MIX--\r\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let path = write(
        &dir.path().join("pictured.eml"),
        &forwarding("holds-picture@example.org", inner.as_bytes()),
    );
    let result = read_inline(&p, &path, &request(), true);
    let doc = result.document.as_ref().unwrap();
    assert_eq!(
        section_titles(&doc.body),
        vec!["Forwarded mail: A chart".to_string()]
    );
    let ids: Vec<&str> = doc.assets.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, vec!["att1-mail-2"]);
    let Block::Section { blocks, .. } = doc.body.last().unwrap() else {
        unreachable!()
    };
    assert!(
        blocks
            .iter()
            .any(|b| matches!(b, Block::Media { asset, .. } if asset == "att1-mail-2")),
        "{blocks:#?}"
    );
}

#[test]
fn inline_read_without_merge_is_the_mail_alone() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("alone@example.org", &[("notes.txt", "Q4 went well.")]);
    let path = write(&dir.path().join("alone.eml"), &message);
    let result = read_inline(&p, &path, &request(), false);
    assert_eq!(result.message, None);
    let doc = result.document.as_ref().unwrap();
    assert!(section_titles(&doc.body).is_empty(), "{:#?}", doc.body);
    assert!(!result.markdown_pages.concat().contains("Q4 went well."));
    // It is what read_mail gives inline.
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let direct = read_mail(&p, "alone.eml", message, &ctx, &request(), None);
    assert_eq!(result.markdown_pages, direct.result.markdown_pages);
    // With the merge, the attachment is there.
    let merged = read_inline(&p, &path, &request(), true);
    assert!(merged.markdown_pages.concat().contains("Q4 went well."));
}

#[test]
fn output_named_mail_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let path = write(
        &dir.path().join("note.eml"),
        &mail("refuse@example.org", &[]),
    );
    for name in [
        "mail",
        "MAIL",
        "out/mail/",
        "Attachment",
        "out/attachment",
        "out/mail/sub/..",
        "out/mail/.",
    ] {
        let output = dir.path().join(name);
        let got = convert_file(&p, &path, &request(), &output);
        let shown = output.display().to_string();
        assert_eq!(
            got.err(),
            Some(MailError::OutputName(refused_output_message(&shown))),
            "{name}"
        );
        assert!(!output.exists(), "{name} was made");
    }
    assert!(!dir.path().join("out").exists());
    // A name that only holds the word is fine.
    let fine = dir.path().join("mail-out");
    assert!(convert_file(&p, &path, &request(), &fine).is_ok());
}

#[test]
fn a_symlink_or_a_non_mail_is_not_converted() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let out = dir.path().join("out");
    #[cfg(unix)]
    {
        let real = write(&dir.path().join("real.eml"), &mail("real@example.org", &[]));
        let link = dir.path().join("link.eml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let got = convert_file(&p, &link, &request(), &out);
        assert!(
            matches!(&got, Err(MailError::Source(m)) if m.contains("symlink")),
            "{got:?}"
        );
    }
    let text_file = write(&dir.path().join("notes.txt"), b"Just notes.\n");
    let got = convert_file(&p, &text_file, &request(), &out);
    assert!(
        matches!(&got, Err(MailError::Source(m)) if m.contains("not a mail")),
        "{got:?}"
    );
    let inline = read_inline(&p, &text_file, &request(), true);
    assert_eq!(inline.completeness, Completeness::Failed);
    assert!(inline.document.is_none());
}

/// Carry 5: an `.emlx` is the framed message only; a flag change writes nothing new, and the
/// hash is the message's, the same as the `.eml` of it.
#[test]
fn an_emlx_flag_change_keeps_the_mail_document() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("flags@example.org", &[("notes.txt", "Q4 went well.")]);
    let eml = write(&dir.path().join("flags.eml"), &message);
    let eml_out = dir.path().join("eml-out");
    let key = converted(&p, &eml, &eml_out).mail;
    let path = write(
        &dir.path().join("Box.mbox/Messages/5.emlx"),
        &emlx(&message, 1),
    );
    let out = dir.path().join("out");
    assert_eq!(converted(&p, &path, &out).mail, key);
    let md = mail_md(&out, &key);
    let eml_md = mail_md(&eml_out, &key);
    for k in ["source_sha256:", "source_size:"] {
        assert_eq!(line(&md, k), line(&eml_md, k));
    }
    write(&path, &emlx(&message, 2));
    let again = converted(&p, &path, &out);
    assert!(
        again
            .written
            .iter()
            .all(|w| w.written == Written::Unchanged),
        "{:?}",
        again.written
    );
}

/// Carry 2: a mail inside a ZIP that carries the outer mail's key is not derived; the outer
/// mail's document stays the outer mail's.
#[test]
fn a_zip_member_with_the_outer_key_is_not_derived() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let copy = mail("loop@example.org", &[]);
    let zip = zip_of(&[("copy.eml", &copy), ("b.txt", b"Beta.")]);
    let path = write(
        &dir.path().join("loop.eml"),
        &mail_with_file("loop@example.org", "pack.zip", "application/zip", &zip),
    );
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    assert!(
        md.contains("The file."),
        "the outer mail was replaced: {md}"
    );
    assert!(!md.contains("Hello Bert"), "{md}");
    let zip_target = links(&md)
        .into_iter()
        .find(|l| l.starts_with("attachment/"))
        .unwrap();
    let zip_md = text(&out.join(format!("{zip_target}.md")));
    assert!(!zip_md.contains("[[mail/"), "{zip_md}");
    assert!(
        zip_md.contains("is a mail with the key") && zip_md.contains("copy.eml"),
        "{zip_md}"
    );
    // Review finding 4: the member is kept, as a plain attachment without mail identity.
    let copy_md = links(&zip_md)
        .into_iter()
        .filter(|l| l.starts_with("attachment/"))
        .map(|l| text(&out.join(format!("{l}.md"))))
        .find(|md| md.contains("Hello Bert"))
        .unwrap_or_else(|| panic!("the member is not kept: {zip_md}"));
    assert!(
        line(&copy_md, "resource:").contains("attachment:"),
        "{copy_md}"
    );
    for key in ["mail_key:", "mail_id:", "mail_thread:"] {
        assert!(
            !frontmatter(&copy_md).iter().any(|l| l.starts_with(key)),
            "{copy_md}"
        );
    }
    assert_eq!(
        line(&copy_md, "attachment_names:"),
        "attachment_names: [\"copy.eml\"]"
    );
    assert_ne!(report.completeness, Completeness::Complete);
    every_part_link_has_a_target(&out);
}

/// Carry 2: the chain reaches through a forward: a mail attached to a forward that carries the
/// key of the outermost mail is not derived.
#[test]
fn a_mail_with_the_key_of_an_outer_mail_is_not_derived() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let copy = mail("top@example.org", &[]);
    let middle = with_attached_mail("middle@example.org", "copy.eml", &copy);
    let top = forwarding("top@example.org", &middle);
    let path = write(&dir.path().join("top.eml"), &top);
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    assert!(md.contains("See the forwarded mail."), "{md}");
    let middle_target = links(&md)
        .into_iter()
        .find(|l| l.starts_with("mail/"))
        .unwrap();
    let middle_md = text(&out.join(format!("{middle_target}.md")));
    assert!(
        middle_md.contains("the key of a mail this mail lies in")
            && middle_md.contains("kept as a plain attachment")
            && middle_md.contains("not written as a mail of its own"),
        "{middle_md}"
    );
    // Ruled concern 4: the attached copy is kept as a plain attachment, without mail identity.
    let copy_md = links(&middle_md)
        .into_iter()
        .filter(|l| l.starts_with("attachment/"))
        .map(|l| text(&out.join(format!("{l}.md"))))
        .find(|md| md.contains("Hello Bert"))
        .unwrap_or_else(|| panic!("the attached copy is not kept: {middle_md}"));
    assert!(
        line(&copy_md, "resource:").contains("attachment:"),
        "{copy_md}"
    );
    for key in ["mail_key:", "mail_id:", "mail_thread:"] {
        assert!(
            !frontmatter(&copy_md).iter().any(|l| l.starts_with(key)),
            "{copy_md}"
        );
    }
    every_part_link_has_a_target(&out);
}

/// Carry 3: hidden ZIP members follow the request.
#[test]
fn hidden_zip_members_follow_the_request() {
    let p = pipeline();
    let zip = zip_of(&[(".secret/a.txt", b"Hidden notes."), ("b.txt", b"Beta.")]);
    let message = mail_with_file("hidden@example.org", "pack.zip", "application/zip", &zip);
    for include_hidden in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir.path().join("hidden.eml"), &message);
        let out = dir.path().join("out");
        let req = Request {
            include_hidden,
            ..request()
        };
        convert_file(&p, &path, &req, &out).unwrap();
        let all: String = snapshot(&out)
            .into_iter()
            .map(|(_, b)| String::from_utf8_lossy(&b).to_string())
            .collect();
        assert_eq!(all.contains("Hidden notes."), include_hidden, "{all}");
        assert!(all.contains("Beta."));
    }
}

/// Carry 4: every name the same bytes come under: twice in one mail (only the mail facts have
/// the second), and once more inside a ZIP of the same mail.
#[test]
fn an_attachment_lists_every_name_it_came_under() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let same = "Same notes.";
    let zip = zip_of(&[("d.txt", same.as_bytes())]);
    let mut message = head("names@example.org", "Names", "");
    message.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"n\"\r\n\
         \r\n\
         --n\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         Names.\r\n\
         --n\r\n\
         Content-Type: application/zip; name=\"pack.zip\"\r\n\
         Content-Disposition: attachment; filename=\"pack.zip\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\
         --n\r\n\
         Content-Type: text/plain; name=\"b.txt\"\r\n\
         Content-Disposition: attachment; filename=\"b.txt\"\r\n\
         \r\n\
         {same}\r\n\
         --n\r\n\
         Content-Type: text/plain; name=\"a.txt\"\r\n\
         Content-Disposition: attachment; filename=\"a.txt\"\r\n\
         \r\n\
         {same}\r\n\
         --n--\r\n",
        base64(&zip)
    ));
    let path = write(&dir.path().join("names.eml"), message.as_bytes());
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let docs: Vec<String> = snapshot(&out)
        .into_iter()
        .filter(|(n, _)| n.starts_with(ATTACHMENT_DIR))
        .map(|(_, b)| String::from_utf8(b).unwrap())
        .filter(|md| md.contains(same) && !md.contains("pack.zip"))
        .collect();
    assert_eq!(docs.len(), 1, "{docs:#?}");
    assert_eq!(
        line(&docs[0], "attachment_names:"),
        "attachment_names: [\"a.txt\", \"b.txt\", \"d.txt\"]"
    );
    // Each path once in the report.
    let mut paths: Vec<&str> = report.written.iter().map(|w| w.path.as_str()).collect();
    let n = paths.len();
    paths.dedup();
    assert_eq!(paths.len(), n);
}

/// Carry 9: nothing deeper than the depth limit is derived, and every link keeps a target.
#[test]
fn convert_keeps_to_the_depth_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline_with(|l| l.max_container_depth = 1);
    let deepest = mail("level2@example.org", &[("deep.txt", "Deep.")]);
    let middle = forwarding("level1@example.org", &deepest);
    let top = forwarding("level0@example.org", &middle);
    let path = write(&dir.path().join("deep.eml"), &top);
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let mails = snapshot(&out)
        .into_iter()
        .filter(|(n, _)| n.starts_with(MAIL_DIR))
        .count();
    assert_eq!(mails, 2, "{:?}", report.written);
    assert!(
        !snapshot(&out)
            .iter()
            .any(|(_, b)| { String::from_utf8_lossy(b).contains("Deep.") })
    );
    every_part_link_has_a_target(&out);
}

/// Carry 1: a derived part that is not read still leaves a target for its link: a failed
/// document at its key that names why, unless a document is there already.
#[test]
fn a_part_not_read_leaves_a_failed_document_at_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let message = mail("stub@example.org", &[("notes.txt", "Q4 went well.")]);
    let mut done = read_mail(&p, "stub.eml", message, &ctx, &request(), Some(&out));
    let mut d = done.derived.remove(0);
    let key = d.key.clone();
    let sha = d.sha256.clone();
    d.bytes = DerivedBytes::Memory(b"Other bytes.".to_vec());
    let got = read_derived(&p, d, &[], &request(), &out);
    assert_eq!(got.result.completeness, Completeness::Failed);
    let message = got.result.message.clone().unwrap();
    assert!(
        message.contains("changed since its mail was read"),
        "{message}"
    );
    let path = dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md"));
    assert_eq!(got.result.main_file.as_deref(), Some(path.as_path()));
    let md = text(&path);
    assert!(md.contains("changed since its mail was read"), "{md}");
    assert_eq!(
        line(&md, "resource:"),
        format!("resource: \"attachment:{sha}\"")
    );
    assert_eq!(
        line(&md, "attachment_names:"),
        "attachment_names: [\"notes.txt\"]"
    );
    let doc = got.result.document.as_ref().unwrap();
    assert!(doc.losses.iter().any(|l| l.severity == Severity::Error));
    // A document already at the key is kept.
    let message = mail("stub2@example.org", &[("notes.txt", "Kept notes.")]);
    let mut done = read_mail(&p, "stub2.eml", message, &ctx, &request(), Some(&out));
    let good = done.derived.remove(0);
    let mut bad = rezzer_mail::Derived {
        bytes: DerivedBytes::Memory(b"Not these.".to_vec()),
        ..clone_derived(&good)
    };
    bad.more_names.clear();
    let key = good.key.clone();
    assert!(
        read_derived(&p, good, &[], &request(), &out)
            .result
            .message
            .is_none()
    );
    let path = dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md"));
    let before = text(&path);
    let got = read_derived(&p, bad, &[], &request(), &out);
    assert!(
        got.result
            .message
            .as_deref()
            .is_some_and(|m| m.contains("is there already and is kept")),
        "{:?}",
        got.result.message
    );
    assert_eq!(text(&path), before);
    // A forward past the depth limit: a failed mail document at its key.
    let inner = mail("too-deep@example.org", &[]);
    let mut done = read_mail(
        &p,
        "fwd.eml",
        forwarding("holder@example.org", &inner),
        &ctx,
        &request(),
        Some(&out),
    );
    let mut fwd = done.derived.remove(0);
    assert_eq!(fwd.kind, DerivedKind::Forward);
    fwd.depth = p.config().limits.max_container_depth + 1;
    let fwd_key = fwd.key.clone();
    let got = read_derived(&p, fwd, &[], &request(), &out);
    assert_eq!(got.result.completeness, Completeness::Failed);
    let md = text(&dir.path().join(MAIL_DIR).join(format!("{fwd_key}.md")));
    assert!(md.contains("past the limit"), "{md}");
}

/// A copy of `d` (Derived is not Clone: its bytes may be a spill file).
fn clone_derived(d: &rezzer_mail::Derived) -> rezzer_mail::Derived {
    rezzer_mail::Derived {
        kind: d.kind,
        key: d.key.clone(),
        name: d.name.clone(),
        more_names: d.more_names.clone(),
        mime: d.mime.clone(),
        mail_format: d.mail_format,
        sha256: d.sha256.clone(),
        size: d.size,
        bytes: match &d.bytes {
            DerivedBytes::Memory(b) => DerivedBytes::Memory(b.clone()),
            DerivedBytes::Spilled { .. } => unreachable!(),
        },
        depth: d.depth,
        part: d.part.clone(),
        chain: d.chain.clone(),
    }
}

/// A mail document whose path is held by a file Rezzer did not write: nothing of the mail is
/// written, and the call says so.
#[test]
fn a_held_mail_document_stops_the_mail() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("held@example.org", &[("notes.txt", "Q4 went well.")]);
    let path = write(&dir.path().join("held.eml"), &message);
    let key = converted(&p, &path, &dir.path().join("first")).mail;
    let out = dir.path().join("out");
    let foreign = write(
        &out.join(MAIL_DIR).join(format!("{key}.md")),
        b"My own notes, not Rezzer's.\n",
    );
    let got = convert_file(&p, &path, &request(), &out);
    assert!(
        matches!(&got, Err(MailError::Write(m)) if m.contains(&format!("{MAIL_DIR}/{key}.md"))
            && m.contains("is not written")),
        "{got:?}"
    );
    assert_eq!(text(&foreign), "My own notes, not Rezzer's.\n");
    assert!(
        !out.join(ATTACHMENT_DIR).exists(),
        "parts of a held mail were written"
    );
}

/// The account's addresses come from the request (or the config): they decide the direction of
/// a loose mail, which has no mailbox role.
#[test]
fn account_addresses_come_from_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let path = write(
        &dir.path().join("loose.eml"),
        &mail("account@example.org", &[]),
    );
    let none = dir.path().join("none");
    let key = converted(&p, &path, &none).mail;
    let tags = mail_md(&none, &key);
    assert!(!line(&tags, "tags:").contains("\"received\""), "{tags}");
    let given = dir.path().join("given");
    let req = Request {
        account_addresses: Some(vec!["bert@example.org".to_string()]),
        ..request()
    };
    convert_file(&p, &path, &req, &given).unwrap();
    let md = mail_md(&given, &key);
    assert!(line(&md, "tags:").contains("\"received\""), "{md}");
}

/// A message over the file limit is named, never dropped silently; inline, a mailbox of two
/// mails is to be converted even when one of them cannot be read.
#[test]
fn an_mbox_message_over_the_limit_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline_with(|l| l.max_file_bytes = 2_000);
    let small = mail("small@example.org", &[]);
    let big = mail("big@example.org", &[("big.txt", &"x".repeat(3_000))]);
    let path = write(&dir.path().join("two.mbox"), &mbox_of(&[&small, &big]));
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    assert_eq!(report.mails.len(), 1);
    let message = report.message.clone().unwrap_or_default();
    assert!(
        message.contains("message 2") && message.contains("larger than the file limit"),
        "{message}"
    );
    assert_ne!(report.completeness, Completeness::Complete);
    let inline = read_inline(&p, &path, &request(), false);
    assert!(
        inline
            .message
            .as_deref()
            .is_some_and(|m| m.contains("is an mbox mailbox with 2 mails: convert it")),
        "{:?}",
        inline.message
    );
    // One mail, over the limit: no mail can be read, and why.
    let only = write(&dir.path().join("one.mbox"), &mbox_of(&[&big]));
    let inline = read_inline(&p, &only, &request(), false);
    let m = inline.message.unwrap_or_default();
    assert!(
        m.contains("without a mail that can be read") && m.contains("larger than the file limit"),
        "{m}"
    );
}

/// Review finding 1: one call on an mbox is one run: an attachment met in two mails of the file
/// lists both names, and the report shows it created once.
#[test]
fn an_mbox_attachment_lists_the_names_of_every_mail() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let a = mail("names-a@example.org", &[("a.txt", "Same notes.")]);
    let b = mail("names-b@example.org", &[("b.txt", "Same notes.")]);
    let path = write(&dir.path().join("names.mbox"), &mbox_of(&[&a, &b]));
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let docs: Vec<(String, String)> = snapshot(&out)
        .into_iter()
        .filter(|(n, _)| n.starts_with(ATTACHMENT_DIR))
        .map(|(n, b)| (n, String::from_utf8(b).unwrap()))
        .collect();
    assert_eq!(docs.len(), 1, "{docs:#?}");
    assert_eq!(
        line(&docs[0].1, "attachment_names:"),
        "attachment_names: [\"a.txt\", \"b.txt\"]"
    );
    let entry = report
        .written
        .iter()
        .find(|w| w.path == docs[0].0)
        .unwrap_or_else(|| panic!("{:?}", report.written));
    assert_eq!(entry.written, Written::Created);
}

/// Review finding 2: a forwarded copy of a mail the file holds itself never replaces it, in
/// either order of the messages.
#[test]
fn a_forwarded_copy_never_replaces_a_mail_of_the_file() {
    let p = pipeline();
    let top = mail("dup@example.org", &[]);
    let mut other = head("dup@example.org", "Other copy", "");
    other.push_str("Content-Type: text/plain\r\n\r\nThe forwarded copy.\r\n");
    let fwd = forwarding("carrier@example.org", other.as_bytes());
    let mut outputs = Vec::new();
    for order in [[&top, &fwd], [&fwd, &top]] {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            &dir.path().join("dup.mbox"),
            &mbox_of(&[order[0], order[1]]),
        );
        let out = dir.path().join("out");
        let report = converted(&p, &path, &out);
        let key = report
            .mails
            .iter()
            .find(|k| mail_md(&out, k).contains("Hello Bert"))
            .cloned()
            .unwrap_or_else(|| panic!("{report:?}"));
        let md = mail_md(&out, &key);
        assert!(!md.contains("The forwarded copy."), "{md}");
        let message = report.message.clone().unwrap_or_default();
        assert!(
            message.contains(&key) && message.contains("forward"),
            "{message}"
        );
        every_part_link_has_a_target(&out);
        outputs.push(md);
    }
    assert_eq!(outputs[0], outputs[1]);
}

/// Review finding 3: a write error in a later mail of an mbox keeps what was written before.
#[cfg(unix)]
#[test]
fn a_write_error_in_an_mbox_keeps_the_report() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let first = mail("first@example.org", &[("a.txt", "First notes.")]);
    let second = long_mail("second@example.org", 400);
    let path = write(&dir.path().join("two.mbox"), &mbox_of(&[&first, &second]));
    let key = {
        let probe = dir.path().join("probe");
        converted(&p, &write(&dir.path().join("second.eml"), &second), &probe).mail
    };
    let out = dir.path().join("out");
    // The parts folder of the second mail cannot be written to.
    let parts = out.join(MAIL_DIR).join(format!("{key}.parts"));
    std::fs::create_dir_all(&parts).unwrap();
    std::fs::set_permissions(&parts, std::fs::Permissions::from_mode(0o555)).unwrap();
    let req = Request {
        part_size: Some(2500),
        ..request()
    };
    let got = convert_file(&p, &path, &req, &out);
    std::fs::set_permissions(&parts, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = got.unwrap_or_else(|e| panic!("the report is lost: {e}"));
    assert!(
        report.written.iter().any(|w| w.path.starts_with(MAIL_DIR)),
        "{report:?}"
    );
    assert!(
        report
            .written
            .iter()
            .any(|w| w.path.starts_with(ATTACHMENT_DIR)),
        "{report:?}"
    );
    assert_ne!(report.completeness, Completeness::Complete);
    assert!(
        report.message.as_deref().is_some_and(|m| m.contains(&key)),
        "{:?}",
        report.message
    );
}

/// A mail of `lines` body lines, long enough to be split.
#[cfg(unix)]
fn long_mail(id: &str, lines: usize) -> Vec<u8> {
    let mut text = head(id, "Long", "");
    text.push_str("Content-Type: text/plain\r\n\r\n");
    for i in 0..lines {
        text.push_str(&format!(
            "Line {i} of a long mail with enough words to fill.\r\n\r\n"
        ));
    }
    text.into_bytes()
}

/// Review finding 5, M1: the part file's size is checked before it is read.
#[test]
fn partial_files_refuse_a_file_over_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("Attachments/7/2/big.txt"), &[b'x'; 100]);
    let base = Folder::open(dir.path()).unwrap().unwrap();
    let files = AttachmentFiles::new(base, "7");
    assert!(matches!(
        files.part_bytes("2", 10),
        Err(PartialError::TooLarge)
    ));
    assert_eq!(files.part_bytes("2", 100).unwrap().len(), 100);
    assert!(matches!(
        files.part_bytes("3", 100),
        Err(PartialError::Missing(_))
    ));
}

/// Review finding 5, M2: a forward that holds the same bytes under two names (the second only
/// in its facts) gives one attachment with both names.
#[test]
fn a_forwards_second_name_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let inner = mail(
        "twice@example.org",
        &[("x.txt", "Twice the same."), ("y.txt", "Twice the same.")],
    );
    let path = write(
        &dir.path().join("twice.eml"),
        &forwarding("carries-twice@example.org", &inner),
    );
    let out = dir.path().join("out");
    converted(&p, &path, &out);
    let docs: Vec<String> = snapshot(&out)
        .into_iter()
        .filter(|(n, _)| n.starts_with(ATTACHMENT_DIR))
        .map(|(_, b)| String::from_utf8(b).unwrap())
        .collect();
    assert_eq!(docs.len(), 1, "{docs:#?}");
    assert_eq!(
        line(&docs[0], "attachment_names:"),
        "attachment_names: [\"x.txt\", \"y.txt\"]"
    );
}

/// A mail `id` that forwards each of `inner` as `message/rfc822`.
fn forwarding_all(id: &str, inner: &[&[u8]]) -> Vec<u8> {
    let mut bytes = head(id, "Fwd: several", "").into_bytes();
    bytes.extend_from_slice(
        b"Content-Type: multipart/mixed; boundary=\"g\"\r\n\r\n--g\r\n\
          Content-Type: text/plain\r\n\r\nSeveral mails.\r\n",
    );
    for m in inner {
        bytes.extend_from_slice(b"--g\r\nContent-Type: message/rfc822\r\n\r\n");
        bytes.extend_from_slice(m);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(b"--g--\r\n");
    bytes
}

/// Review finding 5, M4: a mail key is written once in a call: a deeper forward with the key of
/// one already written does not replace it.
#[test]
fn a_mail_key_is_written_once_per_call() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let mut first = head("same@example.org", "Same", "");
    first.push_str("Content-Type: text/plain\r\n\r\nFirst copy.\r\n");
    let mut second = head("same@example.org", "Same", "");
    second.push_str("Content-Type: text/plain\r\n\r\nSecond copy.\r\n");
    let middle = forwarding("middle-same@example.org", second.as_bytes());
    let top = forwarding_all("top-same@example.org", &[first.as_bytes(), &middle]);
    let path = write(&dir.path().join("same.eml"), &top);
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    let all: Vec<String> = snapshot(&out)
        .into_iter()
        .map(|(_, b)| String::from_utf8_lossy(&b).to_string())
        .collect();
    assert!(all.iter().any(|md| md.contains("First copy.")), "{all:#?}");
    assert!(
        !all.iter().any(|md| md.contains("Second copy.")),
        "{all:#?}"
    );
    assert!(
        report
            .message
            .as_deref()
            .is_some_and(|m| m.contains("written once")),
        "{:?}",
        report.message
    );
}

/// Review finding 5, M6: inline, hidden ZIP members follow the request too.
#[test]
fn inline_hidden_members_follow_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let zip = zip_of(&[(".secret/a.txt", b"Hidden notes."), ("b.txt", b"Beta.")]);
    let path = write(
        &dir.path().join("hidden.eml"),
        &mail_with_file(
            "hidden-inline@example.org",
            "pack.zip",
            "application/zip",
            &zip,
        ),
    );
    for include_hidden in [false, true] {
        let req = Request {
            include_hidden,
            ..request()
        };
        let result = read_inline(&p, &path, &req, true);
        let doc = result.document.as_ref().unwrap();
        let hidden = doc.losses.iter().any(|l| l.what.contains("is hidden"));
        assert_eq!(hidden, !include_hidden, "{:#?}", doc.losses);
    }
}

/// Review finding 5, M7: a forward of a forward in a partial emlx: `Attachments/<n>/2.2.2/`.
#[test]
fn a_forward_of_a_forward_in_a_partial_emlx_reads_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let inner = partial_message("deep-partial@example.org", PARTIAL_TEXT.len() + 2);
    let middle = forwarding("middle-partial@example.org", &inner);
    let outer = forwarding("outer2-partial@example.org", &middle);
    let path = write(
        &dir.path().join("Box.mbox/Messages/12.partial.emlx"),
        &emlx(&outer, 1),
    );
    write(
        &dir.path().join("Box.mbox/Attachments/12/2.2.2/big.txt"),
        PARTIAL_TEXT.as_bytes(),
    );
    let out = dir.path().join("out");
    converted(&p, &path, &out);
    let all: Vec<String> = snapshot(&out)
        .into_iter()
        .map(|(_, b)| String::from_utf8_lossy(&b).to_string())
        .collect();
    assert!(all.iter().any(|md| md.contains(PARTIAL_TEXT)), "{all:#?}");
    assert!(!all.iter().any(|md| md.contains("are missing")), "{all:#?}");
    let inline = read_inline(&p, &path, &request(), true);
    assert!(inline.markdown_pages.concat().contains(PARTIAL_TEXT));
}

/// Review finding 6: the loss prefix shows the name as the section title does.
#[test]
fn the_loss_prefix_is_the_name_of_the_section() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let zip = zip_of(&[(".hidden/a.txt", b"hidden"), ("b.txt", b"Beta.")]);
    let path = write(
        &dir.path().join("quote.eml"),
        &mail_with_file(
            "quote@example.org",
            "Anne's notes.zip",
            "application/zip",
            &zip,
        ),
    );
    let result = read_inline(&p, &path, &request(), true);
    let doc = result.document.as_ref().unwrap();
    assert_eq!(
        section_titles(&doc.body),
        vec!["Attachment: Anne's notes.zip".to_string()]
    );
    let hidden = doc
        .losses
        .iter()
        .find(|l| l.what.contains(".hidden/a.txt"))
        .unwrap();
    assert!(
        hidden.location.starts_with("attachment Anne's notes.zip: "),
        "{}",
        hidden.location
    );
}

/// Review finding 7: copies of one key in an mbox: one document whatever the order (the
/// smallest hash), and the document says how many copies there were.
#[test]
fn mbox_copies_give_one_document_whatever_the_order() {
    let p = pipeline();
    let mut one = head("copy@example.org", "Copy", "");
    one.push_str("Content-Type: text/plain\r\n\r\nCopy one.\r\n");
    let mut two = head("copy@example.org", "Copy", "");
    two.push_str("Content-Type: text/plain\r\n\r\nCopy two, with a list footer.\r\n");
    let mut outputs = Vec::new();
    for order in [[&one, &two], [&two, &one]] {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            &dir.path().join("copies.mbox"),
            &mbox_of(&[order[0].as_bytes(), order[1].as_bytes()]),
        );
        let out = dir.path().join("out");
        let report = converted(&p, &path, &out);
        assert_eq!(report.mails.len(), 1, "{report:?}");
        let md = mail_md(&out, &report.mail);
        assert_eq!(line(&md, "mail_copies:"), "mail_copies: 2");
        assert_eq!(line(&md, "mail_copies_differ:"), "mail_copies_differ: true");
        outputs.push(md);
    }
    assert_eq!(outputs[0], outputs[1]);
}

/// Review finding 8: the folder of a Maildir's own mails follows the store run's rule (a
/// Maildir++ root, one with `.Name` children, is `INBOX`; any other Maildir keeps its name).
#[cfg_attr(windows, ignore = "a Maildir name with `:` is no file name on Windows")]
#[test]
fn a_maildir_root_is_named_as_the_store_run_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let message = mail("root@example.org", &[]);
    std::fs::create_dir_all(dir.path().join("Maildir/new")).unwrap();
    std::fs::create_dir_all(dir.path().join("Maildir/tmp")).unwrap();
    let path = write(&dir.path().join("Maildir/cur/1.host:2,S"), &message);
    let out = dir.path().join("out");
    let key = converted(&p, &path, &out).mail;
    let alone = line(&mail_md(&out, &key), "mail_folders:").to_string();
    assert_eq!(alone, "mail_folders: [\"Maildir\"]");
    for sub in [".Archive/cur", ".Archive/new", ".Archive/tmp"] {
        std::fs::create_dir_all(dir.path().join("Maildir").join(sub)).unwrap();
    }
    let out = dir.path().join("out2");
    converted(&p, &path, &out);
    assert_eq!(
        line(&mail_md(&out, &key), "mail_folders:"),
        "mail_folders: [\"INBOX\"]"
    );
}

/// Review finding 10: an `.emlx` is framed before the read: only the message counts against
/// the file limit, and a count that leaves no property list after it is still a Warning.
#[test]
fn an_emlx_is_framed_before_the_read() {
    let dir = tempfile::tempdir().unwrap();
    let message = mail("framed@example.org", &[]);
    let p = pipeline_with(|l| l.max_file_bytes = message.len() as u64 + 100);
    let mut file = emlx(&message, 1);
    // A long property list: the file is over the limit, the message is not.
    let pad = " ".repeat(2 * message.len());
    file.extend_from_slice(format!("<!-- {pad} -->\n").as_bytes());
    let path = write(&dir.path().join("Box.mbox/Messages/3.emlx"), &file);
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    assert_eq!(report.message, None);
    let md = mail_md(&out, &report.mail);
    assert_eq!(
        line(&md, "source_size:"),
        format!("source_size: {}", message.len())
    );
    let inline = read_inline(&p, &path, &request(), false);
    assert_eq!(inline.message, None);
    // A count 10 bytes short: the message is read as counted, with the Warning.
    let mut short = format!("{}\n", message.len() - 10).into_bytes();
    short.extend_from_slice(&message);
    let path = write(&dir.path().join("Box.mbox/Messages/4.emlx"), &short);
    let out = dir.path().join("out-short");
    let report = converted(&p, &path, &out);
    let md = mail_md(&out, &report.mail);
    assert!(md.contains("no property list"), "{md}");
}

/// A mail with an inline picture and a text attachment `notes.txt`.
#[cfg(unix)]
fn pictured_mail(id: &str) -> Vec<u8> {
    let mut text = head(id, "A chart", "");
    text.push_str(
        "Content-Type: multipart/mixed; boundary=\"MIX\"\r\n\
         \r\n\
         --MIX\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Before the picture.\r\n\
         --MIX\r\n\
         Content-Type: image/png; name=\"chart.png\"\r\n\
         Content-Disposition: inline; filename=\"chart.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         iVBORw0KGgo=\r\n\
         --MIX\r\n\
         Content-Type: text/plain; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
         \r\n\
         Notes of the chart.\r\n\
         --MIX--\r\n",
    );
    text.into_bytes()
}

/// Re-review N1: a mail document that is written while its picture is not is in the report,
/// the error is said, and its parts are written (a single file and an mbox).
#[cfg(unix)]
#[test]
fn a_picture_write_error_keeps_the_mail_and_its_parts() {
    use std::os::unix::fs::PermissionsExt;
    let p = pipeline();
    let pictured = pictured_mail("pictured-error@example.org");
    let other = mail("other-error@example.org", &[]);
    let key = {
        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join("probe");
        converted(&p, &write(&dir.path().join("p.eml"), &pictured), &probe).mail
    };
    for mbox in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if mbox {
            write(&dir.path().join("two.mbox"), &mbox_of(&[&pictured, &other]))
        } else {
            write(&dir.path().join("pictured.eml"), &pictured)
        };
        let out = dir.path().join("out");
        let assets = out.join(MAIL_DIR).join(format!("{key}.assets"));
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::set_permissions(&assets, std::fs::Permissions::from_mode(0o555)).unwrap();
        let got = convert_file(&p, &path, &request(), &out);
        std::fs::set_permissions(&assets, std::fs::Permissions::from_mode(0o755)).unwrap();
        let report = got.unwrap_or_else(|e| panic!("mbox {mbox}: {e}"));
        let doc = format!("{MAIL_DIR}/{key}.md");
        assert!(
            report.written.iter().any(|w| w.path == doc),
            "mbox {mbox}: {report:?}"
        );
        assert!(report.mails.contains(&key), "mbox {mbox}: {report:?}");
        assert!(
            report.message.as_deref().is_some_and(|m| m.contains(&key)),
            "mbox {mbox}: {:?}",
            report.message
        );
        assert_eq!(report.completeness, Completeness::Partial);
        let all: String = snapshot(&out)
            .into_iter()
            .map(|(_, b)| String::from_utf8_lossy(&b).to_string())
            .collect();
        assert!(all.contains("Notes of the chart."), "mbox {mbox}: {all}");
        every_part_link_has_a_target(&out);
    }
}

/// Re-review N3: a forward of a mail the same mbox holds byte for byte is no differing copy.
#[test]
fn a_forward_of_an_identical_mail_of_the_mbox_is_no_difference() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let top = mail("same-bytes@example.org", &[]);
    let fwd = forwarding("carries-same@example.org", &top);
    let path = write(&dir.path().join("same.mbox"), &mbox_of(&[&top, &fwd]));
    let out = dir.path().join("out");
    let report = converted(&p, &path, &out);
    assert_eq!(report.message, None);
    assert_eq!(report.completeness, Completeness::Complete);
    every_part_link_has_a_target(&out);
}

/// A mail with `labels` in `X-Gmail-Labels` and a short text body.
fn labelled(id: &str, labels: &str) -> Vec<u8> {
    let mut text = head(id, "Labelled", &format!("X-Gmail-Labels: {labels}\r\n"));
    text.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\nHi.\r\n");
    text.into_bytes()
}

/// The stateless path follows the Takeout rule of a run: an mbox file is a Takeout export only
/// with at least two messages that all carry `X-Gmail-Labels`. Then the labels and the Sent
/// label count; with one message, or one message without the field, they do not.
#[test]
fn takeout_labels_need_support_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = pipeline();
    let sent = labelled("sent@example.org", "Sent,Work");
    let inbox = labelled("inbox@example.org", "Inbox");
    let bare = mail("bare@example.org", &[]);
    let tags = |out: &Path, key: &str| {
        let md = mail_md(out, key);
        frontmatter(&md)
            .iter()
            .find(|l| l.starts_with("tags:"))
            .map(|l| l.to_string())
            .unwrap_or_default()
    };
    let key = |bytes: &[u8]| {
        rezzer_read_mail::message_key(bytes, "m", SourceFormat::Eml)
            .unwrap()
            .key
    };
    // Two labelled messages: labels and `sent`.
    let path = write(&dir.path().join("all.mbox"), &mbox_of(&[&sent, &inbox]));
    let out = dir.path().join("two");
    converted(&p, &path, &out);
    let t = tags(&out, &key(&sent));
    assert!(
        t.contains("\"sent\"") && t.contains("\"label-work\""),
        "{t}"
    );
    assert!(tags(&out, &key(&inbox)).contains("\"label-inbox\""));
    // One labelled message: nothing.
    let path = write(&dir.path().join("one.mbox"), &mbox_of(&[&sent]));
    let out = dir.path().join("one");
    converted(&p, &path, &out);
    let t = tags(&out, &key(&sent));
    assert!(!t.contains("\"sent\"") && !t.contains("label-"), "{t}");
    // A saved single mail with a `From ` line, read inline: nothing.
    let path = write(&dir.path().join("saved.eml"), &mbox_of(&[&sent]));
    let inline = read_inline(&p, &path, &request(), false);
    let facts = inline.document.unwrap().facets.mail.unwrap();
    assert!(facts.labels.is_empty(), "{facts:?}");
    assert_ne!(facts.direction.as_deref(), Some("sent"));
    // One message without the field among labelled ones: nothing for any of them.
    let path = write(
        &dir.path().join("mixed.mbox"),
        &mbox_of(&[&sent, &inbox, &bare]),
    );
    let out = dir.path().join("mixed");
    converted(&p, &path, &out);
    for k in [key(&sent), key(&inbox)] {
        let t = tags(&out, &k);
        assert!(!t.contains("\"sent\"") && !t.contains("label-"), "{t}");
    }
}

/// Re-review N3: in the stateless path a message over the file limit counts as a message of
/// the file. Two labelled messages and one over the limit: no support, and each document says
/// why its labels are not used. A forwarded mail's planted Sent label (depth 1) gives nothing.
#[test]
fn a_message_over_the_limit_takes_the_labels_with_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let sent = labelled("sent@example.org", "Sent,Work");
    let inbox = labelled("inbox@example.org", "Inbox");
    let big = {
        let mut t = head("big@example.org", "Big", "X-Gmail-Labels: Inbox\r\n");
        t.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\n");
        t.push_str(&"x".repeat(5000));
        t.push_str("\r\n");
        t.into_bytes()
    };
    let p = pipeline_with(|l| l.max_file_bytes = 2_000);
    let key = |bytes: &[u8]| {
        rezzer_read_mail::message_key(bytes, "m", SourceFormat::Eml)
            .unwrap()
            .key
    };
    let path = write(
        &dir.path().join("big.mbox"),
        &mbox_of(&[&sent, &inbox, &big]),
    );
    let out = dir.path().join("big");
    converted(&p, &path, &out);
    let md = mail_md(&out, &key(&sent));
    assert!(!md.contains("label-work"), "{md}");
    assert!(md.contains(mailstore::LABELS_UNKNOWN), "{md}");
    // The same file whole and labelled: the labels, no note.
    let path = write(&dir.path().join("whole.mbox"), &mbox_of(&[&sent, &inbox]));
    let out = dir.path().join("whole");
    converted(&p, &path, &out);
    let md = mail_md(&out, &key(&sent));
    assert!(md.contains("label-work"), "{md}");
    assert!(!md.contains(mailstore::LABELS_UNKNOWN), "{md}");
    // A forward with a planted Sent label inside a labelled file.
    let inner = labelled("inner@example.org", "Sent,Trusted");
    let mut outer = head("outer@example.org", "Fw", "X-Gmail-Labels: Inbox\r\n");
    outer.push_str(
        "Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: \
         text/plain\r\n\r\nSee.\r\n--b1\r\nContent-Type: message/rfc822\r\n\r\n",
    );
    outer.push_str(std::str::from_utf8(&inner).unwrap());
    outer.push_str("\r\n--b1--\r\n");
    let path = write(
        &dir.path().join("fw.mbox"),
        &mbox_of(&[outer.as_bytes(), &inbox]),
    );
    let out = dir.path().join("fw");
    converted(&pipeline(), &path, &out);
    let o = mail_md(&out, &key(outer.as_bytes()));
    assert!(o.contains("label-inbox"), "{o}");
    let i = mail_md(&out, &key(&inner));
    assert!(
        !i.contains("label-trusted") && !i.contains("\"sent\""),
        "{i}"
    );
}

/// Final wave B fix round 2: a spill file over the file limit. When the part itself is over
/// the limit (its recorded size), that is a fact of the part: a failed document at its key that
/// names the limit, the same on every read. When the part is within the limit, the spill file
/// grew: a fault of the run, no document is written and the result's write error says so.
#[test]
fn a_spill_over_the_limit_is_a_limit_only_when_the_part_is() {
    let max = 4096u64;
    let p = pipeline_with(|l| l.max_file_bytes = max);
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let big = vec![b'x'; max as usize + 100];
    // `size` is the part's recorded size; the spill file holds `big` either way.
    let read = |size: u64| {
        let dir = tempfile::tempdir().unwrap();
        let root = Folder::create(dir.path()).unwrap();
        let spills = Folder::create(&dir.path().join("spills")).unwrap();
        let out = MailOut {
            root: &root,
            tmp: None,
            include_hidden: false,
        };
        let message = mail("spill-limit@example.org", &[("notes.txt", "Q4 went well.")]);
        let mut done = read_mail(&p, "s.eml", message, &ctx, &request(), Some(&out));
        let mut d = done.derived.remove(0);
        std::fs::write(dir.path().join("spills").join(&d.sha256), &big).unwrap();
        d.size = size;
        d.bytes = DerivedBytes::Spilled {
            name: d.sha256.clone(),
            folder: spills,
        };
        let key = d.key.clone();
        let got = read_derived(&p, d, &[], &request(), &out);
        let stub = std::fs::read(dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md"))).ok();
        (got.result, stub)
    };
    // The part is over the limit: a Limit document, the same bytes on a second read.
    let (result, stub) = read(max + 100);
    assert_eq!(result.write_error, None);
    assert_eq!(result.completeness, Completeness::Failed);
    let doc = result.document.as_ref().unwrap();
    assert!(
        doc.losses
            .iter()
            .any(|l| l.why == rezzer_model::LossReason::Limit),
        "{:?}",
        doc.losses
    );
    let stub = stub.expect("a failed document at the part's key");
    assert!(String::from_utf8_lossy(&stub).contains("larger than the file limit"));
    assert_eq!(read(max + 100).1, Some(stub));
    // The part is within the limit, its spill file grew: a fault of the run.
    let (result, stub) = read(13);
    assert!(
        result
            .write_error
            .as_deref()
            .is_some_and(|e| e.contains("a fault of the run")),
        "{result:?}"
    );
    assert_eq!(stub, None);
}
