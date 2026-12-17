// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small HTTP/1.1 server on 127.0.0.1 for the download tests. Plain http, one connection at
//! a time, `Connection: close` on every answer, so each request is one connection.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// How the server misbehaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Mode {
    /// Every answer is complete and right.
    Normal,
    /// The first request gets this many body bytes, then the connection closes. Later
    /// requests are normal.
    DropOnceAfter(usize),
    /// Every request gets half of what it asked for (at least one byte), then the connection
    /// closes.
    DropAlways,
    /// The first this many requests get half of what they asked for, then the connection
    /// closes. Later requests are normal.
    DropFirst(usize),
    /// Every body has its first byte changed; the length is right.
    Corrupt,
    /// The Range header is ignored: every answer is a 200 with the whole file.
    IgnoreRange,
    /// The first request gets this many body bytes, then nothing, and the connection stays
    /// open. Later requests are normal.
    StallOnceAfter(usize),
    /// Every request gets half of what it asked for (at least one byte), then nothing, and
    /// the connection stays open.
    StallAlways,
    /// Every answer is complete, then the connection stays open without more bytes.
    HoldAfterBody,
}

/// How long a stalled connection is held open: far longer than any timeout a test injects.
/// The test process ends before it runs out.
const HOLD: Duration = Duration::from_secs(600);

/// One request as the server saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub path: String,
    pub range: Option<String>,
}

pub struct FakeServer {
    pub port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl FakeServer {
    /// Serves `files` (path without the leading slash, bytes) until the test process ends.
    pub fn start(files: Vec<(String, Vec<u8>)>, mode: Mode) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let count = Arc::new(AtomicUsize::new(0));
        let files = Arc::new(files);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let n = count.fetch_add(1, Ordering::SeqCst);
                // One thread per connection, so a held connection does not block the next.
                let files = Arc::clone(&files);
                let log = Arc::clone(&log);
                thread::spawn(move || answer(stream, &files, mode, n, &log));
            }
        });
        FakeServer { port, seen }
    }

    /// Every request so far, in order.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The requests for one path, in order.
    pub fn seen_for(&self, path: &str) -> Vec<Seen> {
        self.seen().into_iter().filter(|s| s.path == path).collect()
    }
}

fn answer(
    mut stream: TcpStream,
    files: &[(String, Vec<u8>)],
    mode: Mode,
    n: usize,
    log: &Mutex<Vec<Seen>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .trim_start_matches('/')
        .to_string();
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_string());
        }
    }
    log.lock().unwrap().push(Seen {
        path: path.clone(),
        range: range.clone(),
    });

    let Some((_, body)) = files.iter().find(|(p, _)| *p == path) else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let mut body = body.clone();
    if mode == Mode::Corrupt && !body.is_empty() {
        body[0] ^= 0xff;
    }
    let start = range
        .as_deref()
        .filter(|_| mode != Mode::IgnoreRange)
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.strip_suffix('-'))
        .and_then(|r| r.parse::<usize>().ok());
    let head = match start {
        Some(s) if s >= body.len() => {
            let _ = write!(
                stream,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                body.len()
            );
            return;
        }
        Some(s) => format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {s}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len() - 1,
            body.len(),
            body.len() - s
        ),
        None => format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ),
    };
    let rest = &body[start.unwrap_or(0)..];
    let half = (rest.len() / 2).max(1);
    let cut = match mode {
        Mode::DropOnceAfter(k) if n == 0 => Some(k.min(rest.len())),
        Mode::DropAlways => Some(half),
        Mode::DropFirst(k) if n < k => Some(half),
        Mode::StallOnceAfter(k) if n == 0 => Some(k.min(rest.len())),
        Mode::StallAlways => Some(half),
        _ => None,
    };
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&rest[..cut.unwrap_or(rest.len())]);
    let _ = stream.flush();
    let hold = match mode {
        Mode::StallOnceAfter(_) => n == 0,
        Mode::StallAlways | Mode::HoldAfterBody => true,
        _ => false,
    };
    if hold {
        thread::sleep(HOLD);
    }
    // Dropping the stream closes the connection, also in the middle of a body.
}
