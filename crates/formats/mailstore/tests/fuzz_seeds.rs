// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs the bodies of the `mailstore_mbox` and `mailstore_emlx` fuzz targets on stable: on a
//! fixed number of seeded inputs and a few made by hand, no corpus files. They assert what the
//! bodies assert (no panic, the events of a split cover the file, each hash is the hash of the
//! unquoted contents, the line pieces grow with the length; a frame holds the count's bytes).

#[path = "../../../../fuzz/fuzz_targets/common/mailstore_mbox.rs"]
mod mbox;

#[path = "../../../../fuzz/fuzz_targets/common/mailstore_emlx.rs"]
mod emlx;

/// Longest seeded input.
const MAX_LEN: u64 = 4_096;

/// Seeded inputs per body.
const INPUTS: u64 = 2_000;

struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

/// Pieces the seeded inputs are made of, so that the dice meet separators, quoted lines, header
/// blocks and count lines, not only noise.
const PIECES: [&[u8]; 14] = [
    b"From a@example.org Tue Dec  1 10:00:00 2026\n",
    b"From a@example.org Tue Dec  1 10:00 2026\n",
    b"From jdoe at example.org Tue Dec  1 10:00:00 2026 remote from x\n",
    b"From prose without a date\n",
    b">From quoted\n",
    b">>From twice\n",
    b"Subject: x\nMessage-ID: <a@example.org>\n",
    b"\n",
    b"\r\n",
    b"body line\n",
    b"\xEF\xBB\xBF",
    b"  12  \r\n",
    b"<?xml version=\"1.0\"?><plist></plist>",
    b"9999999999999999999999\n",
];

fn seeded(seed: u64) -> Vec<Vec<u8>> {
    let mut d = Dice(seed);
    (0..INPUTS)
        .map(|_| {
            let len = d.next() % (MAX_LEN + 1);
            let mut input = vec![d.next() as u8];
            while (input.len() as u64) < len {
                if d.next().is_multiple_of(3) {
                    input.push(d.next() as u8);
                } else {
                    input.extend_from_slice(PIECES[(d.next() % PIECES.len() as u64) as usize]);
                }
            }
            input
        })
        .collect()
}

/// Runs `body` on every input on a thread: a run that does not end fails the test after a few
/// minutes instead of holding the run.
fn on_a_thread<T: Send + 'static>(inputs: Vec<Vec<u8>>, body: fn(&[u8]) -> T) -> Vec<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out: Vec<T> = inputs.iter().map(|i| body(i)).collect();
        let _ = tx.send(out);
    });
    rx.recv_timeout(std::time::Duration::from_secs(300))
        .expect("the runs end")
}

#[test]
fn the_mbox_body_holds_on_seeded_inputs() {
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0xFF],
        b"\xFFFrom a@example.org Tue Dec  1 10:00:00 2026\nSubject: x\n\nbody\n".to_vec(),
        b"\x00\xEF\xBB\xBFFrom a@example.org Tue Dec  1 10:00:00 2026\n\n>From x\n\n".to_vec(),
        [b"\x10".as_slice(), &b"From ".repeat(400)].concat(),
        [b"\xF0".as_slice(), &b">".repeat(5_000)].concat(),
        [b"\x00".as_slice(), &b"x".repeat(5_000), b"\n"].concat(),
    ];
    inputs.extend(seeded(23));
    let pieces = on_a_thread(inputs, mbox::run);
    assert!(pieces.iter().any(|p| *p > 0));
}

#[test]
fn the_emlx_body_holds_on_seeded_inputs() {
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"\x00".to_vec(),
        b"\x00  5 \r\nhello<?xml version=\"1.0\"?>".to_vec(),
        b"\x01 5\nhello".to_vec(),
        b"\x02 6\nhello".to_vec(),
        b"\x05 +5\nhello".to_vec(),
        b"\x00 99999999999999999999999\nx".to_vec(),
        b"\x03../..".to_vec(),
    ];
    inputs.extend(seeded(29));
    let framed = on_a_thread(inputs, emlx::run);
    assert!(framed.iter().any(|f| *f) && framed.iter().any(|f| !f));
}
