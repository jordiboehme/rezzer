// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Memory check in its own test binary: it installs a counting allocator. A line of many MiB
//! without a newline must not be held whole.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{BufReader, Read};
use std::sync::atomic::{AtomicUsize, Ordering};

use mailstore::{LINE_PIECE_BYTES, MboxCaps, MboxEvent, Splitter};

struct Counting;
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let now = CURRENT.fetch_add(l.size(), Ordering::Relaxed) + l.size();
        PEAK.fetch_max(now, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        CURRENT.fetch_sub(l.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let now = CURRENT.fetch_add(new, Ordering::Relaxed) + new;
        CURRENT.fetch_sub(l.size(), Ordering::Relaxed);
        PEAK.fetch_max(now, Ordering::Relaxed);
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static A: Counting = Counting;

const LONG: u64 = 48 * 1024 * 1024;
const HEAD: usize = 256 * 1024;

/// A message whose header line runs on for 48 MiB without a newline, then a "From " line of
/// 48 MiB, made on the fly so the test holds none of it.
fn reader() -> impl std::io::BufRead {
    let first = &b"From - Wed Jan 01 12:00:00 2020\nSubject: "[..];
    let long_header = std::io::repeat(b'h').take(LONG);
    let second = &b"\nFrom "[..];
    let long_from = std::io::repeat(b'f').take(LONG);
    BufReader::new(first.chain(long_header).chain(second).chain(long_from))
}

fn run(max_message_bytes: u64) -> (Vec<MboxEvent>, usize) {
    let caps = MboxCaps {
        max_message_bytes,
        max_head_bytes: HEAD,
    };
    let mut events = Vec::with_capacity(4);
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    for e in Splitter::new(reader(), caps) {
        events.push(e.expect("in-memory reader"));
    }
    let extra = PEAK.load(Ordering::Relaxed) - base;
    (events, extra)
}

#[test]
fn a_long_line_is_not_held_whole() {
    let total = 32 + 9 + LONG + 6 + LONG;
    // Bound: the head (while it grows, its old and new buffer for a moment, at most 1.5
    // times the cap), one line piece, the reader's buffer and the hasher, with slack. Far
    // below the 96 MiB the two long lines hold.
    let bound = 2 * HEAD + LINE_PIECE_BYTES + 64 * 1024;

    let (events, extra) = run(u64::MAX);
    assert!(extra < bound, "extra heap: {extra} bytes");
    let MboxEvent::Message(m) = &events[1] else {
        panic!("{events:?}")
    };
    assert_eq!(m.len, total);
    assert_eq!(m.head.len(), HEAD);
    assert!(matches!(
        events[0],
        MboxEvent::UndatedFrom {
            index: Some(0),
            line: 3
        }
    ));
    assert_eq!(events.len(), 2);

    let (events, extra) = run(1024 * 1024);
    assert!(extra < bound, "extra heap: {extra} bytes");
    assert_eq!(
        events.last(),
        Some(&MboxEvent::TooLarge {
            index: 0,
            offset: 0,
            len: total
        })
    );
}
