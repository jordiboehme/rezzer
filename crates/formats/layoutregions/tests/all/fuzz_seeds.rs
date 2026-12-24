// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs the body of the `layoutregions_page` fuzz target on stable: on a fixed number of
//! seeded inputs and a few made by hand, no corpus files. It asserts what the body asserts (no
//! panic, every usable run in one decision and every unusable one in none with one `Damaged`
//! issue, every region in one place, the work bound of each read).

#[path = "../../../../../fuzz/fuzz_targets/common/layoutregions_page.rs"]
mod page;

/// Longest seeded input: enough bytes for the most runs, rules, boxes and given regions.
const MAX_LEN: u64 = 2_048;

/// Seeded pages for the page body.
const PAGES: u64 = 1_000;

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

/// The page body on seeded inputs and a few made by hand (places and sizes that are no number,
/// zero and negative sizes). On a thread: a read that does not end fails the test after a few
/// minutes instead of holding the run.
#[test]
fn the_page_body_holds_on_seeded_inputs() {
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0xFF; 1_024],
        vec![0; 1_024],
        vec![40; 1_024],
        // Every length any bit pattern: byte 0 picks it, the next four are a NaN.
        [0u8, 0, 0, 0xC0, 0x7F].repeat(200),
        [0u8, 0, 0, 0x80, 0x7F].repeat(200),
        [0u8, 0, 0, 0x80, 0xFF].repeat(200),
        [0u8, 5, 0, 0, 0].repeat(200),
    ];
    let mut d = Dice(31);
    for _ in 0..PAGES {
        let len = d.next() % (MAX_LEN + 1);
        inputs.push((0..len).map(|_| d.next() as u8).collect());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut counted = 0usize;
        for data in &inputs {
            counted += usize::from(page::run(data).is_some());
        }
        let _ = tx.send(counted);
    });
    let counted = rx
        .recv_timeout(std::time::Duration::from_secs(300))
        .expect("the page reads end");
    // A test build counts work steps: every read was held to its work bound.
    assert!(
        cfg!(not(debug_assertions)) || counted > 0,
        "no read was counted"
    );
}
