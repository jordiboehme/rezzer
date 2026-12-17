// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A mail into `mail/<key>.md` and its attachments into `attachment/<key>.md`. Every mail is
//! built in code with example.org addresses.

use std::path::Path;

use rezzer_mail::{
    ATTACHMENT_DIR, DerivedBytes, MAIL_DIR, MailDone, MailOut, REFUSED_OUTPUT_NAMES, read_derived,
    read_mail, reads_for, refused_output_message,
};
use rezzer_model::{Completeness, Registry};
use rezzer_pipeline::{Config, Folder, Pipeline, Request, Written};
use rezzer_read_mail::{DerivedKind, MessageContext, SourceFormat};

fn pipeline() -> Pipeline {
    let mut registry = Registry::new();
    registry.register(Box::new(rezzer_read_text::TextReader));
    registry.register(Box::new(rezzer_read_mail::MailReader));
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Pipeline::new(config, registry)
}

/// [`pipeline`] with the limits `set` changes.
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

/// [`pipeline`] with `max_container_depth` set to `depth`.
fn pipeline_with_depth(depth: u32) -> Pipeline {
    pipeline_with(|l| l.max_container_depth = depth)
}

fn request() -> Request {
    Request {
        generated_at: Some("2026-12-07T10:00:00Z".to_string()),
        ..Request::default()
    }
}

/// A mail with a text body and the given attachments (name, text), CRLF line ends.
fn mail(id: &str, attachments: &[(&str, &str)]) -> Vec<u8> {
    let mut text = format!(
        "From: Anne <anne@example.org>\r\n\
         To: Bert <bert@example.org>\r\n\
         Subject: Quarterly notes\r\n\
         Date: Mon, 07 Dec 2026 09:30:00 +0100\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Hello Bert, the notes are attached.\r\n"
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

fn read(p: &Pipeline, bytes: Vec<u8>, root: &Folder) -> MailDone {
    let reads = reads_for(p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let out = MailOut {
        root,
        tmp: None,
        include_hidden: false,
    };
    read_mail(p, "note.eml", bytes, &ctx, &request(), Some(&out))
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// The lines of the leading `---` block.
fn frontmatter(markdown: &str) -> Vec<&str> {
    markdown
        .lines()
        .skip(1)
        .take_while(|l| *l != "---")
        .collect()
}

fn is_hex_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

#[test]
fn mail_goes_to_mail_key_md() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let done = read(
        &p,
        mail("q4@example.org", &[("notes.txt", "Q4 went well.")]),
        &root,
    );
    assert_eq!(done.result.message, None);
    assert_eq!(done.result.completeness, Completeness::Complete);
    let facts = done.facts.as_ref().expect("the mail facts");
    assert!(is_hex_key(&facts.key), "{}", facts.key);
    let path = dir.path().join(MAIL_DIR).join(format!("{}.md", facts.key));
    assert_eq!(done.result.main_file.as_deref(), Some(path.as_path()));
    let md = text(&path);
    let head = frontmatter(&md);
    // The plan's call (spec line 66): `mid:<id>` for a mail read alone, never a file name.
    assert!(
        head.contains(&"resource: \"mid:q4@example.org\""),
        "{head:#?}"
    );
    // Bytes in memory have no file facts, so this frontmatter check is a guard on the output
    // only; the unit test `file_facts_are_cleared` in lib.rs gives the read a source with every
    // file fact set and can fail.
    for key in [
        "file_created:",
        "file_modified:",
        "file_tags:",
        "downloaded_from:",
        "address:",
        "parent_address:",
    ] {
        assert!(
            !head.iter().any(|l| l.starts_with(key)),
            "{key} in {head:#?}"
        );
    }
    assert!(!md.contains("note.eml"), "the file name leaks:\n{md}");
    let names: Vec<String> = done.result.written.iter().map(|w| w.path.clone()).collect();
    assert_eq!(names, vec![format!("{}.md", facts.key)]);
    assert_eq!(done.derived.len(), 1);
    let d = &done.derived[0];
    assert_eq!(d.kind, DerivedKind::Attachment);
    assert_eq!(d.name.as_deref(), Some("notes.txt"));
    assert_eq!(d.mime, "text/plain");
    assert_eq!(d.size, "Q4 went well.".len() as u64);
    assert_eq!(d.depth, 1);
    assert!(matches!(&d.bytes, DerivedBytes::Memory(b) if b == b"Q4 went well."));
    // Nothing is written for the attachment yet: that is read_derived's work.
    assert!(!dir.path().join(ATTACHMENT_DIR).exists());
}

#[test]
fn attachment_goes_to_attachment_key_md_with_its_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let mut done = read(
        &p,
        mail("a1@example.org", &[("notes.txt", "Q4 went well.")]),
        &root,
    );
    let d = done.derived.remove(0);
    let (key, sha) = (d.key.clone(), d.sha256.clone());
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &["notes.txt".to_string()], &request(), &out);
    assert_eq!(got.result.message, None);
    assert!(got.derived.is_empty());
    let path = dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md"));
    assert_eq!(got.result.main_file.as_deref(), Some(path.as_path()));
    let md = text(&path);
    let head = frontmatter(&md);
    assert!(
        head.contains(&"attachment_names: [\"notes.txt\"]"),
        "{head:#?}"
    );
    let resource = format!("resource: \"attachment:{sha}\"");
    assert!(head.contains(&resource.as_str()), "{head:#?}");
    assert!(head.contains(&"format: text"), "{head:#?}");
    for key in ["file_created:", "file_modified:", "address:"] {
        assert!(
            !head.iter().any(|l| l.starts_with(key)),
            "{key} in {head:#?}"
        );
    }
    assert!(md.contains("Q4 went well."), "{md}");
    let doc = got.result.document.as_ref().unwrap();
    let facet = doc.facets.attachment.as_ref().unwrap();
    assert_eq!(facet.sha256, sha);
    assert_eq!(facet.names, vec!["notes.txt".to_string()]);
}

#[test]
fn same_bytes_under_two_names_is_one_document() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    // Two mails send the same bytes under two names: two derived parts with one key.
    let one = read(
        &p,
        mail("one@example.org", &[("zeta.txt", "Same text.")]),
        &root,
    );
    let two = read(
        &p,
        mail("two@example.org", &[("alpha.txt", "Same text.")]),
        &root,
    );
    let derived: Vec<_> = one.derived.into_iter().chain(two.derived).collect();
    assert_eq!(derived.len(), 2);
    assert_eq!(derived[0].key, derived[1].key);
    let names: Vec<String> = derived.iter().filter_map(|d| d.name.clone()).collect();
    assert_eq!(names, vec!["zeta.txt", "alpha.txt"]);
    let key = derived[0].key.clone();
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    // Read once, from whichever mail: the names come sorted, the source is named by the
    // first, so the bytes do not depend on the mail that gave the part.
    let mut bytes = Vec::new();
    for d in derived {
        let got = read_derived(&p, d, &names, &request(), &out);
        assert_eq!(got.result.message, None);
        let md = text(&dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md")));
        assert!(
            frontmatter(&md).contains(&"attachment_names: [\"alpha.txt\", \"zeta.txt\"]"),
            "{md}"
        );
        bytes.push(md);
    }
    assert_eq!(bytes[0], bytes[1]);
    let files: Vec<_> = std::fs::read_dir(dir.path().join(ATTACHMENT_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(files, vec![std::ffi::OsString::from(format!("{key}.md"))]);
}

/// Every file under `dir`, relative and sorted, with its bytes.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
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

/// Reads the mail and each of its derived parts; gives every `written` entry.
fn read_all(p: &Pipeline, root: &Folder) -> Vec<Written> {
    let bytes = mail("again@example.org", &[("notes.txt", "Q4 went well.")]);
    let done = read(p, bytes, root);
    let mut written: Vec<Written> = done.result.written.iter().map(|w| w.written).collect();
    let out = MailOut {
        root,
        tmp: None,
        include_hidden: false,
    };
    for d in done.derived {
        let names: Vec<String> = d.name.iter().cloned().collect();
        let got = read_derived(p, d, &names, &request(), &out);
        written.extend(got.result.written.iter().map(|w| w.written));
    }
    written
}

#[test]
fn a_second_read_keeps_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let first = read_all(&p, &root);
    assert_eq!(first, vec![Written::Created, Written::Created]);
    let before = snapshot(dir.path());
    assert_eq!(before.len(), 2);
    let second = read_all(&p, &root);
    assert_eq!(second, vec![Written::Unchanged, Written::Unchanged]);
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn refusal_message_names_the_folder() {
    assert_eq!(REFUSED_OUTPUT_NAMES, ["mail", "attachment"]);
    let message = refused_output_message("/data/out/Mail");
    assert!(message.contains("/data/out/Mail"), "{message}");
    assert!(message.contains("mail") && message.contains("attachment"));
    assert!(!message.contains('\n'));
    // A name with a line break stays on one line.
    let odd = refused_output_message("mail\nx");
    assert!(!odd.contains('\n'), "{odd}");
}

/// A mail of `lines` paragraphs, long enough to be split at the smallest part size.
fn long_mail(lines: usize) -> Vec<u8> {
    let body: String = (0..lines)
        .map(|i| format!("Line {i} of a long note about the quarter.\r\n\r\n"))
        .collect();
    String::from_utf8(mail("long@example.org", &[]))
        .unwrap()
        .replace("Hello Bert, the notes are attached.\r\n", &body)
        .into_bytes()
}

#[test]
fn parts_of_the_same_mail_from_another_source_are_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let bytes = long_mail(2000);
    let req = Request {
        part_size: Some(2500),
        ..request()
    };
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let first = read_mail(&p, "a.eml", bytes.clone(), &ctx, &req, Some(&out));
    assert_eq!(first.result.message, None);
    assert!(!first.result.parts.is_empty(), "the mail is not split");
    // The same mail from another source: other bytes (a header a store adds), one key.
    let mut other = b"X-Status: RO\r\n".to_vec();
    other.extend_from_slice(&bytes);
    let second = read_mail(&p, "b.eml", other, &ctx, &req, Some(&out));
    assert_eq!(
        second.facts.as_ref().unwrap().key,
        first.facts.as_ref().unwrap().key
    );
    assert_eq!(second.result.message, None);
    assert!(!second.result.held);
    let key = &second.facts.as_ref().unwrap().key;
    let mut written: Vec<String> = second
        .result
        .written
        .iter()
        .map(|w| w.path.clone())
        .collect();
    written.sort();
    let mail_dir = dir.path().join(MAIL_DIR);
    let mut on_disk: Vec<String> = snapshot(&mail_dir).into_iter().map(|(p, _)| p).collect();
    on_disk.sort();
    assert_eq!(on_disk, written);
    assert!(written.contains(&format!("{key}.md")));
}

/// The parts of another source of the same mail that the new read does not write are removed:
/// the place owns them (S3: every file a mail produces belongs to that mail), so they never
/// stay behind as stale parts.
#[test]
fn fewer_parts_from_another_source_leave_no_stale_part() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let req = Request {
        part_size: Some(2500),
        ..request()
    };
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let first = read_mail(&p, "a.eml", long_mail(4000), &ctx, &req, Some(&out));
    let second = read_mail(&p, "b.eml", long_mail(2000), &ctx, &req, Some(&out));
    assert_eq!(second.result.message, None);
    assert!(first.result.parts.len() > second.result.parts.len());
    let mut written: Vec<String> = second
        .result
        .written
        .iter()
        .map(|w| w.path.clone())
        .collect();
    written.sort();
    let on_disk: Vec<String> = snapshot(&dir.path().join(MAIL_DIR))
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert_eq!(on_disk, written);
}

/// A file in the parts folder that Rezzer did not write is never removed as a stale part, owned
/// or not: only Rezzer's own parts of the mail's key go.
#[test]
fn a_foreign_file_in_the_parts_folder_stays() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let req = Request {
        part_size: Some(2500),
        ..request()
    };
    let reads = reads_for(&p);
    let mut ctx = MessageContext::alone(SourceFormat::Eml);
    ctx.reads = &reads;
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let first = read_mail(&p, "a.eml", long_mail(4000), &ctx, &req, Some(&out));
    let key = first.facts.as_ref().unwrap().key.clone();
    let parts = first.result.parts.first().unwrap().path.clone();
    let folder = dir
        .path()
        .join(MAIL_DIR)
        .join(parts.rsplit_once('/').unwrap().0);
    std::fs::write(folder.join("zz-my-notes.md"), "my own notes\n").unwrap();
    let second = read_mail(&p, "b.eml", long_mail(2000), &ctx, &req, Some(&out));
    assert_eq!(second.result.message, None);
    assert_eq!(second.facts.as_ref().unwrap().key, key);
    assert_eq!(
        std::fs::read_to_string(folder.join("zz-my-notes.md")).unwrap(),
        "my own notes\n"
    );
    // The parts the second read does not write are gone all the same.
    let last = first.result.parts.last().unwrap().path.clone();
    assert!(
        !dir.path().join(MAIL_DIR).join(&last).exists(),
        "{last} stayed"
    );
}

/// Reads `bytes` named `name` in `format` into `root`.
fn read_as(
    p: &Pipeline,
    name: &str,
    format: SourceFormat,
    bytes: Vec<u8>,
    root: &Folder,
    req: &Request,
) -> MailDone {
    let reads = reads_for(p);
    let mut ctx = MessageContext::alone(format);
    ctx.reads = &reads;
    let out = MailOut {
        root,
        tmp: None,
        include_hidden: false,
    };
    read_mail(p, name, bytes, &ctx, req, Some(&out))
}

/// A name of 180 characters.
fn long_name() -> String {
    format!(
        "{}.eml",
        "very-long-file-name-".repeat(9).trim_end_matches('-')
    )
}

/// A mail with no subject and no body text: only a binary attachment.
fn bare_mail() -> Vec<u8> {
    "From: anne@example.org\r\n\
     Message-ID: <bare@example.org>\r\n\
     MIME-Version: 1.0\r\n\
     Content-Type: multipart/mixed; boundary=\"b\"\r\n\
     \r\n\
     --b\r\n\
     Content-Type: application/octet-stream; name=\"data.bin\"\r\n\
     Content-Disposition: attachment; filename=\"data.bin\"\r\n\
     Content-Transfer-Encoding: base64\r\n\
     \r\n\
     AAECAwQFBgcICQ==\r\n\
     --b--\r\n"
        .as_bytes()
        .to_vec()
}

#[test]
fn the_file_name_never_reaches_a_mail_document() {
    let p = pipeline();
    let long = long_name();
    let mut outputs = Vec::new();
    for name in ["123456.eml", long.as_str()] {
        let dir = tempfile::tempdir().unwrap();
        let root = Folder::create(dir.path()).unwrap();
        let done = read_as(&p, name, SourceFormat::Eml, bare_mail(), &root, &request());
        assert_eq!(done.result.message, None);
        let files = snapshot(dir.path());
        assert_eq!(files.len(), 1);
        let md = String::from_utf8(files[0].1.clone()).unwrap();
        assert!(!md.contains("123456"), "{md}");
        assert!(!md.contains("very-long"), "{md}");
        outputs.push(files);
    }
    assert_eq!(outputs[0], outputs[1]);
}

#[test]
fn a_split_mail_does_not_depend_on_its_file_name() {
    let p = pipeline();
    let req = Request {
        part_size: Some(2500),
        ..request()
    };
    let long = long_name();
    let mut outputs = Vec::new();
    for name in ["a.eml", long.as_str()] {
        let dir = tempfile::tempdir().unwrap();
        let root = Folder::create(dir.path()).unwrap();
        let done = read_as(&p, name, SourceFormat::Eml, long_mail(2000), &root, &req);
        assert_eq!(done.result.message, None);
        assert!(!done.result.parts.is_empty(), "the mail is not split");
        outputs.push(snapshot(dir.path()));
    }
    assert_eq!(outputs[0], outputs[1]);
}

/// The mail `inner` attached under `name` as `application/octet-stream`, with a text body.
fn with_attached_mail(id: &str, name: &str, inner: &str) -> String {
    format!(
        "From: anne@example.org\r\n\
         Subject: Outer\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b{id}\"\r\n\
         \r\n\
         --b{id}\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         See attached.\r\n\
         --b{id}\r\n\
         Content-Type: application/octet-stream; name=\"{name}\"\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         \r\n\
         {inner}\r\n\
         --b{id}--\r\n"
    )
}

/// Carry 1 of Task 13-1: an attachment whose bytes are a mail (an `.eml` sent as
/// `application/octet-stream`) is routed like a forward: its own mail document, linked as a
/// forward, its own parts derived, and no attachment document.
#[test]
fn an_attached_mail_is_its_own_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let inner =
        String::from_utf8(mail("inner@example.org", &[("inner.txt", "Inner notes.")])).unwrap();
    let outer = with_attached_mail("outer@example.org", "notes.bin", &inner);
    let mut done = read(&p, outer.into_bytes(), &root);
    assert_eq!(done.result.message, None);
    assert_eq!(done.derived.len(), 1);
    let d = done.derived.remove(0);
    assert_eq!(d.kind, DerivedKind::Forward);
    assert_eq!(d.depth, 1);
    let key = d.key.clone();
    let outer_key = done.facts.as_ref().unwrap().key.clone();
    let outer_md = text(&dir.path().join(MAIL_DIR).join(format!("{outer_key}.md")));
    assert!(
        outer_md.contains(&format!("- has_attachment [[mail/{key}]]")),
        "{outer_md}"
    );
    assert!(!outer_md.contains("[[attachment/"), "{outer_md}");
    assert!(!outer_md.contains("link: \"attachment/"), "{outer_md}");
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &[], &request(), &out);
    assert_eq!(got.result.message, None);
    let path = dir.path().join(MAIL_DIR).join(format!("{key}.md"));
    assert_eq!(got.result.main_file.as_deref(), Some(path.as_path()));
    let md = text(&path);
    assert!(
        frontmatter(&md).contains(&"resource: \"mid:inner@example.org\""),
        "{md}"
    );
    assert!(md.contains("Hello Bert"), "{md}");
    // Its own attachment is derived, one level deeper.
    assert_eq!(got.derived.len(), 1);
    assert_eq!(got.derived[0].kind, DerivedKind::Attachment);
    assert_eq!(got.derived[0].name.as_deref(), Some("inner.txt"));
    assert_eq!(got.derived[0].depth, 2);
    // No attachment document for the mail.
    assert!(!dir.path().join(ATTACHMENT_DIR).exists());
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

/// The frontmatter line that starts with `key`.
fn line<'a>(md: &'a str, key: &str) -> &'a str {
    frontmatter(md)
        .into_iter()
        .find(|l| l.starts_with(key))
        .unwrap_or_else(|| panic!("no {key} in {md}"))
}

#[test]
fn source_hash_and_size_are_the_message_bytes() {
    let p = pipeline();
    let message = mail("flags@example.org", &[]);
    let eml_dir = tempfile::tempdir().unwrap();
    let eml_root = Folder::create(eml_dir.path()).unwrap();
    let eml = read_as(
        &p,
        "flags.eml",
        SourceFormat::Eml,
        message.clone(),
        &eml_root,
        &request(),
    );
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let first = read_as(
        &p,
        "4711.emlx",
        SourceFormat::Emlx,
        emlx(&message, 8590195713),
        &root,
        &request(),
    );
    assert_eq!(first.result.message, None);
    let key = &first.facts.as_ref().unwrap().key;
    assert_eq!(key, &eml.facts.as_ref().unwrap().key);
    let eml_md = text(&eml_dir.path().join(MAIL_DIR).join(format!("{key}.md")));
    let path = dir.path().join(MAIL_DIR).join(format!("{key}.md"));
    let emlx_md = text(&path);
    for key in ["source_sha256:", "source_size:"] {
        assert_eq!(line(&eml_md, key), line(&emlx_md, key));
    }
    assert_eq!(
        line(&emlx_md, "source_size:"),
        format!("source_size: {}", message.len())
    );
    // Only the flags changed: the mail did not.
    let second = read_as(
        &p,
        "4711.emlx",
        SourceFormat::Emlx,
        emlx(&message, 8590195715),
        &root,
        &request(),
    );
    assert_eq!(second.result.message, None);
    let written: Vec<Written> = second.result.written.iter().map(|w| w.written).collect();
    assert_eq!(written, vec![Written::Unchanged]);
    assert_eq!(text(&path), emlx_md);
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

/// A mail with one binary attachment `name` of type `mime`.
fn mail_with_file(id: &str, name: &str, mime: &str, bytes: &[u8]) -> Vec<u8> {
    format!(
        "From: anne@example.org\r\n\
         Subject: A file\r\n\
         Message-ID: <{id}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\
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
    )
    .into_bytes()
}

fn corpus(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    std::fs::read(path.join(name)).expect("corpus file")
}

/// Reads `mail` into `root` and gives its one derived part.
fn only_part(p: &Pipeline, mail: Vec<u8>, root: &Folder) -> rezzer_mail::Derived {
    let mut done = read(p, mail, root);
    assert_eq!(done.result.message, None);
    assert_eq!(done.derived.len(), 1);
    done.derived.remove(0)
}

#[test]
fn pdf_embedded_file_becomes_an_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let pdf = corpus("pdf/pypdf-attachment.pdf");
    let d = only_part(
        &p,
        mail_with_file("pdf@example.org", "report.pdf", "application/pdf", &pdf),
        &root,
    );
    assert_eq!(d.depth, 1);
    let pdf_key = d.key.clone();
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &[], &request(), &out);
    assert_eq!(got.result.message, None);
    assert_eq!(got.derived.len(), 1, "{:?}", got.derived);
    let e = &got.derived[0];
    assert_eq!(e.kind, DerivedKind::Attachment);
    assert_eq!(e.name.as_deref(), Some("image.png"));
    assert_eq!(e.depth, 2);
    assert_eq!(e.size, 6669);
    assert!(e.sha256.starts_with(&e.key), "{} {}", e.key, e.sha256);
    assert!(matches!(&e.bytes, DerivedBytes::Memory(b) if b.starts_with(b"\x89PNG")));
    let md = text(
        &dir.path()
            .join(ATTACHMENT_DIR)
            .join(format!("{pdf_key}.md")),
    );
    assert!(
        md.contains(&format!("- has_attachment [[attachment/{}]]", e.key)),
        "{md}"
    );
    // The embedded file is a document of its own now, not a file of the PDF's assets.
    let assets = dir
        .path()
        .join(ATTACHMENT_DIR)
        .join(format!("{pdf_key}.assets"));
    let files: Vec<String> = std::fs::read_dir(&assets)
        .map(|r| {
            r.map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !files.iter().any(|f| f.starts_with("attachment-")),
        "{files:?}"
    );
    let png_key = e.key.clone();
    let e = got.derived.into_iter().next().unwrap();
    let names: Vec<String> = e.name.iter().cloned().collect();
    let png = read_derived(&p, e, &names, &request(), &out);
    assert_eq!(
        png.result.main_file.as_deref(),
        Some(
            dir.path()
                .join(ATTACHMENT_DIR)
                .join(format!("{png_key}.md"))
                .as_path()
        )
    );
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

#[test]
fn zip_attachment_members_are_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let inner = String::from_utf8(mail("zipped@example.org", &[])).unwrap();
    let zip = zip_of(&[
        ("notes/a.txt", b"Alpha notes."),
        ("b.txt", b"Beta notes, longer."),
        ("old.eml", inner.as_bytes()),
    ]);
    let d = only_part(
        &p,
        mail_with_file("zip@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let zip_key = d.key.clone();
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &[], &request(), &out);
    assert_eq!(got.result.message, None);
    let md = text(
        &dir.path()
            .join(ATTACHMENT_DIR)
            .join(format!("{zip_key}.md")),
    );
    // The members with path and size.
    assert!(md.contains("notes/a.txt"), "{md}");
    assert!(md.contains("| notes/a.txt | 12 |"), "{md}");
    assert!(md.contains("| b.txt | 19 |"), "{md}");
    assert!(md.contains("b.txt"), "{md}");
    let parts: Vec<(DerivedKind, Option<&str>, u32)> = got
        .derived
        .iter()
        .map(|d| (d.kind, d.name.as_deref(), d.depth))
        .collect();
    assert_eq!(
        parts,
        vec![
            (DerivedKind::Attachment, Some("a.txt"), 2),
            (DerivedKind::Attachment, Some("b.txt"), 2),
            (DerivedKind::Forward, Some("old.eml"), 2),
        ]
    );
    for d in &got.derived {
        let folder = if d.kind == DerivedKind::Forward {
            "mail"
        } else {
            "attachment"
        };
        let link = format!("- has_attachment [[{folder}/{}]]", d.key);
        assert!(md.contains(&link), "{link} in {md}");
    }
    let mut written = Vec::new();
    for d in got.derived {
        let names: Vec<String> = d.name.iter().cloned().collect();
        let done = read_derived(&p, d, &names, &request(), &out);
        assert_eq!(done.result.message, None);
        written.push(text(done.result.main_file.as_deref().unwrap()));
    }
    assert!(written[0].contains("Alpha notes."), "{}", written[0]);
    assert!(written[1].contains("Beta notes, longer."), "{}", written[1]);
    assert!(
        written[2].contains("mid:zipped@example.org"),
        "{}",
        written[2]
    );
}

#[test]
fn encrypted_zip_member_is_a_named_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let mut zip = zip_of(&[("secret.txt", b"classified"), ("open.txt", b"Open notes.")]);
    // Sets the encryption bit (bit 0 of the general purpose flags) of the first member in its
    // local header and in the central directory.
    for (signature, at) in [([0x50, 0x4b, 0x03, 0x04], 6), ([0x50, 0x4b, 0x01, 0x02], 8)] {
        let i = zip.windows(4).position(|w| w == signature).unwrap();
        zip[i + at] |= 1;
    }
    let d = only_part(
        &p,
        mail_with_file("enc@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &[], &request(), &out);
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("open.txt")]);
    let doc = got.result.document.as_ref().unwrap();
    let loss = doc
        .losses
        .iter()
        .find(|l| l.what.contains("secret.txt"))
        .unwrap_or_else(|| panic!("no loss for secret.txt: {:#?}", doc.losses));
    assert!(loss.what.contains("encrypted"), "{}", loss.what);
    assert_eq!(loss.why, rezzer_model::LossReason::Encrypted);
    assert_ne!(got.result.completeness, Completeness::Complete);
}

/// A mail that forwards `inner` as `message/rfc822`, or a plain mail when `inner` is `None`.
fn forwarding(n: usize, inner: Option<&str>) -> String {
    let head = format!(
        "From: anne@example.org\r\n\
         Subject: Level {n}\r\n\
         Message-ID: <level{n}@example.org>\r\n\
         MIME-Version: 1.0\r\n"
    );
    match inner {
        None => format!("{head}Content-Type: text/plain\r\n\r\nThe last level.\r\n"),
        Some(inner) => format!(
            "{head}Content-Type: multipart/mixed; boundary=\"f{n}\"\r\n\
             \r\n\
             --f{n}\r\n\
             Content-Type: text/plain\r\n\
             \r\n\
             Forwarding level {n}.\r\n\
             --f{n}\r\n\
             Content-Type: message/rfc822\r\n\
             \r\n\
             {inner}\r\n\
             --f{n}--\r\n"
        ),
    }
}

#[test]
fn forward_is_its_own_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let inner = String::from_utf8(mail("fwd@example.org", &[("plan.txt", "The plan.")])).unwrap();
    let outer = forwarding(0, Some(&inner));
    let mut done = read(&p, outer.into_bytes(), &root);
    assert_eq!(done.derived.len(), 1);
    let d = done.derived.remove(0);
    assert_eq!(d.kind, DerivedKind::Forward);
    let key = d.key.clone();
    let out = MailOut {
        root: &root,
        tmp: None,
        include_hidden: false,
    };
    let got = read_derived(&p, d, &[], &request(), &out);
    assert_eq!(got.result.message, None);
    assert_eq!(got.result.completeness, Completeness::Complete);
    let path = dir.path().join(MAIL_DIR).join(format!("{key}.md"));
    assert_eq!(got.result.main_file.as_deref(), Some(path.as_path()));
    let md = text(&path);
    let head = frontmatter(&md);
    assert!(
        head.contains(&"resource: \"mid:fwd@example.org\""),
        "{head:#?}"
    );
    // Carry 2: named by its key, with the hash of the message bytes.
    let doc = got.result.document.as_ref().unwrap();
    assert_eq!(doc.source.name, key);
    assert_eq!(doc.source.size, inner.len() as u64);
    let parts: Vec<(DerivedKind, Option<&str>, u32)> = got
        .derived
        .iter()
        .map(|d| (d.kind, d.name.as_deref(), d.depth))
        .collect();
    assert_eq!(parts, vec![(DerivedKind::Attachment, Some("plan.txt"), 2)]);
}

/// Reads every part in `derived` and every part they give, depth first; returns each result
/// with the depth of its part.
fn read_every(
    p: &Pipeline,
    derived: Vec<rezzer_mail::Derived>,
    root: &Folder,
) -> Vec<(u32, rezzer_mail::DerivedDone)> {
    let out = MailOut {
        root,
        tmp: None,
        include_hidden: false,
    };
    let mut all = Vec::new();
    let mut stack = derived;
    while let Some(d) = stack.pop() {
        let depth = d.depth;
        let names: Vec<String> = d.name.iter().cloned().collect();
        let mut done = read_derived(p, d, &names, &request(), &out);
        stack.extend(std::mem::take(&mut done.derived));
        all.push((depth, done));
    }
    all
}

#[test]
fn forwards_past_the_depth_limit_are_a_loss() {
    // Five levels of forwards: the mails at depths 0 to 3 are read, the fifth (depth 4) is
    // past the default limit of 3 and is a Warning in the mail at depth 3.
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let mut message = forwarding(4, None);
    for n in (0..4).rev() {
        message = forwarding(n, Some(&message));
    }
    let done = read(&p, message.into_bytes(), &root);
    assert_eq!(done.result.message, None);
    let all = read_every(&p, done.derived, &root);
    let depths: Vec<u32> = all.iter().map(|(d, _)| *d).collect();
    assert_eq!(depths, vec![1, 2, 3]);
    let (_, deepest) = &all[2];
    let doc = deepest.result.document.as_ref().unwrap();
    let loss = doc
        .losses
        .iter()
        .find(|l| l.what.contains("past the limit"))
        .unwrap_or_else(|| panic!("no depth loss: {:#?}", doc.losses));
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    assert!(deepest.derived.is_empty());
    let mails = std::fs::read_dir(dir.path().join(MAIL_DIR))
        .unwrap()
        .count();
    assert_eq!(mails, 4);

    // An attached mail (carry 1) counts the same: with a limit of 1 the outer mail's attached
    // mail is read as a mail; the one attached to it is past the limit, so it is written as a
    // plain attachment document without its own parts, and Warnings say so.
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with_depth(1);
    let third =
        String::from_utf8(mail("third@example.org", &[("deep.txt", "Deep notes.")])).unwrap();
    let second = with_attached_mail("second@example.org", "second.eml", &third);
    let first = with_attached_mail("first@example.org", "first.eml", &second);
    let done = read(&p, first.into_bytes(), &root);
    assert_eq!(done.derived.len(), 1);
    assert_eq!(done.derived[0].kind, DerivedKind::Forward);
    let all = read_every(&p, done.derived, &root);
    let kinds: Vec<u32> = all.iter().map(|(d, _)| *d).collect();
    assert_eq!(kinds, vec![1, 2]);
    let doc = all[0].1.result.document.as_ref().unwrap();
    let loss = doc
        .losses
        .iter()
        .find(|l| l.what.contains("past the limit"))
        .unwrap_or_else(|| panic!("no depth loss: {:#?}", doc.losses));
    assert!(loss.what.contains("second.eml"), "{}", loss.what);
    assert!(
        loss.what.contains("written as an attachment"),
        "{}",
        loss.what
    );
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    // The deep mail is an attachment document: its own part is not derived, a Warning says
    // so, and it links nothing that is not written.
    let deep = &all[1].1;
    assert!(deep.derived.is_empty());
    let deep_doc = deep.result.document.as_ref().unwrap();
    assert!(
        deep_doc
            .losses
            .iter()
            .any(|l| l.severity == rezzer_model::Severity::Warning
                && l.why == rezzer_model::LossReason::Limit
                && l.what
                    .contains("1 part it holds is not read as a document of its own")
                && l.what.contains("read as an attachment")),
        "{:#?}",
        deep_doc.losses
    );
    let deep_md = text(deep.result.main_file.as_deref().unwrap());
    // Only mail/<key>.md carries the mail's identity: the attachment document does not.
    for key in ["mail_id:", "mail_key:", "mail_thread:", "mail_id_from:"] {
        assert!(
            !frontmatter(&deep_md).iter().any(|l| l.starts_with(key)),
            "{key} in {deep_md}"
        );
    }
    assert!(
        deep_md.contains("Deep notes") || deep_md.contains("deep.txt"),
        "{deep_md}"
    );
    assert!(!deep_md.contains("[[attachment/"), "{deep_md}");
    assert!(!deep_md.contains("link: \"attachment/"), "{deep_md}");
    let mails = std::fs::read_dir(dir.path().join(MAIL_DIR))
        .unwrap()
        .count();
    assert_eq!(mails, 2);
    let files = std::fs::read_dir(dir.path().join(ATTACHMENT_DIR))
        .unwrap()
        .count();
    assert_eq!(files, 1);
}

fn out(root: &Folder) -> MailOut<'_> {
    MailOut {
        root,
        tmp: None,
        include_hidden: false,
    }
}

/// The first loss of `done`'s document whose text holds `needle`.
fn loss_with<'a>(done: &'a rezzer_mail::DerivedDone, needle: &str) -> &'a rezzer_model::Loss {
    let doc = done.result.document.as_ref().unwrap();
    doc.losses
        .iter()
        .find(|l| l.what.contains(needle))
        .unwrap_or_else(|| panic!("no loss with {needle}: {:#?}", doc.losses))
}

#[test]
fn a_name_that_says_mail_does_not_make_a_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    // Header-like text: a mail header parser takes it, the detector calls it text.
    let notes = "From: the team\r\nNotes: plans for the year\r\n\r\nWe meet on Monday.";
    let outer = with_attached_mail("fake@example.org", "fake.eml", notes);
    let d = only_part(&p, outer.into_bytes(), &root);
    assert_eq!(d.kind, DerivedKind::Attachment);
    assert_eq!(d.name.as_deref(), Some("fake.eml"));
}

#[test]
fn an_attached_emlx_is_its_own_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let message = mail("apple@example.org", &[("inside.txt", "Inside the emlx.")]);
    let file = emlx(&message, 8590195713);
    let outer = mail_with_file(
        "holds-emlx@example.org",
        "4711.emlx",
        "application/octet-stream",
        &file,
    );
    let d = only_part(&p, outer, &root);
    assert_eq!(d.kind, DerivedKind::Forward);
    assert_eq!(d.mail_format, Some(SourceFormat::Emlx));
    let key = d.key.clone();
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    assert_eq!(got.result.message, None);
    let path = dir.path().join(MAIL_DIR).join(format!("{key}.md"));
    assert_eq!(got.result.main_file.as_deref(), Some(path.as_path()));
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("inside.txt")]);
    assert!(!dir.path().join(ATTACHMENT_DIR).exists());
}

/// `message` as an mbox: each with a `From ` line before it.
fn mbox_of(messages: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for m in messages {
        out.extend_from_slice(b"From anne@example.org Mon Dec  7 09:30:00 2026\r\n");
        out.extend_from_slice(m);
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[test]
fn an_mbox_of_one_mail_is_that_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let message = mail("saved@example.org", &[("kept.txt", "Kept.")]);
    let file = mbox_of(&[&message]);
    let outer = mail_with_file(
        "holds-mbox@example.org",
        "saved.eml",
        "application/octet-stream",
        &file,
    );
    let d = only_part(&p, outer, &root);
    assert_eq!(d.kind, DerivedKind::Forward, "{d:?}");
    assert_eq!(d.mail_format, Some(SourceFormat::Eml));
    let key = d.key.clone();
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    assert_eq!(got.result.message, None);
    let md = text(&dir.path().join(MAIL_DIR).join(format!("{key}.md")));
    assert!(
        frontmatter(&md).contains(&"resource: \"mid:saved@example.org\""),
        "{md}"
    );
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("kept.txt")]);
}

#[test]
fn an_mbox_of_two_mails_stays_an_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let one = mail("one-of-two@example.org", &[]);
    let two = mail("two-of-two@example.org", &[]);
    let file = mbox_of(&[&one, &two]);
    let outer = mail_with_file(
        "holds-two@example.org",
        "box.mbox",
        "application/mbox",
        &file,
    );
    let d = only_part(&p, outer, &root);
    assert_eq!(d.kind, DerivedKind::Attachment);
    assert_eq!(d.mail_format, None);
}

#[test]
fn a_mail_with_its_holders_key_is_not_derived() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    // An attached copy with the holder's Message-ID: kept as a plain attachment (ruled
    // concern 4 of Task 14), never as the holder's mail.
    let copy = String::from_utf8(mail("self@example.org", &[])).unwrap();
    let outer = with_attached_mail("self@example.org", "copy.bin", &copy);
    let done = read(&p, outer.into_bytes(), &root);
    assert_eq!(done.derived.len(), 1, "{:?}", done.derived);
    assert_eq!(done.derived[0].kind, DerivedKind::Attachment);
    assert_eq!(done.derived[0].mail_format, None);
    assert!(matches!(&done.derived[0].bytes, DerivedBytes::Memory(b) if b == copy.as_bytes()));
    let key = done.facts.as_ref().unwrap().key.clone();
    let doc = done.result.document.as_ref().unwrap();
    let loss = doc
        .losses
        .iter()
        .find(|l| l.what.contains("own key") && l.what.contains("kept as a plain attachment"))
        .unwrap_or_else(|| panic!("no own-key loss: {:#?}", doc.losses));
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    // The mail reader did read the attached mail (its fields are shown); what does not happen
    // is a mail document of its own, and the loss says so.
    assert!(
        loss.what.contains("not written as a mail of its own"),
        "{}",
        loss.what
    );
    assert!(!loss.what.contains("not read as a mail"), "{}", loss.what);
    let md = text(&dir.path().join(MAIL_DIR).join(format!("{key}.md")));
    assert!(md.contains("See attached."), "{md}");
    assert!(!md.contains(&format!("[[mail/{key}]]")), "{md}");
    let target = format!("[[attachment/{}]]", done.derived[0].key);
    assert!(md.contains(&target), "{md}");

    // A message/rfc822 forward with the holder's Message-ID.
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let inner = forwarding(7, None);
    let outer = forwarding(7, Some(&inner));
    let done = read(&p, outer.into_bytes(), &root);
    assert!(done.derived.is_empty(), "{:?}", done.derived);
    let doc = done.result.document.as_ref().unwrap();
    assert!(
        doc.losses.iter().any(|l| l.what.contains("own key")),
        "{:#?}",
        doc.losses
    );
}

#[test]
fn zip_members_past_the_nested_limit_are_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with(|l| l.max_nested_container_bytes = 20);
    let zip = zip_of(&[
        ("a.txt", b"Alpha notes."),
        ("b.txt", b"Beta notes, longer."),
    ]);
    let d = only_part(
        &p,
        mail_with_file("nested@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("a.txt")]);
    let loss = loss_with(&got, "b.txt");
    assert_eq!(loss.why, rezzer_model::LossReason::Limit);
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    assert!(loss.what.contains("20 bytes"), "{}", loss.what);
}

/// A ZIP of `(name, bytes)` members, deflated.
fn zip_deflated(members: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in members {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_zip_member_over_the_file_limit_is_a_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with(|l| l.max_file_bytes = 2000);
    let big = vec![b'x'; 3000];
    let zip = zip_deflated(&[("big.txt", &big), ("small.txt", b"Small.")]);
    let d = only_part(
        &p,
        mail_with_file("filelimit@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("small.txt")]);
    let loss = loss_with(&got, "big.txt");
    assert_eq!(loss.why, rezzer_model::LossReason::Limit);
    assert!(loss.what.contains("3000"), "{}", loss.what);
}

#[test]
fn hidden_zip_members_are_read_only_when_asked() {
    let p = pipeline();
    let zip = zip_of(&[(".DS_Store", b"finder data"), ("seen.txt", b"Seen.")]);
    for include_hidden in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = Folder::create(dir.path()).unwrap();
        let d = only_part(
            &p,
            mail_with_file("hidden@example.org", "pack.zip", "application/zip", &zip),
            &root,
        );
        let out = MailOut {
            root: &root,
            tmp: None,
            include_hidden,
        };
        let got = read_derived(&p, d, &[], &request(), &out);
        let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
        if include_hidden {
            assert_eq!(names, vec![Some(".DS_Store"), Some("seen.txt")]);
        } else {
            assert_eq!(names, vec![Some("seen.txt")]);
            let loss = loss_with(&got, ".DS_Store");
            assert!(loss.what.contains("hidden"), "{}", loss.what);
        }
    }
}

#[test]
fn same_bytes_in_a_zip_are_one_part_with_every_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline();
    let zip = zip_of(&[("one/same.txt", b"Same."), ("two/other.txt", b"Same.")]);
    let d = only_part(
        &p,
        mail_with_file("same@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    assert_eq!(got.derived.len(), 1);
    let part = &got.derived[0];
    assert_eq!(part.name.as_deref(), Some("same.txt"));
    assert_eq!(part.more_names, vec!["other.txt".to_string()]);
    let key = part.key.clone();
    let part = got.derived.into_iter().next().unwrap();
    let done = read_derived(&p, part, &[], &request(), &out(&root));
    assert_eq!(done.result.message, None);
    let md = text(&dir.path().join(ATTACHMENT_DIR).join(format!("{key}.md")));
    assert!(
        frontmatter(&md).contains(&"attachment_names: [\"other.txt\", \"same.txt\"]"),
        "{md}"
    );
}

#[test]
fn parts_past_the_depth_limit_in_zips_and_pdfs_are_a_loss() {
    // Limit 2: the mail (0), its ZIP (1), the ZIP's members (2) are read; what they hold (3)
    // is not.
    let p = pipeline_with_depth(2);
    let inner = zip_of(&[("deep.txt", b"Deep.")]);
    let pdf = corpus("pdf/pypdf-attachment.pdf");
    let outer = zip_of(&[("inner.zip", &inner), ("report.pdf", &pdf)]);
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let d = only_part(
        &p,
        mail_with_file("deepzip@example.org", "pack.zip", "application/zip", &outer),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    assert_eq!(got.derived.len(), 2);
    let mut by_name: std::collections::BTreeMap<String, rezzer_mail::DerivedDone> =
        std::collections::BTreeMap::new();
    for d in got.derived {
        assert_eq!(d.depth, 2);
        let name = d.name.clone().unwrap();
        by_name.insert(name, read_derived(&p, d, &[], &request(), &out(&root)));
    }
    // The inner ZIP lists its member, does not derive it, and says why.
    let zip = &by_name["inner.zip"];
    assert!(zip.derived.is_empty());
    let loss = loss_with(zip, "past the limit");
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    let md = text(zip.result.main_file.as_deref().unwrap());
    assert!(md.contains("| deep.txt | 5 |"), "{md}");
    // The PDF keeps its embedded file as an asset and says why.
    let pdf = &by_name["report.pdf"];
    assert!(pdf.derived.is_empty());
    let loss = loss_with(pdf, "past the limit");
    assert_eq!(loss.severity, rezzer_model::Severity::Warning);
    let doc = pdf.result.document.as_ref().unwrap();
    assert!(doc.assets.iter().any(|a| a.id == "attachment-1"));
}

#[test]
fn hidden_members_do_not_spend_the_in_memory_total() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with(|l| l.max_nested_container_bytes = 25);
    let zip = zip_of(&[(".big/x.bin", &[b'x'; 20]), ("a.txt", b"Alpha notes.")]);
    let d = only_part(
        &p,
        mail_with_file(
            "hidden-total@example.org",
            "pack.zip",
            "application/zip",
            &zip,
        ),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    let names: Vec<Option<&str>> = got.derived.iter().map(|d| d.name.as_deref()).collect();
    assert_eq!(names, vec![Some("a.txt")]);
    let doc = got.result.document.as_ref().unwrap();
    assert!(
        !doc.losses.iter().any(|l| l.what.contains("allowed in all")),
        "{:#?}",
        doc.losses
    );
}

#[test]
fn past_the_depth_limit_every_member_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with(|l| {
        l.max_container_depth = 1;
        l.max_nested_container_bytes = 20;
    });
    let zip = zip_of(&[
        ("a.txt", b"Alpha notes."),
        ("b.txt", b"Beta notes, longer."),
    ]);
    let d = only_part(
        &p,
        mail_with_file(
            "deep-total@example.org",
            "pack.zip",
            "application/zip",
            &zip,
        ),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    assert!(got.derived.is_empty());
    let md = text(got.result.main_file.as_deref().unwrap());
    assert!(md.contains("| a.txt | 12 |"), "{md}");
    assert!(md.contains("| b.txt | 19 |"), "{md}");
    assert!(!md.contains("allowed in all"), "{md}");
    let loss = loss_with(&got, "past the limit");
    assert!(loss.what.starts_with("2 members lie"), "{}", loss.what);
}

#[test]
fn one_member_past_the_limit_is_said_in_the_singular() {
    let dir = tempfile::tempdir().unwrap();
    let root = Folder::create(dir.path()).unwrap();
    let p = pipeline_with_depth(1);
    let zip = zip_of(&[("a.txt", b"Alpha notes.")]);
    let d = only_part(
        &p,
        mail_with_file("one-deep@example.org", "pack.zip", "application/zip", &zip),
        &root,
    );
    let got = read_derived(&p, d, &[], &request(), &out(&root));
    let loss = loss_with(&got, "past the limit");
    assert!(loss.what.starts_with("1 member lies"), "{}", loss.what);
}
