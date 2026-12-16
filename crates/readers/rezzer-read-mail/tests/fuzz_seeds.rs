// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs the body of the `mail_read` fuzz target on stable: on a fixed number of seeded inputs
//! and a few made by hand, no corpus files. It asserts what the body asserts (no panic, every
//! part handed on once with its hash and a safe key, no forward past a depth limit of 0, the
//! MIME work within the reader's search budget).

#[path = "../../../../fuzz/fuzz_targets/common/mail_read.rs"]
mod read;

/// Longest seeded input.
const MAX_LEN: u64 = 4_096;

/// Seeded inputs.
const INPUTS: u64 = 1_000;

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

/// Pieces the seeded inputs are made of: header fields, MIME structure with a few boundaries,
/// encodings and forwards, so that the dice meet parts, not only a broken header.
const PIECES: [&[u8]; 18] = [
    b"From: Anne <anne@example.org>\r\n",
    b"To: b@example.net, \"Q, R\" <q@example.net>\r\n",
    b"Subject: =?utf-8?B?w6k=?= x\r\n",
    b"Message-ID: <a@example.org>\r\n",
    b"References: <a@example.org> <b@example.org>\r\n",
    b"Date: Tue, 1 Dec 2026 10:00:00 +0000\r\n",
    b"MIME-Version: 1.0\r\n",
    b"Content-Type: multipart/mixed; boundary=\"b\"\r\n",
    b"Content-Type: multipart/alternative; boundary=c\r\n",
    b"Content-Type: message/rfc822\r\n",
    b"Content-Type: text/plain; charset=iso-2022-jp\r\n",
    b"Content-Transfer-Encoding: base64\r\n",
    b"Content-Disposition: attachment; filename=\"a.txt\"\r\n",
    b"\r\n",
    b"--b\r\n",
    b"--c\r\n",
    b"--b--\r\n",
    b"w6kgaGVsbG8=\r\n",
];

#[test]
fn the_read_body_holds_on_seeded_inputs() {
    let forward = [
        b"\x06".as_slice(),
        b"From: a@example.org\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\
          Content-Type: message/rfc822\r\n\r\nFrom: c@example.org\r\nSubject: in\r\n\r\nx\r\n\
          --b--\r\n",
    ]
    .concat();
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0],
        vec![1; 2_048],
        forward.clone(),
        [&[0u8][..], &forward[1..]].concat(),
        [
            b"\x00".as_slice(),
            &b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n".repeat(60),
        ]
        .concat(),
    ];
    let mut d = Dice(37);
    for _ in 0..INPUTS {
        let len = d.next() % (MAX_LEN + 1);
        let mut input = vec![d.next() as u8];
        while (input.len() as u64) < len {
            if d.next().is_multiple_of(4) {
                input.push(d.next() as u8);
            } else {
                input.extend_from_slice(PIECES[(d.next() % PIECES.len() as u64) as usize]);
            }
        }
        inputs.push(input);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let counted = inputs.iter().filter(|i| read::run(i).is_some()).count();
        let _ = tx.send(counted);
    });
    let counted = rx
        .recv_timeout(std::time::Duration::from_secs(300))
        .expect("the reads end");
    assert!(
        cfg!(not(debug_assertions)) || counted > 0,
        "no read was counted"
    );
}
