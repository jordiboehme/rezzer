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
    let config = Config {
        cache: false,
        ..Config::default()
    };
    Pipeline::new(config, registry)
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
    let out = MailOut { root, tmp: None };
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
                    .to_string();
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
    let out = MailOut { root, tmp: None };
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

/// Known limit, kept as evidence: the pipeline removes stale parts only when they were written
/// for the same source (`files::remove_stale` with `Stale::Parts`), not when the caller owns
/// them, so the parts of another source of the same mail that the new read does not write
/// stay behind. Task 16-1 (or a pipeline change) must remove them.
#[test]
#[ignore = "pipeline limit: stale parts of another source of the same key are not removed"]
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
