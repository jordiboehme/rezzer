// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Codes are written in the test with rxing's own writer and drawn into pictures.

use std::time::{Duration, Instant};

use barcodes::encode::{self, Modules, Options};
use barcodes::{Limits, Payload, Picture, Pixels, Scan, Stop, Symbology, Worker, decode};

fn modules(s: Symbology, text: &str, ec: Option<&str>) -> Modules {
    encode::text(
        s,
        text,
        &Options {
            error_correction: ec.map(str::to_string),
        },
    )
    .expect("encode")
}

/// The default limits with 60 s a picture, a safety stop with room for any machine (the
/// slowest scan here took 8.25 s under load): what a scan finds must not depend on the
/// machine's speed or load (the default 10 s ran out under load). Work bounds are checked by
/// counted decoder calls ([`barcodes::work_steps`]), not by time.
fn unhurried() -> Limits {
    Limits {
        time: Duration::from_secs(60),
        parts_time: Duration::from_secs(60),
        ..Limits::default()
    }
}

fn scan_gray(gray: &[u8], w: u32, h: u32) -> Scan {
    decode(
        &Picture {
            pixels: Pixels::Gray(gray),
            width: w,
            height: h,
        },
        &unhurried(),
    )
    .expect("scan")
}

fn scan_rgba(rgba: &[u8], w: u32, h: u32) -> Scan {
    decode(
        &Picture {
            pixels: Pixels::Rgba(rgba),
            width: w,
            height: h,
        },
        &unhurried(),
    )
    .expect("scan")
}

/// Runs `f` and gives its result with the decoder calls it made ([`barcodes::work_steps`],
/// `None` in a release build, which does not count them).
fn counted<T>(f: impl FnOnce() -> T) -> (T, Option<u64>) {
    let before = barcodes::work_steps();
    let out = f();
    (out, before.zip(barcodes::work_steps()).map(|(b, a)| a - b))
}

/// Checks that the decoder calls lie in `range` (in a debug build, which counts them).
fn assert_steps(what: &str, steps: Option<u64>, range: std::ops::RangeInclusive<u64>) {
    eprintln!("{what}: {steps:?} decoder calls");
    if cfg!(debug_assertions) {
        assert!(
            steps.is_some_and(|n| range.contains(&n)),
            "{what}: {steps:?} decoder calls, expected {range:?}"
        );
    } else {
        assert_eq!(steps, None);
    }
}

/// The wall-clock stop of the tests that time a call: far above any machine, so only a hang
/// fails it. The work itself is bounded by counted decoder calls.
const SAFETY: Duration = Duration::from_secs(60);

fn texts(scan: &Scan) -> Vec<(Symbology, String)> {
    let mut out: Vec<(Symbology, String)> = scan
        .codes
        .iter()
        .map(|c| match &c.payload {
            Payload::Text(t) => (c.symbology, t.clone()),
            other => (c.symbology, format!("{other:?}")),
        })
        .collect();
    out.sort();
    out
}

/// Gray pixels as RGBA, dark pixels in `ink`, light ones in `paper` (with alpha).
fn colored(gray: &[u8], ink: [u8; 4], paper: [u8; 4]) -> Vec<u8> {
    gray.iter()
        .flat_map(|&v| if v < 128 { ink } else { paper })
        .collect()
}

const URL: &str = "https://example.org/ticket/A1B2C3";

#[test]
fn qr_with_a_colored_logo_over_15_percent_is_read_at_q_and_h() {
    for ec in ["Q", "H"] {
        let m = modules(Symbology::QrCode, URL, Some(ec));
        let (gray, w, h) = m.gray(4, 4, 0);
        let mut rgba = colored(&gray, [0, 0, 0, 255], [255, 255, 255, 255]);
        // A red logo over 15 % of the code's area, in the middle.
        let code = (m.width * 4) as f64;
        let side = (code * code * 0.15).sqrt() as u32;
        let (x0, y0) = ((w - side) / 2, (h - side) / 2);
        for y in y0..y0 + side {
            for x in x0..x0 + side {
                let at = ((y * w + x) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(&[220, 40, 40, 255]);
            }
        }
        let scan = scan_rgba(&rgba, w, h);
        assert_eq!(
            texts(&scan),
            vec![(Symbology::QrCode, URL.to_string())],
            "level {ec}"
        );
    }
}

#[test]
fn colored_on_colored_is_read() {
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    // Dark blue on yellow, and red on green: luma alone splits the second one badly.
    for (ink, paper) in [
        ([20, 30, 120, 255], [250, 220, 60, 255]),
        ([200, 30, 30, 255], [40, 160, 60, 255]),
    ] {
        let scan = scan_rgba(&colored(&gray, ink, paper), w, h);
        assert_eq!(texts(&scan), vec![(Symbology::QrCode, URL.to_string())]);
    }
}

#[test]
fn inverted_code_is_read() {
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    let inverted: Vec<u8> = gray.iter().map(|v| 255 - v).collect();
    assert_eq!(
        texts(&scan_gray(&inverted, w, h)),
        vec![(Symbology::QrCode, URL.to_string())]
    );
}

#[test]
fn code_on_a_transparent_background_is_read() {
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    // Black modules on fully transparent black: read as on white.
    let rgba = colored(&gray, [0, 0, 0, 255], [0, 0, 0, 0]);
    assert_eq!(
        texts(&scan_rgba(&rgba, w, h)),
        vec![(Symbology::QrCode, URL.to_string())]
    );
}

#[test]
fn code_turned_a_quarter_is_read() {
    let m = modules(Symbology::DataMatrix, "ROT-90 4711", None);
    let (gray, w, h) = m.gray(4, 4, 0);
    let mut turned = vec![0u8; gray.len()];
    for y in 0..h {
        for x in 0..w {
            // (x, y) goes to (h - 1 - y, x) in a picture h wide.
            turned[(x * h + (h - 1 - y)) as usize] = gray[(y * w + x) as usize];
        }
    }
    assert_eq!(
        texts(&scan_gray(&turned, h, w)),
        vec![(Symbology::DataMatrix, "ROT-90 4711".to_string())]
    );
    let q = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = q.gray(4, 4, 0);
    let mut turned = vec![0u8; gray.len()];
    for y in 0..h {
        for x in 0..w {
            turned[(x * h + (h - 1 - y)) as usize] = gray[(y * w + x) as usize];
        }
    }
    assert_eq!(
        texts(&scan_gray(&turned, h, w)),
        vec![(Symbology::QrCode, URL.to_string())]
    );
}

#[test]
fn two_pixel_modules_are_read() {
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(2, 4, 0);
    assert_eq!(
        texts(&scan_gray(&gray, w, h)),
        vec![(Symbology::QrCode, URL.to_string())]
    );
}

#[test]
fn data_matrix_is_read() {
    let m = modules(Symbology::DataMatrix, "DM 0123456789 Rezzer", None);
    let (gray, w, h) = m.gray(3, 2, 0);
    assert_eq!(
        texts(&scan_gray(&gray, w, h)),
        vec![(Symbology::DataMatrix, "DM 0123456789 Rezzer".to_string())]
    );
}

/// An IATA boarding pass payload (Bar Coded Boarding Pass, one leg), made up.
const BCBP: &str = "M1DOE/JOHN            EABC123 FRAJFKLH 0400 290Y012A0012 100";

#[test]
fn pdf417_boarding_pass_is_read() {
    let m = modules(Symbology::Pdf417, BCBP, Some("2"));
    let (gray, w, h) = m.gray(2, 2, 0);
    assert_eq!(
        texts(&scan_gray(&gray, w, h)),
        vec![(Symbology::Pdf417, BCBP.to_string())]
    );
}

#[test]
fn code_128_is_read() {
    let m = modules(Symbology::Code128, "RZ-2026-1021", None);
    let (gray, w, h) = m.gray(3, 10, 40);
    assert_eq!(
        texts(&scan_gray(&gray, w, h)),
        vec![(Symbology::Code128, "RZ-2026-1021".to_string())]
    );
}

#[test]
fn binary_payload_comes_back_as_its_bytes() {
    let raw: Vec<u8> = (0u8..=255)
        .rev()
        .step_by(3)
        .chain([0, 0x1b, 0x7f])
        .collect();
    let m = encode::bytes(Symbology::QrCode, &raw, &Options::default()).expect("encode");
    let (gray, w, h) = m.gray(3, 4, 0);
    let scan = scan_gray(&gray, w, h);
    assert_eq!(scan.codes.len(), 1, "{scan:?}");
    assert_eq!(scan.codes[0].payload, Payload::Bytes(raw));
}

/// A text-like page: lines of made-up 5 by 7 glyphs at 2 pixels per dot, as an A4 page at
/// 150 dpi.
fn text_page() -> (Vec<u8>, u32, u32) {
    let (w, h) = (1240u32, 1754u32);
    let mut out = vec![255u8; (w * h) as usize];
    let mut seed = 0x2545_f491_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut y = 100;
    while y + 14 < h - 100 {
        let mut x = 100;
        while x + 10 < w - 100 {
            let glyph = next();
            if glyph % 7 == 0 {
                // A space.
                x += 12;
                continue;
            }
            for dy in 0..7 {
                let bits = next();
                for dx in 0..5 {
                    if bits >> dx & 1 == 1 {
                        for py in 0..2 {
                            for px in 0..2 {
                                let at = (y + dy * 2 + py) * w + x + dx * 2 + px;
                                out[at as usize] = 0;
                            }
                        }
                    }
                }
            }
            x += 12;
        }
        y += 24;
    }
    (out, w, h)
}

#[test]
fn a_text_page_gives_no_code() {
    let (gray, w, h) = text_page();
    let scan = scan_gray(&gray, w, h);
    assert!(scan.codes.is_empty(), "{scan:?}");
}

/// A picture of 11 by 28 pixels that rxing's MaxiCode reader loops on for minutes (found by
/// mutation fuzzing in the decoder spike): the same row of stripes 28 times.
fn maxicode_trap() -> Vec<u8> {
    let row = [255u8, 255, 0, 0, 0, 0, 255, 255, 0, 0, 0];
    row.iter().copied().cycle().take(11 * 28).collect()
}

#[test]
fn maxicode_is_off_so_the_trap_returns_at_once() {
    let gray = maxicode_trap();
    // The trap loops inside one decoder call, so no count can see it: the proof is that the
    // scan ends at all. Asked for MaxiCode, rxing loops for minutes on this picture, the 60 s
    // safety stop of `scan_gray` ends the scan with a time stop and its `expect` fails; the
    // scan without MaxiCode takes milliseconds, under load too (17 ms on 2026-10-27, load
    // average 37). STEPS was measured once (2026-10-27, debug build): one call for each of the
    // four attempts a gray picture has. Exactly STEPS: the scan made its usual calls, no more.
    const STEPS: u64 = 4;
    let (scan, steps) = counted(|| scan_gray(&gray, 11, 28));
    assert!(scan.codes.is_empty());
    assert_steps("maxicode trap", steps, STEPS..=STEPS);
}

#[test]
fn four_codes_on_one_page_are_all_found() {
    let (w, h) = (1400u32, 1000u32);
    let mut page = vec![255u8; (w * h) as usize];
    let mut put = |gray: &[u8], gw: u32, gh: u32, x: u32, y: u32| {
        for row in 0..gh {
            let to = ((y + row) * w + x) as usize;
            let from = (row * gw) as usize;
            page[to..to + gw as usize].copy_from_slice(&gray[from..from + gw as usize]);
        }
    };
    let qr = modules(Symbology::QrCode, URL, None).gray(4, 4, 0);
    put(&qr.0, qr.1, qr.2, 60, 60);
    let dm = modules(Symbology::DataMatrix, "DM-PAGE-2", None).gray(5, 2, 0);
    put(&dm.0, dm.1, dm.2, 800, 80);
    let az = modules(Symbology::Aztec, "AZTEC TICKET 77", None).gray(4, 2, 0);
    put(&az.0, az.1, az.2, 120, 600);
    let c128 = modules(Symbology::Code128, "C128-0042", None).gray(3, 10, 40);
    put(&c128.0, c128.1, c128.2, 700, 650);
    let scan = scan_gray(&page, w, h);
    assert_eq!(
        texts(&scan),
        vec![
            (Symbology::QrCode, URL.to_string()),
            (Symbology::DataMatrix, "DM-PAGE-2".to_string()),
            (Symbology::Aztec, "AZTEC TICKET 77".to_string()),
            (Symbology::Code128, "C128-0042".to_string()),
        ]
    );
}

#[test]
fn a_picture_over_the_pixel_cap_is_refused_before_any_decode() {
    let (got, steps) = counted(|| {
        decode(
            &Picture {
                pixels: Pixels::Gray(&[]),
                width: 20_000,
                height: 20_000,
            },
            &Limits::default(),
        )
    });
    assert_eq!(
        got,
        Err(Stop::TooLarge {
            pixels: 400_000_000,
            max: 100_000_000
        })
    );
    // Before any decode: not one decoder call.
    assert_steps("over the pixel cap", steps, 0..=0);
}

/// Many finder-like squares: rxing tries each triple, which takes seconds.
fn finders(n: u32) -> (Vec<u8>, u32, u32) {
    let per = (f64::from(n).sqrt().ceil()) as u32;
    let side = per * 36;
    let mut out = vec![255u8; (side * side) as usize];
    for k in 0..n {
        let (cx, cy) = ((k % per) * 36 + 4, (k / per) * 36 + 4);
        for y in 0..28 {
            for x in 0..28 {
                let ring = x.min(y).min(27 - x).min(27 - y);
                // A dark ring of one module, a light one, a dark centre of three.
                if !(4..8).contains(&ring) {
                    out[((cy + y) * side + cx + x) as usize] = 0;
                }
            }
        }
    }
    (out, side, side)
}

#[test]
fn the_worker_stops_waiting_at_the_time_limit() {
    let (gray, w, h) = finders(1_000);
    let limits = Limits {
        time: Duration::from_millis(500),
        ..Limits::default()
    };
    let start = Instant::now();
    let (got, steps) = counted(|| {
        Worker::global().decode(
            &Picture {
                pixels: Pixels::Gray(&gray),
                width: w,
                height: h,
            },
            &limits,
        )
    });
    let took = start.elapsed();
    assert!(matches!(got, Err(Stop::Time(_))), "{got:?} after {took:?}");
    // The time limit is wall clock by design (`Limits::time`), so how many calls start
    // before it depends on the machine (one here: a call takes about 2 s). FULL was measured
    // once (2026-10-27, debug build, 60 s limit): the whole scan of this picture makes 3
    // decoder calls. The time stop is the `Stop::Time` above; the count shows the scan made
    // no more calls than its own. That the wait for a call that still runs ends at the
    // deadline is shown by the worker's own tests, with calls that block until they are
    // released, so the wall time here is only a safety stop.
    const FULL: u64 = 3;
    assert_steps("worker at the time limit", steps, 1..=FULL);
    assert!(took < SAFETY, "{took:?}");
    // The abandoned call holds its own thread only: a new thread reads the next small code.
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    let mut read = None;
    for _ in 0..60 {
        if let Ok(scan) = Worker::global().decode(
            &Picture {
                pixels: Pixels::Gray(&gray),
                width: w,
                height: h,
            },
            &Limits {
                time: Duration::from_secs(1),
                ..Limits::default()
            },
        ) {
            read = Some(scan);
            break;
        }
    }
    assert_eq!(
        read.map(|s| texts(&s)),
        Some(vec![(Symbology::QrCode, URL.to_string())])
    );
}

#[test]
fn the_code_cap_keeps_the_first_codes() {
    let m = modules(Symbology::QrCode, URL, None);
    let (one, ow, oh) = m.gray(3, 4, 0);
    // Six different codes in a row.
    let w = ow * 6;
    let mut page = vec![255u8; (w * oh) as usize];
    for k in 0..6u32 {
        let m = modules(Symbology::QrCode, &format!("{URL}/{k}"), None);
        let (g, gw, gh) = m.gray(3, 4, 0);
        assert_eq!((gw, gh), (ow, oh));
        for row in 0..gh {
            let to = (row * w + k * ow) as usize;
            page[to..to + gw as usize]
                .copy_from_slice(&g[(row * gw) as usize..((row + 1) * gw) as usize]);
        }
    }
    let _ = one;
    let scan = decode(
        &Picture {
            pixels: Pixels::Gray(&page),
            width: w,
            height: oh,
        },
        &Limits {
            max_codes: 4,
            ..Limits::default()
        },
    )
    .expect("scan");
    assert_eq!(scan.codes.len(), 4);
    assert!(scan.capped);
}

#[test]
fn aztec_is_read() {
    for px in [3, 4] {
        let m = modules(Symbology::Aztec, "AZTEC TICKET 77", None);
        let (gray, w, h) = m.gray(px, 2, 0);
        assert_eq!(
            texts(&scan_gray(&gray, w, h)),
            vec![(Symbology::Aztec, "AZTEC TICKET 77".to_string())],
            "{px} px"
        );
    }
}

/// rxing looks for an Aztec finder near the middle of a picture only.
#[test]
fn aztec_away_from_the_middle_is_read() {
    let m = modules(Symbology::Aztec, "AZTEC TICKET 77", None);
    let (g, gw, gh) = m.gray(4, 2, 0);
    for (w, h, x, y) in [
        (600u32, 600u32, 100u32, 100u32),
        (600, 600, 450, 250),
        (1400, 1000, 120, 600),
    ] {
        let mut page = vec![255u8; (w * h) as usize];
        for row in 0..gh {
            let to = ((y + row) * w + x) as usize;
            page[to..to + gw as usize]
                .copy_from_slice(&g[(row * gw) as usize..((row + 1) * gw) as usize]);
        }
        assert_eq!(
            texts(&scan_gray(&page, w, h)),
            vec![(Symbology::Aztec, "AZTEC TICKET 77".to_string())],
            "{w}x{h} at {x}, {y}"
        );
    }
}

#[test]
fn a_code_in_a_large_picture_is_found_in_its_tile() {
    // 24 MP: six tiles and more, the code in the bottom right corner at its own resolution.
    let (w, h) = (6000u32, 4000u32);
    let mut page = vec![255u8; (w * h) as usize];
    let m = modules(Symbology::QrCode, URL, None);
    let (g, gw, gh) = m.gray(3, 4, 0);
    let (x, y) = (w - gw - 50, h - gh - 50);
    for row in 0..gh {
        let to = ((y + row) * w + x) as usize;
        page[to..to + gw as usize]
            .copy_from_slice(&g[(row * gw) as usize..((row + 1) * gw) as usize]);
    }
    // The work is bounded by the decoder calls, not by the machine: the default 10 s per
    // picture ran out under load (`Time(Scan { codes: [QrCode ..] })`, the code found but the
    // other tiles not done), so the scan has the 60 s safety stop.
    // STEPS was measured once (2026-10-27): the decoder calls of all tiles and attempts. At
    // least STEPS: every tile was read, not only the one with the code.
    const STEPS: u64 = 33;
    let (scan, steps) = counted(|| scan_gray(&page, w, h));
    assert_eq!(texts(&scan), vec![(Symbology::QrCode, URL.to_string())]);
    // Its box lies at the code.
    let b = scan.codes[0].bounds;
    assert!(
        b[0] + 20 >= x && b[2] <= x + gw + 20 && b[1] + 20 >= y && b[3] <= y + gh + 20,
        "{b:?}"
    );
    assert_steps(
        "a code in a large picture",
        steps,
        STEPS..=STEPS + STEPS / 2,
    );
}

#[test]
fn the_calling_thread_scan_stops_between_calls_at_the_time_limit() {
    let (gray, w, h) = finders(400);
    let got = decode(
        &Picture {
            pixels: Pixels::Gray(&gray),
            width: w,
            height: h,
        },
        &Limits {
            time: Duration::ZERO,
            ..Limits::default()
        },
    );
    assert_eq!(got, Err(Stop::Time(Scan::default())));
}

#[test]
fn block_noise_gives_no_linear_code() {
    // Noise of 4 pixel blocks reads as an EAN-13 along one row; its rows differ, so it has no
    // bars and is not a code.
    let (w, h) = (2000u32, 2000u32);
    let mut state = 0x9e37_79b9u32;
    let cols = w.div_ceil(4);
    let mut blocks = vec![0u8; cols as usize];
    let mut noise = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        if y % 4 == 0 {
            for v in &mut blocks {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                *v = if state & 1 == 0 { 0 } else { 255 };
            }
        }
        for x in 0..w {
            noise.push(blocks[(x / 4) as usize]);
        }
    }
    let got = decode(
        &Picture {
            pixels: Pixels::Gray(&noise),
            width: w,
            height: h,
        },
        &Limits::default(),
    );
    // A busy machine may stop it at the time limit; what it found until then counts too.
    match got {
        Ok(scan) | Err(Stop::Time(scan)) => assert!(scan.codes.is_empty(), "{scan:?}"),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------------------
// Pictures turned by an angle.

/// `gray` of `w` by `h` turned by `deg` degrees around its middle on a white picture large
/// enough to hold it (nearest pixel).
fn turned(gray: &[u8], w: u32, h: u32, deg: f64) -> (Vec<u8>, u32, u32) {
    let (s, c) = deg.to_radians().sin_cos();
    let side = ((w * w + h * h) as f64).sqrt().ceil() as u32 + 20;
    let mut out = vec![255u8; (side * side) as usize];
    let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    let m = f64::from(side) / 2.0;
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = (f64::from(x) - m, f64::from(y) - m);
            let (sx, sy) = (c * dx + s * dy + cx, -s * dx + c * dy + cy);
            if sx >= 0.0 && sy >= 0.0 && (sx as u32) < w && (sy as u32) < h {
                out[(y * side + x) as usize] = gray[(sy as u32 * w + sx as u32) as usize];
            }
        }
    }
    (out, side, side)
}

#[test]
fn linear_codes_turned_a_quarter_or_a_little_are_read() {
    let m = modules(Symbology::Code128, "RZ-2026-1021", None);
    let (gray, w, h) = m.gray(3, 10, 40);
    for deg in [90.0, 7.0, -7.0] {
        let (t, tw, th) = turned(&gray, w, h, deg);
        assert_eq!(
            texts(&scan_gray(&t, tw, th)),
            vec![(Symbology::Code128, "RZ-2026-1021".to_string())],
            "{deg} degrees"
        );
    }
}

#[test]
fn codes_cut_tight_are_read() {
    for (s, text) in [
        (Symbology::QrCode, URL),
        (Symbology::DataMatrix, "DM TIGHT 4711"),
        (Symbology::Code128, "TIGHT-0042"),
    ] {
        let (gray, w, h) = modules(s, text, None).gray(3, 0, 30);
        assert_eq!(
            texts(&scan_gray(&gray, w, h)),
            vec![(s, text.to_string())],
            "{s:?}"
        );
    }
}

#[test]
fn binary_aztec_and_pdf417_payloads_come_back_as_their_bytes() {
    let raw: Vec<u8> = vec![0, 1, 0xff, 0x41, 0x42, 0x80, 0x9f, 0x10];
    for s in [Symbology::Aztec, Symbology::Pdf417] {
        let m = encode::bytes(s, &raw, &Options::default()).expect("encode");
        let (gray, w, h) = m.gray(3, 4, 0);
        let scan = scan_gray(&gray, w, h);
        assert_eq!(scan.codes.len(), 1, "{s:?}: {scan:?}");
        assert_eq!(scan.codes[0].payload, Payload::Bytes(raw.clone()), "{s:?}");
        assert_eq!(scan.codes[0].bytes, raw.len(), "{s:?}");
    }
}

#[test]
fn the_size_is_the_payload_bytes() {
    // 20 bytes of ISO-8859-1 letters: text of 40 UTF-8 bytes, a payload of 20.
    let raw: Vec<u8> = (0xc0u8..0xd4).collect();
    let m = encode::bytes(Symbology::QrCode, &raw, &Options::default()).expect("encode");
    let (gray, w, h) = m.gray(3, 4, 0);
    let scan = scan_gray(&gray, w, h);
    assert!(
        matches!(scan.codes[0].payload, Payload::Text(_)),
        "{scan:?}"
    );
    assert_eq!(scan.codes[0].bytes, 20);
}

#[test]
fn the_quick_attempts_are_gray_and_inverted_only() {
    // Pure red on a green of the same luma splits only in a color channel: the full scan
    // reads it, the quick one does not. An inverted code the quick scan reads.
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    let rgba = colored(&gray, [255, 0, 0, 255], [0, 76, 0, 255]);
    let pic = Picture {
        pixels: Pixels::Rgba(&rgba),
        width: w,
        height: h,
    };
    let quick = Limits {
        quick: true,
        ..Limits::default()
    };
    assert_eq!(
        decode(&pic, &Limits::default()).expect("scan").codes.len(),
        1
    );
    assert!(decode(&pic, &quick).expect("scan").codes.is_empty());
    let inverted: Vec<u8> = gray.iter().map(|v| 255 - v).collect();
    let pic = Picture {
        pixels: Pixels::Gray(&inverted),
        width: w,
        height: h,
    };
    assert_eq!(decode(&pic, &quick).expect("scan").codes.len(), 1);
}

#[test]
fn small_codes_of_one_pixel_a_module_are_read() {
    // Data Matrix gives no points at this size; Aztec needs the doubled attempt.
    for (s, text) in [
        (Symbology::DataMatrix, "PARCEL 00340434161094042016"),
        (Symbology::Aztec, "PARCEL 00340434161094042016"),
    ] {
        let (gray, w, h) = modules(s, text, None).gray(1, 4, 0);
        assert_eq!(
            texts(&scan_gray(&gray, w, h)),
            vec![(s, text.to_string())],
            "{s:?}"
        );
    }
}

#[test]
fn work_steps_count_decoder_calls() {
    let m = modules(Symbology::QrCode, URL, None);
    let (gray, w, h) = m.gray(4, 4, 0);
    let picture = Picture {
        pixels: Pixels::Gray(&gray),
        width: w,
        height: h,
    };
    let steps = || {
        let before = barcodes::work_steps();
        decode(&picture, &Limits::default()).expect("scan");
        let after = barcodes::work_steps();
        before.zip(after).map(|(b, a)| a - b)
    };
    let (first, second) = (steps(), steps());
    if cfg!(debug_assertions) {
        assert!(first.is_some_and(|n| n > 0), "{first:?}");
        assert_eq!(first, second);
    } else {
        assert_eq!((first, second), (None, None));
    }
}

/// `m` (a linear code) drawn `px` pixels a module and `bar` pixels high, `copies` times one
/// under the other with `gap` white pixels between, on white with a quiet zone of 10 modules
/// around: the pixels, their width and height, and the box of each copy's bars (left, top,
/// right, bottom, the right and bottom edges past the last dark pixel).
fn linear_pixels(
    m: &Modules,
    px: u32,
    bar: u32,
    copies: u32,
    gap: u32,
) -> (Vec<u8>, u32, u32, Vec<[u32; 4]>) {
    let q = 10 * px;
    let w = m.width * px + 2 * q;
    let h = copies * bar + (copies - 1) * gap + 2 * q;
    let mut out = vec![255u8; (w * h) as usize];
    let first = (0..m.width).find(|&c| m.dark[c as usize]).expect("dark");
    let last = (0..m.width)
        .rev()
        .find(|&c| m.dark[c as usize])
        .expect("dark");
    let mut boxes = Vec::new();
    for k in 0..copies {
        let top = q + k * (bar + gap);
        for y in top..top + bar {
            for c in 0..m.width {
                if m.dark[c as usize] {
                    let at = (y * w + q + c * px) as usize;
                    out[at..at + px as usize].fill(0);
                }
            }
        }
        boxes.push([q + first * px, top, q + (last + 1) * px, top + bar]);
    }
    (out, w, h, boxes)
}

#[test]
fn a_linear_code_is_boxed_by_its_bars() {
    // The decoder gives the line it read: the box reaches out along it to the first and the
    // last bar and across it to the ends of the bars, also for short bars.
    let m = modules(Symbology::Code128, "0000000001", None);
    for px in [2, 3, 4] {
        for bar in [6, 9, 15, 40, 120] {
            let (gray, w, h, boxes) = linear_pixels(&m, px, bar, 1, 0);
            let scan = scan_gray(&gray, w, h);
            let case = format!("{px} pixels a module, bars {bar} high");
            assert_eq!(
                texts(&scan),
                vec![(Symbology::Code128, "0000000001".to_string())],
                "{case}"
            );
            let b = scan.codes[0].bounds;
            assert!(
                b.iter()
                    .zip(boxes[0])
                    .all(|(got, want)| got.abs_diff(want) <= 1),
                "{case}: {b:?} for the bars {:?}",
                boxes[0]
            );
            // Turned a quarter: the bars lie down.
            let mut turned = vec![255u8; gray.len()];
            for y in 0..h {
                for x in 0..w {
                    turned[(x * h + (h - 1 - y)) as usize] = gray[(y * w + x) as usize];
                }
            }
            let scan = scan_gray(&turned, h, w);
            assert_eq!(texts(&scan).len(), 1, "{case}, turned");
            let t = boxes[0];
            let want = [h - t[3], t[0], h - t[1], t[2]];
            let b = scan.codes[0].bounds;
            assert!(
                b.iter()
                    .zip(want)
                    .all(|(got, want)| got.abs_diff(want) <= 1),
                "{case}, turned: {b:?} for the bars {want:?}"
            );
        }
    }
}

#[test]
fn equal_codes_one_over_the_other_are_two() {
    // Two equal codes with a few white rows between them are two codes, each with its own
    // box; one code read along two lines is one.
    let m = modules(Symbology::Code128, "0000000001", None);
    for gap in [3, 6, 12] {
        let (gray, w, h, boxes) = linear_pixels(&m, 3, 60, 2, gap);
        let scan = scan_gray(&gray, w, h);
        let mut found: Vec<[u32; 4]> = scan.codes.iter().map(|c| c.bounds).collect();
        found.sort_by_key(|b| b[1]);
        assert_eq!(found.len(), 2, "{gap} rows apart: {found:?}");
        for (b, want) in found.iter().zip(&boxes) {
            assert!(
                b.iter()
                    .zip(want)
                    .all(|(got, want)| got.abs_diff(*want) <= 1),
                "{gap} rows apart: {b:?} for the bars {want:?}"
            );
        }
    }
}

/// Copies of the linear code `m` in a scan: `px` pixels a module, bars `bar` pixels high, each
/// dark bar grown by `gain` pixels on both sides (ink gain), and the whole picture blurred
/// `blur` times by a 3 by 3 box; the copies stand `gap` modules apart, side by side
/// (`beside`) or one over the other, with a quiet zone of 12 modules around. The pixels, their
/// width and height, and the box of each copy's bars before the gain and the blur.
#[allow(clippy::too_many_arguments)]
fn scan_pixels(
    m: &Modules,
    px: u32,
    bar: u32,
    gain: u32,
    blur: u32,
    copies: u32,
    gap: u32,
    beside: bool,
) -> (Vec<u8>, u32, u32, Vec<[u32; 4]>) {
    let q = 12 * px;
    let cw = m.width * px;
    let (w, h) = if beside {
        (copies * cw + (copies - 1) * gap * px + 2 * q, bar + 2 * q)
    } else {
        (cw + 2 * q, copies * bar + (copies - 1) * gap * px + 2 * q)
    };
    let first = (0..m.width).find(|&c| m.dark[c as usize]).expect("dark");
    let last = (0..m.width)
        .rev()
        .find(|&c| m.dark[c as usize])
        .expect("dark");
    let mut g = vec![255u8; (w * h) as usize];
    let mut boxes = Vec::new();
    for k in 0..copies {
        let (x0, y0) = if beside {
            (q + k * (cw + gap * px), q)
        } else {
            (q, q + k * (bar + gap * px))
        };
        for y in y0..y0 + bar {
            for c in 0..m.width {
                if m.dark[c as usize] {
                    let a = (x0 + c * px).saturating_sub(gain);
                    let z = (x0 + c * px + px + gain).min(w);
                    g[(y * w + a) as usize..(y * w + z) as usize].fill(0);
                }
            }
        }
        boxes.push([x0 + first * px, y0, x0 + (last + 1) * px, y0 + bar]);
    }
    for _ in 0..blur {
        let src = g.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut s = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        s += u32::from(src[((y + dy - 1) * w + x + dx - 1) as usize]);
                    }
                }
                g[(y * w + x) as usize] = (s / 9) as u8;
            }
        }
    }
    (g, w, h, boxes)
}

/// Whether box `b` is the bars `want`, within `tol` pixels on each side.
fn boxed(b: [u32; 4], want: [u32; 4], tol: u32) -> bool {
    b.iter()
        .zip(want)
        .all(|(got, want)| got.abs_diff(want) <= tol)
}

#[test]
fn a_blurred_or_inked_code_is_one_code_boxed_by_its_bars() {
    // A scan softens a code's edges and its ink spreads: the decoder may read it along its
    // soft top or bottom row. It is still one code, boxed by its bars.
    let m = modules(Symbology::Code128, "0000000001", None);
    let mut read = 0;
    for px in [2, 3, 4, 5] {
        for gain in [0, 1] {
            for blur in [0, 1, 2] {
                for bar in [20, 60, 120] {
                    let (g, w, h, boxes) = scan_pixels(&m, px, bar, gain, blur, 1, 0, true);
                    let scan = scan_gray(&g, w, h);
                    let case =
                        format!("{px} pixels a module, gain {gain}, blur {blur}, bars {bar}");
                    assert!(scan.codes.len() <= 1, "{case}: {:?}", scan.codes);
                    // A sharp code of 3 pixels a module or more is read: the box check below
                    // means something only on reads.
                    if px >= 3 && gain == 0 && blur == 0 {
                        assert_eq!(scan.codes.len(), 1, "{case}: not read");
                    }
                    read += scan.codes.len();
                    if let Some(c) = scan.codes.first() {
                        assert!(
                            boxed(c.bounds, boxes[0], gain + blur + 1),
                            "{case}: {:?} for the bars {:?}",
                            c.bounds,
                            boxes[0]
                        );
                    }
                }
            }
        }
    }
    // Most of the 72 cases are read, not only the sharp ones.
    assert!(read >= 36, "{read} of 72 read");
}

#[test]
fn blurred_or_inked_equal_codes_apart_are_each_read() {
    // Two equal codes past their quiet zone, side by side or one over the other: when one
    // alone is read in that scan, both are, each boxed by its own bars; no box reaches across
    // the gap.
    let m = modules(Symbology::Code128, "0000000001", None);
    let mut looked = 0;
    for px in [2, 3, 4] {
        for gain in [0, 1] {
            for blur in [0, 1, 2] {
                for bar in [20, 60] {
                    let (g, w, h, _) = scan_pixels(&m, px, bar, gain, blur, 1, 0, true);
                    if scan_gray(&g, w, h).codes.len() != 1 {
                        // A sharp code of 3 pixels a module or more is read alone, so the
                        // pairs below are looked at.
                        assert!(
                            px < 3 || gain > 0 || blur > 0,
                            "{px} pixels a module, bars {bar}: one code alone not read"
                        );
                        continue;
                    }
                    looked += 1;
                    for (gap, beside) in [(7, true), (8, true), (10, true), (12, true), (3, false)]
                    {
                        let (g, w, h, boxes) = scan_pixels(&m, px, bar, gain, blur, 2, gap, beside);
                        let scan = scan_gray(&g, w, h);
                        let case = format!(
                            "{px} pixels a module, gain {gain}, blur {blur}, bars {bar}, \
                             {gap} modules apart, beside {beside}"
                        );
                        let mut found: Vec<[u32; 4]> =
                            scan.codes.iter().map(|c| c.bounds).collect();
                        found.sort_by_key(|b| (b[0], b[1]));
                        assert_eq!(found.len(), 2, "{case}: {found:?}");
                        for (b, want) in found.iter().zip(&boxes) {
                            assert!(
                                boxed(*b, *want, gain + blur + 1),
                                "{case}: {b:?} for the bars {want:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    // Most of the 36 settings read one code alone, so their pairs are looked at.
    assert!(looked >= 18, "{looked} of 36 looked at");
}

/// A stop the caller asks for ends the scan as the time limit does, before the next decoder
/// call; with no stop asked for the scan reads as `decode` does.
#[test]
fn a_stop_asked_for_ends_the_scan() {
    let (gray, w, h) = modules(Symbology::QrCode, "stop here", None).gray(4, 4, 0);
    let picture = Picture {
        pixels: Pixels::Gray(&gray),
        width: w,
        height: h,
    };
    let before = barcodes::work_steps();
    match barcodes::decode_until(&picture, &unhurried(), &|| true) {
        Err(Stop::Time(s)) => assert!(s.codes.is_empty()),
        other => panic!("{other:?}"),
    }
    // No decoder call ran: each call counts one step, and the stop is asked before it.
    assert!(barcodes::work_steps() <= before.map(|b| b + 1));
    let s = barcodes::decode_until(&picture, &unhurried(), &|| false).expect("scan");
    assert_eq!(s.codes.len(), 1);
    assert_eq!(s.codes[0].payload, Payload::Text("stop here".into()));
}

/// `code` pasted into a white picture of `w` by `h` pixels with its corner at `at`.
fn pasted(code: &Drawn, (w, h): (u32, u32), at: (u32, u32)) -> Vec<u8> {
    let (g, gw, gh) = code;
    let mut page = vec![255u8; (w * h) as usize];
    for row in 0..*gh {
        let to = ((at.1 + row) * w + at.0) as usize;
        page[to..to + *gw as usize]
            .copy_from_slice(&g[(row * gw) as usize..((row + 1) * gw) as usize]);
    }
    page
}

/// The gray pixels of a code with its width and height.
type Drawn = (Vec<u8>, u32, u32);

/// `page` (`w` by `h` pixels) turned a quarter.
fn upright(page: &[u8], w: u32, h: u32) -> Vec<u8> {
    (0..w)
        .flat_map(|x| (0..h).map(move |y| (y * w + x) as usize))
        .map(|i| page[i])
        .collect()
}

/// The codes in a strip `len` pixels long, lying or upright, with `codes` pasted in at their
/// places: the text and the start of each along the strip, in order.
fn in_strip(len: u32, turned: bool, codes: &[(&Drawn, u32)]) -> Vec<(String, u32)> {
    let high = codes.iter().map(|c| c.0.2).max().expect("a code");
    let mut page = vec![255u8; (len * high) as usize];
    for (code, at) in codes {
        for (a, b) in page.iter_mut().zip(pasted(code, (len, high), (*at, 0))) {
            *a = (*a).min(b);
        }
    }
    let (mut w, mut h) = (len, high);
    if turned {
        page = upright(&page, w, h);
        (w, h) = (h, w);
    }
    let picture = Picture {
        pixels: Pixels::Gray(&page),
        width: w,
        height: h,
    };
    let scan = decode(&picture, &unhurried()).expect("a whole scan");
    let mut out: Vec<(String, u32)> = scan
        .codes
        .iter()
        .map(|c| match &c.payload {
            Payload::Text(t) => (t.clone(), c.bounds[usize::from(turned)]),
            other => panic!("{other:?}"),
        })
        .collect();
    out.sort_by_key(|c| c.1);
    out
}

/// rxing counts pixels of a row in 16 bits, and twice a run of them. A strip up to 32,735
/// pixels is one tile; a longer one is read as one and then in long tiles, so a linear code
/// that is much wider than the overlap of other tiles is read anywhere, and once.
#[test]
fn a_wide_linear_code_anywhere_in_a_very_long_strip_is_read_once() {
    let text = "WIDE CODE 0123456789 ABCDEFGH";
    // 60 pixels high, so that the longest strip is one tile as well.
    let (gray, cw, _) = modules(Symbology::Code128, text, None).gray(5, 10, 4);
    let rows = 30 * cw as usize..90 * cw as usize;
    let code = (gray[rows].to_vec(), cw, 60);
    assert!(cw > 1600, "{cw}");
    for (len, places) in [
        (16_368u32, &[7_362u32, 14_600][..]),
        (20_000, &[9_178, 15_500]),
        (32_000, &[15_000, 200]),
        // Over the starts and ends of the long tiles.
        (40_000, &[15_600, 31_900]),
        (60_000, &[32_000, 58_000]),
    ] {
        for (k, &at) in places.iter().enumerate() {
            // One place lying, the other upright.
            let turned = k == 1;
            let found = in_strip(len, turned, &[(&code, at)]);
            let what = format!("{len} long, at {at}, upright: {turned}: {found:?}");
            assert_eq!(found.len(), 1, "{what}");
            assert_eq!(found[0].0, text, "{what}");
            assert!(found[0].1.abs_diff(at + 50) < 20, "{what}");
        }
    }
}

/// An ITF code cut off at the edge of a part reads as a shorter number. Only the part that holds
/// it whole may give it.
#[test]
fn a_code_cut_at_the_edge_of_a_part_is_not_read_short() {
    let text = "00123456789012345678";
    let (gray, w, h) = modules(Symbology::Itf, text, None).gray(2, 10, 20);
    // 60 pixels high, so that the strip is one tile and has parts.
    let from = ((h - 60) / 2 * w) as usize;
    let code = (gray[from..from + 60 * w as usize].to_vec(), w, 60);
    // As a whole the strip is too long for rxing. Its first part ends at 32,735, where the
    // first 148 pixels of the code read as 001234.
    let found = in_strip(66_000, false, &[(&code, 32_735 - 148)]);
    let texts: Vec<&str> = found.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(texts, [text]);
}

/// Small codes in strips of all lengths. Modules of one pixel are read when the picture is
/// doubled, which is done in shorter tiles where the strip is too long for it.
#[test]
fn small_codes_in_a_very_long_strip_are_read_once() {
    let qr = modules(Symbology::QrCode, "strip", None);
    for px in [1, 2] {
        let code = qr.gray(px, 4, 0);
        for (len, at) in [
            (20_000u32, 0),
            (20_000, 10_000),
            (40_000, 16_360),
            (66_000, 66_000 - code.1),
        ] {
            let found = in_strip(len, at % 3 == 0, &[(&code, at)]);
            assert_eq!(
                found.len(),
                1,
                "{px} pixels, {len} long, at {at}: {found:?}"
            );
            assert!(found[0].1.abs_diff(at + 4 * px) < 12, "{found:?}");
        }
    }
}

/// More codes than the times a tile is read again: all are found, each once.
#[test]
fn many_codes_in_a_very_long_strip_are_each_read_once() {
    let codes: Vec<Drawn> = (0..30)
        .map(|k| {
            if k % 3 == 0 {
                modules(Symbology::Code128, &format!("LINE {k:02}"), None).gray(2, 10, 20)
            } else {
                modules(Symbology::QrCode, &format!("CODE {k:02}"), None).gray(2, 4, 0)
            }
        })
        .collect();
    let placed: Vec<_> = codes
        .iter()
        .enumerate()
        .map(|(k, c)| (c, 100 + 1_300 * k as u32))
        .collect();
    let found = in_strip(40_000, false, &placed);
    let want: Vec<String> = (0..30)
        .map(|k| format!("{} {k:02}", if k % 3 == 0 { "LINE" } else { "CODE" }))
        .collect();
    let got: Vec<&String> = found.iter().map(|c| &c.0).collect();
    assert_eq!(got, want.iter().collect::<Vec<_>>());
}

/// The box of a Data Matrix without a place is the whole picture. It hides no other code.
#[test]
fn a_matrix_code_without_a_place_hides_no_other_code() {
    let matrix = modules(Symbology::DataMatrix, "AB12", None).gray(1, 2, 0);
    let line = modules(Symbology::Code128, "LINE 42", None).gray(2, 10, 30);
    let qr = modules(Symbology::QrCode, "beside", None).gray(3, 4, 0);
    for (name, other, kind) in [
        ("linear", line, Symbology::Code128),
        ("qr", qr, Symbology::QrCode),
    ] {
        let mut page = pasted(&matrix, (800, 600), (60, 60));
        for (a, b) in page.iter_mut().zip(pasted(&other, (800, 600), (300, 400))) {
            *a = (*a).min(b);
        }
        let scan = scan_gray(&page, 800, 600);
        let kinds: Vec<(Symbology, bool)> =
            scan.codes.iter().map(|c| (c.symbology, c.placed)).collect();
        assert!(
            kinds.contains(&(Symbology::DataMatrix, false)),
            "{name}: {kinds:?}"
        );
        assert!(kinds.contains(&(kind, true)), "{name}: {kinds:?}");
        assert_eq!(kinds.len(), 2, "{name}: {kinds:?}");
    }
}

/// rxing gives no points for a Data Matrix of one pixel a module. The box is then the part of
/// the picture that was read, and the code says that its place is not known.
#[test]
fn a_code_without_a_place_says_so() {
    let m = modules(Symbology::DataMatrix, "AB12", None);
    for (px, placed) in [(1, false), (2, true)] {
        let page = pasted(&m.gray(px, 2, 0), (800, 600), (500, 400));
        let scan = scan_gray(&page, 800, 600);
        assert_eq!(scan.codes.len(), 1, "{px} pixels a module");
        assert_eq!(scan.codes[0].placed, placed, "{px} pixels a module");
    }
}

/// `page` (`w` by `h` pixels) turned half around.
fn reversed(page: &[u8]) -> Vec<u8> {
    page.iter().rev().copied().collect()
}

/// rxing gives a wrong end for a Code 39. Its box is that of its bars wherever it stands, lying,
/// upright and both ways round, also where the wrong end falls on the right start.
#[test]
fn a_code_39_is_boxed_by_its_bars_wherever_it_stands() {
    let code = modules(Symbology::Code39, "K36M", None).gray(2, 10, 20);
    let bars = code.1 - 40;
    let (w, h) = (900, 100);
    for at in [0, 60, bars, bars + 7, 400, w - code.1] {
        let page = pasted(&code, (w, h), (at, 10));
        let (from, to) = (at + 20, at + 20 + bars);
        let lying = |f, t| [f, 10, t, 10 + code.2];
        let up = |f, t| [10, f, 10 + code.2, t];
        for (name, page, w, h, want) in [
            ("lying", page.clone(), w, h, lying(from, to)),
            ("reversed", reversed(&page), w, h, lying(w - to, w - from)),
            ("upright", upright(&page, w, h), h, w, up(from, to)),
            (
                "upright, reversed",
                reversed(&upright(&page, w, h)),
                h,
                w,
                up(w - to, w - from),
            ),
        ] {
            let scan = scan_gray(&page, w, h);
            let what = format!("{name} at {at}: {:?}, want {want:?}", scan.codes);
            assert_eq!(scan.codes.len(), 1, "{what}");
            let b = scan.codes[0].bounds;
            let along = usize::from(h > w);
            assert!(b[along].abs_diff(want[along]) <= 2, "{what}");
            assert!(b[along + 2].abs_diff(want[along + 2]) <= 2, "{what}");
        }
    }
}

/// The box of a Code 39 is painted over: a code beside it is still read.
#[test]
fn a_code_39_hides_no_code_beside_it() {
    let a = modules(Symbology::Code39, "K36M", None).gray(2, 10, 20);
    let b = modules(Symbology::Code128, "NEIGHBOUR 12345", None).gray(2, 10, 20);
    let (w, h) = (3_000, a.2.max(b.2) + 6);
    let mut page = pasted(&a, (w, h), (1_200, 0));
    // Its bars are a little shorter, so the first rows read show only the Code 39.
    let mut low = b.clone();
    low.0[..(b.1 * 24) as usize].fill(255);
    for (p, q) in page.iter_mut().zip(pasted(&low, (w, h), (1_100 - b.1, 0))) {
        *p = (*p).min(q);
    }
    for (page, w, h) in [(page.clone(), w, h), (upright(&page, w, h), h, w)] {
        let mut kinds: Vec<Symbology> = scan_gray(&page, w, h)
            .codes
            .iter()
            .map(|c| c.symbology)
            .collect();
        kinds.sort();
        assert_eq!(kinds, [Symbology::Code128, Symbology::Code39]);
    }
}

/// rxing looks for more codes in crops beside one it has found, and a crop can go through an ITF
/// code. The piece reads as a shorter number, which is not given.
#[test]
fn an_itf_code_cut_by_a_crop_is_not_read_short() {
    let text = "45064671173495";
    let itf = modules(Symbology::Itf, text, None).gray(1, 10, 20);
    let other = modules(Symbology::Code39, "K36M", None).gray(1, 10, 20);
    let (w, h) = (900, itf.2.max(other.2));
    let mut whole = 0;
    for at in (240..700).step_by(4) {
        let mut page = pasted(&itf, (w, h), (100, 0));
        for (p, q) in page.iter_mut().zip(pasted(&other, (w, h), (at, 0))) {
            *p = (*p).min(q);
        }
        for c in scan_gray(&page, w, h).codes {
            if c.symbology == Symbology::Itf {
                assert_eq!(c.payload, Payload::Text(text.into()), "at {at}");
                whole += 1;
            }
        }
    }
    assert!(whole > 0);
}

/// A tile that ends inside an ITF code shows a piece of it, and the piece may read as a shorter
/// number. The line in the whole picture shows that the bars go on.
#[test]
fn an_itf_code_cut_by_a_tile_is_not_read_short() {
    let text = "94974035545616221936";
    let itf = modules(Symbology::Itf, text, None).gray(3, 10, 20);
    let limits = Limits {
        tile_pixels: 900 * 900,
        time: Duration::from_secs(600),
        ..Limits::default()
    };
    let (w, h) = (1_500, 700);
    let (mut whole, mut places) = (0, 0);
    for at in [450, 612, 700] {
        let mut page = pasted(&itf, (w, h), (at, 300));
        // Lines past the quiet zone are no bars of the code.
        for (i, p) in page.iter_mut().enumerate() {
            let x = i as u32 % w;
            if x > at + itf.1 && x % 40 < 6 {
                *p = 0;
            }
        }
        let light: Vec<u8> = page.iter().map(|p| 255 - p).collect();
        for (name, page, w, h) in [
            ("lying", page.clone(), w, h),
            ("upright", upright(&page, w, h), h, w),
            ("light on dark", light, w, h),
        ] {
            let picture = Picture {
                pixels: Pixels::Gray(&page),
                width: w,
                height: h,
            };
            let scan = decode(&picture, &limits).expect("scan");
            places += 1;
            for c in scan.codes {
                assert_eq!(c.payload, Payload::Text(text.into()), "{name} at {at}");
                whole += 1;
            }
        }
    }
    assert_eq!(whole, places);
}

/// A code with modules of one pixel has no bar with a pixel inside it. It is one code all the
/// same, boxed by its bars.
#[test]
fn a_code_of_one_pixel_modules_is_one_code() {
    for (kind, text) in [
        (Symbology::Code39, "K15M"),
        (Symbology::Code128, "C1289R7"),
        (Symbology::Itf, "45064671173495"),
    ] {
        let code = modules(kind, text, None).gray(1, 10, 80);
        let (w, h) = (700, code.2 + 40);
        let page = pasted(&code, (w, h), (300, 20));
        for (name, page, w, h, along) in [
            ("lying", page.clone(), w, h, 0),
            ("upright", upright(&page, w, h), h, w, 1),
        ] {
            let scan = scan_gray(&page, w, h);
            let what = format!("{kind:?} {name}: {:?}", scan.codes);
            assert_eq!(scan.codes.len(), 1, "{what}");
            let b = scan.codes[0].bounds;
            assert!(b[along].abs_diff(310) <= 2, "{what}");
            assert!(b[along + 2].abs_diff(290 + code.1) <= 2, "{what}");
            let across = b[3 - along] - b[1 - along];
            // Without the ten rows of paper on each side.
            assert!(across.abs_diff(code.2 - 20) <= 2, "{what}");
        }
    }
}

/// rxing takes the first start and the last end of a row for one ITF code, so two in a row hide
/// each other. A last look hides what stands beside a Code 39, here a few rows of the second ITF
/// code: the first one is read there, and boxed by all of its bars.
#[test]
fn a_code_beside_a_part_that_is_hidden_is_boxed_whole() {
    let first = modules(Symbology::Itf, "640027873789", None).gray(2, 10, 120);
    let second = modules(Symbology::Itf, "192261905194", None).gray(2, 10, 120);
    let low = modules(Symbology::Code39, "K36M", None).gray(2, 10, 16);
    let (w, h) = (1_700, first.2);
    let mut page = pasted(&first, (w, h), (60, 0));
    // The wrong end of the Code 39 is at half of its right end, left of the second code.
    let (at, start) = (560, 900);
    for (code, at) in [(&second, (at, 0)), (&low, (start, 60))] {
        for (p, q) in page.iter_mut().zip(pasted(code, (w, h), at)) {
            *p = (*p).min(q);
        }
    }
    let scan = scan_gray(&page, w, h);
    let what = format!("{:?}", scan.codes);
    assert_eq!(scan.codes.len(), 3, "{what}");
    for c in scan.codes.iter().filter(|c| c.symbology == Symbology::Itf) {
        assert!(
            c.bounds[1].abs_diff(20) <= 2 && c.bounds[3].abs_diff(h - 20) <= 2,
            "{what}"
        );
    }
}

/// Tiles overlap by more than half, so three of them can see a part of one linear code: the
/// first its upper rows, the last its lower ones. It is one code with one box.
#[test]
fn a_linear_code_over_three_tiles_is_one_code() {
    let code = modules(Symbology::Itf, "640027873789", None).gray(2, 10, 200);
    let (w, h) = (1_000, 1_000);
    let limits = Limits {
        tile_pixels: 500_000,
        ..unhurried()
    };
    for top in [370, 400, 430, 460] {
        let page = pasted(&code, (w, h), (100, top));
        for (name, page, across) in [
            ("lying", page.clone(), 1),
            ("upright", upright(&page, w, h), 0),
        ] {
            let picture = Picture {
                pixels: Pixels::Gray(&page),
                width: w,
                height: h,
            };
            let codes = decode(&picture, &limits).expect("scan").codes;
            let what = format!("{name} at {top}: {codes:?}");
            assert_eq!(codes.len(), 1, "{what}");
            let b = codes[0].bounds;
            assert!(
                b[across + 2] - b[across] + 4 >= code.2 - 40,
                "{what}, {} high",
                code.2
            );
        }
    }
}

/// A Code 39 of two pixels a module, turned by 8 degrees, with the soft edges of a scan: its
/// bars move by a part of a pixel from line to line.
#[test]
fn a_soft_leaning_code_39_is_read() {
    // Drawn three times as large, then the mean of three by three pixels.
    let (g, gw, gh) = modules(Symbology::Code39, "ABC-12", None).gray(6, 10, 180);
    let (large, side, _) = turned(&g, gw, gh, 8.0);
    let small = side / 3;
    let soft: Vec<u8> = (0..small * small)
        .map(|i| (3 * (i % small), 3 * (i / small)))
        .map(|(x, y)| {
            let nine = (0..9).map(|k| large[((y + k / 3) * side + x + k % 3) as usize]);
            (nine.map(u32::from).sum::<u32>() / 9) as u8
        })
        .collect();
    let codes = texts(&scan_gray(&soft, small, small));
    assert_eq!(codes, vec![(Symbology::Code39, "ABC-12".to_string())]);
}

/// A Code 39 that is turned a little is read along a level line, and the bars beside that line
/// are moved.
#[test]
fn a_leaning_code_39_is_read() {
    let code = modules(Symbology::Code39, "ABC-12", None);
    for (degrees, module, high) in [
        (0.0, 2, 40),
        (5.0, 2, 40),
        (8.0, 2, 60),
        (10.0, 3, 40),
        (14.0, 3, 60),
        // Hardly higher than the level line that crosses all its bars.
        (10.0, 3, 20),
        // The bars move by more than two pixels from line to line.
        (10.0, 6, 30),
        (15.0, 6, 40),
    ] {
        let (g, gw, gh) = code.gray(module, 10, high);
        let (page, w, h) = turned(&g, gw, gh, degrees);
        for (page, w, h) in [(page.clone(), w, h), (upright(&page, w, h), h, w)] {
            let codes = scan_gray(&page, w, h).codes;
            let what = format!("{degrees} degrees, {module} a module: {codes:?}");
            let whole = |c: &barcodes::Code| c.payload == Payload::Text("ABC-12".into());
            assert!(codes.iter().any(whole), "{what}");
        }
    }
}
