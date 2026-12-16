// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Dumps the part trees mail-parser builds for a corpus folder and for generated messages,
//! one line per message, so that two builds (published and vendored) can be diffed.
//! Usage: mail-parser-diff <corpus folder> <generated count> > dump.txt

use mail_parser::{Message, MessageParser, PartKind};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn kind(kind: PartKind<'_>) -> &'static str {
    match kind {
        PartKind::Text => "text",
        PartKind::Html => "html",
        PartKind::Binary => "binary",
        PartKind::InlineBinary => "inline",
        PartKind::Multipart => "multipart",
        PartKind::Message(_) => "message",
    }
}

fn dump(message: &Message<'_>, out: &mut String) {
    for nested in message.messages() {
        let ids = |parts: &mut dyn Iterator<Item = mail_parser::MessagePart<'_>>| {
            parts.map(|part| part.id().to_string()).collect::<Vec<_>>().join(",")
        };
        let _ = write!(
            out,
            "M{} root={} text=[{}] html=[{}] att=[{}]; ",
            nested.id(),
            nested.root_part().id(),
            ids(&mut nested.text_body()),
            ids(&mut nested.html_body()),
            ids(&mut nested.attachments()),
        );
    }
    for part in message.parts() {
        let content_type = part.content_type().map(|ct| {
            let params: Vec<String> = ct.attributes().map(|(n, v)| format!("{n}={v}")).collect();
            format!("{}/{:?};{}", ct.ctype(), ct.subtype(), params.join(";"))
        });
        let _ = write!(
            out,
            "P{} m={} parent={:?} kind={} off={}/{}/{} flags={:?} enc={:?} ct={:?} b={:?} h={} kids=[{}] role={:?}; ",
            part.id(),
            part.message().id(),
            part.parent().map(|p| p.id()),
            kind(part.kind()),
            part.offset_header(),
            part.offset_body(),
            part.offset_end(),
            part.flags().names().collect::<Vec<_>>(),
            part.encoding(),
            content_type,
            part.boundary(),
            part.headers().len(),
            part.children().map(|c| c.id().to_string()).collect::<Vec<_>>().join(","),
            part.role(),
        );
    }
}

fn parsers() -> [(&'static str, MessageParser); 2] {
    [
        ("default", MessageParser::new()),
        (
            "mimeparts",
            MessageParser::new()
                .max_depth(5)
                .max_parts(10_002)
                .max_encoded_nesting(0),
        ),
    ]
}

fn line(name: &str, input: &[u8]) -> String {
    let mut out = format!("{name}: ");
    for (label, parser) in parsers() {
        let _ = write!(out, "[{label}] ");
        match parser.parse(input) {
            Some(message) => dump(&message, &mut out),
            None => out.push_str("none "),
        }
    }
    out
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_none_or(|ext| ext != "json") {
            out.push(path);
        }
    }
}

/// A small deterministic generator (xorshift), so both builds see the same messages.
pub struct Rng(pub u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const BOUNDARIES: &[&str] = &["a", "b", "ab", "B c", "a-", "x"];

pub fn generated(rng: &mut Rng) -> Vec<u8> {
    let mut m = String::new();
    let lines = 1 + rng.below(60);
    let eol = if rng.below(2) == 0 { "\n" } else { "\r\n" };
    for _ in 0..lines {
        let b = BOUNDARIES[rng.below(BOUNDARIES.len())];
        let line = match rng.below(22) {
            0 | 1 => format!("Content-Type: multipart/mixed; boundary=\"{b}\""),
            2 => format!("Content-Type: multipart/alternative; boundary=\"{b}\""),
            3 => format!("Content-Type: multipart/related; boundary=\"{b}\"; type=\"text/html\""),
            4 => "Content-Type: text/plain; charset=utf-8".to_string(),
            5 => "Content-Type: text/html".to_string(),
            6 => "Content-Type: message/rfc822".to_string(),
            7 => "Content-Transfer-Encoding: base64".to_string(),
            8 => "Content-Transfer-Encoding: quoted-printable".to_string(),
            9 | 10 => String::new(),
            11 | 12 => format!("--{b}"),
            13 => format!("--{b}--"),
            14 => format!("x--{b}"),
            15 => format!("x--{b}--"),
            16 => "Subject: =?utf-8?q?caf=C3=A9?=".to_string(),
            17 => " folded continuation".to_string(),
            18 => "aGVsbG8gd29ybGQ=".to_string(),
            19 => "Content-Disposition: attachment; filename=\"a.bin\"".to_string(),
            20 => format!("--{b}-- epilogue"),
            _ => "some body text".to_string(),
        };
        m.push_str(&line);
        m.push_str(eol);
    }
    if rng.below(4) == 0 {
        m.pop();
    }
    m.into_bytes()
}

/// Sibling multiparts with mid-line delimiters before a far line delimiter (S1), and
/// boundaries that never occur (S2), in sizes around the default budgets.
pub fn shapes() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for parts in [1, 2, 3, 5, 8, 20, 60] {
        for filler in [0, 10, 100, 1000] {
            let mut s1 = String::from("Content-Type: multipart/mixed; boundary=O\n\n--O\nContent-Type: multipart/mixed; boundary=X\n\nx--X\n");
            let mut s2 = String::from("Content-Type: multipart/mixed; boundary=O\n\nx--O\n");
            let mut s3 = s1.clone();
            for i in 0..parts {
                s1.push_str(&format!("Content-Type: multipart/mixed; boundary=Y{i}\n\nx--X\n"));
                s2.push_str(&format!("Content-Type: multipart/mixed; boundary=Z{i}\n\nx--O\n"));
                s3.push_str(&format!("Content-Type: multipart/mixed; boundary=Y{i}\n\nx--Y{i}\ninner\nx--Y{i}--\nx--X\n"));
            }
            for s in [&mut s1, &mut s2, &mut s3] {
                for _ in 0..filler {
                    s.push_str("filler line\n");
                }
            }
            s1.push_str("\n--O--\n");
            s3.push_str("\n--O--\n");
            out.push((format!("s1-{parts}-{filler}"), s1.into_bytes()));
            out.push((format!("s2-{parts}-{filler}"), s2.into_bytes()));
            out.push((format!("s3-{parts}-{filler}"), s3.into_bytes()));
        }
    }
    out
}

pub fn main() {
    let mut args = std::env::args().skip(1);
    let corpus = PathBuf::from(args.next().expect("corpus folder"));
    let count: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(10_000);
    let mut paths = Vec::new();
    files(&corpus, &mut paths);
    for path in &paths {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let name = path.strip_prefix(&corpus).unwrap_or(path).display().to_string();
        println!("{}", line(&name, &bytes));
    }
    for (name, bytes) in shapes() {
        println!("{}", line(&name, &bytes));
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for index in 0..count {
        let bytes = generated(&mut rng);
        println!("{}", line(&format!("gen-{index}"), &bytes));
    }
}
