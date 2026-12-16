// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Memory bounds of inline SVG pictures in their own test binary: it installs a counting
//! allocator. The counters are per thread, so tests that run side by side do not see each
//! other's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn add(n: isize) {
    let _ = CURRENT.try_with(|c| {
        let now = c.get() + n;
        c.set(now);
        let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
    });
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as isize);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        add(-(l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        add(new as isize - l.size() as isize);
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The live heap peak above the level at the call, in bytes, while `f` runs.
fn peak_heap<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = CURRENT.with(|c| c.get());
    PEAK.with(|p| p.set(base));
    let out = f();
    let peak = PEAK.with(|p| p.get());
    (out, (peak - base).max(0) as usize)
}

fn run(html: &str) -> Body {
    let caps = Caps::default();
    let i = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: true,
        caps: &caps,
    };
    read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

/// `n` distinct inline SVG pictures, each with a long title and drawn text, under one shared
/// figure caption of 100 KB: the shape that copies the most per picture (bytes, alt text,
/// caption, drawn text).
fn page(n: usize) -> String {
    let title = "t".repeat(2000);
    let caption = "c ".repeat(50_000);
    let mut out = String::from("<figure>");
    for k in 0..n {
        out.push_str(&format!(
            "<svg><title>{title}{k}</title><rect width=\"{k}\"/><text>w{k}</text></svg>"
        ));
    }
    out.push_str(&format!("<figcaption>{caption}</figcaption></figure>"));
    out
}

#[test]
fn many_inline_svgs_hold_memory_linear_in_the_page() {
    let (small, small_peak) = peak_heap(|| run(&page(200)));
    let (large, large_peak) = peak_heap(|| run(&page(2000)));
    assert_eq!(small.assets.len(), 200);
    assert_eq!(large.assets.len(), 2000);
    let (small_in, large_in) = (page(200).len(), page(2000).len());
    eprintln!("input {small_in} -> {large_in}, peak {small_peak} -> {large_peak}");
    // Ten times the pictures, about nine times the input: the peak grows no faster than the
    // input does, with room for the allocator's rounding.
    assert!(
        large_peak as f64 / small_peak as f64 <= 1.5 * large_in as f64 / small_in as f64,
        "{small_peak} -> {large_peak} for {small_in} -> {large_in}"
    );
    // And it stays a small multiple of the input: no copy of the shared caption per picture.
    assert!(large_peak <= 40 * large_in, "{large_peak} for {large_in}");
}

#[test]
fn inline_svgs_without_a_caption_grow_with_the_page() {
    // Without the caption cap in play, the held copies are the pictures' own bytes, alt text
    // and drawn text: linear in the page.
    let plain = |n: usize| -> String {
        let title = "t".repeat(2000);
        (0..n)
            .map(|k| format!("<p><svg><title>{title}{k}</title><rect width=\"{k}\"/><text>w{k}</text></svg></p>"))
            .collect()
    };
    let (small_in, large_in) = (plain(200).len(), plain(2000).len());
    let (_, small_peak) = peak_heap(|| run(&plain(200)));
    let (large, large_peak) = peak_heap(|| run(&plain(2000)));
    assert_eq!(large.assets.len(), 2000);
    eprintln!("input {small_in} -> {large_in}, peak {small_peak} -> {large_peak}");
    assert!(
        large_peak as f64 / small_peak as f64 <= 1.5 * large_in as f64 / small_in as f64,
        "{small_peak} -> {large_peak} for {small_in} -> {large_in}"
    );
    assert!(large_peak <= 40 * large_in, "{large_peak} for {large_in}");
}

#[test]
fn a_huge_text_past_the_svg_room_is_not_escaped_whole() {
    // One text node of 4 MB past a room of 64 KiB: `>` escapes to four times its size, `a`
    // to its own size. The writer stops at the room, so both hold about the same memory.
    let caps = Caps {
        max_svg_bytes: 64 << 10,
        ..Caps::default()
    };
    let page = |c: &str| {
        format!(
            "<p><svg><rect width=\"1\"/><text>{}</text></svg></p>",
            c.repeat(4 << 20)
        )
    };
    let run_with = |html: &str| {
        let i = BodyInput {
            bytes: html.as_bytes(),
            name: "page.html",
            transport_charset: None,
            declared_mime: None,
            base: None,
            resolver: None,
            container: "archive",
            anchor_prefix: "",
            asset_prefix: "",
            loss_prefix: "",
            chrome: Chrome::Off,
            extract_assets: true,
            caps: &caps,
        };
        read_body(
            &i,
            &mut BodyState::default(),
            &Budget::new(Limits::default()),
        )
    };
    let (gt, gt_peak) = peak_heap(|| run_with(&page(">")));
    let (a, a_peak) = peak_heap(|| run_with(&page("a")));
    assert!(gt.assets.is_empty() && a.assets.is_empty());
    eprintln!("peak with > {gt_peak}, with a {a_peak}");
    assert!(gt_peak <= a_peak + a_peak / 5, "{gt_peak} against {a_peak}");
}
