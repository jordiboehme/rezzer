// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Memory bounds of the picture reading in their own test binary: it installs a counting
//! allocator. The counters are per thread, so tests that run side by side do not see each
//! other's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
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

/// A part resolver that cuts every part.
struct CutAll;

impl PartResolver for CutAll {
    fn resolve(&self, written: &str, _: &str) -> Result<PartRef<'_>, PartMiss> {
        Err(PartMiss::Cut {
            size: 99_000_000,
            part: written.to_owned(),
        })
    }
}

fn run(html: &str, base: Option<&str>, resolver: Option<&dyn PartResolver>) -> Body {
    let caps = Caps::default();
    let i = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base,
        resolver,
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

#[test]
fn a_list_of_many_short_sources_is_held_once_for_all_imgs() {
    // A `picture` with 30,000 one-byte candidates and many imgs: the list is stored once,
    // whatever the number of imgs.
    let page = |n: usize| {
        format!(
            "<picture><source srcset=\"{}a\">{}</picture>",
            "a, ".repeat(29_999),
            "<img src=\"cid:x\">".repeat(n)
        )
    };
    let (few, few_peak) = peak_heap(|| run(&page(10), None, None));
    let (many, many_peak) = peak_heap(|| run(&page(100), None, None));
    assert_eq!(few.page.pictures.len(), 10);
    assert_eq!(many.page.pictures.len(), 100);
    assert_eq!(many.page.picture_sources.len(), 1);
    assert_eq!(many.page.picture_sources[0].len(), 30_000);
    // 90 imgs more: about 100 KB of notes, not 90 copies of a 1.2 MB list.
    assert!(
        many_peak <= few_peak + (1 << 20),
        "{few_peak} vs {many_peak}"
    );
}

#[test]
fn cut_parts_on_a_long_base_do_not_hold_the_base_per_address() {
    // Each distinct relative address names a part that is cut. Past the address total no
    // resolved address is kept: the held memory grows with the input, not with the base.
    let base = format!("https://e.example/{}/", "b".repeat(8000));
    let page = |n: usize| -> String { (0..n).map(|k| format!("<img src=\"x{k}.png\">")).collect() };
    let small = page(3000);
    let large = page(12_000);
    let (b, small_peak) = peak_heap(|| run(&small, Some(&base), Some(&CutAll)));
    assert_eq!(b.page.pictures.len(), 3000);
    let (b, large_peak) = peak_heap(|| run(&large, Some(&base), Some(&CutAll)));
    assert_eq!(b.page.pictures.len(), 12_000);
    // A picture holds about 1 KB (tree node, walk picture, note, memo keys); keeping the
    // base for each of the 9,000 more addresses would add 8 KB each, 72 MB.
    assert!(
        large_peak <= small_peak + 9000 * 2048,
        "{small_peak} vs {large_peak}"
    );
}

#[test]
fn remote_pictures_on_a_long_base_are_held_within_the_address_total() {
    // Each distinct relative address is remote under the base and stored in its resolved
    // form (8 KB). The stored copies (note, mark, listing, memo) are charged to the page's
    // address total: past it nothing more is kept, so the held memory grows with the input.
    let base = format!("https://e.example/{}/", "b".repeat(8000));
    let page = |n: usize| -> String {
        (0..n)
            .map(|k| format!("<p><img src=\"x{k}.png\" alt=\"p\"></p>"))
            .collect()
    };
    let small = page(3000);
    let large = page(12_000);
    let (b, small_peak) = peak_heap(|| run(&small, Some(&base), None));
    assert_eq!(b.page.pictures.len(), 3000);
    assert!(b.page.pictures.iter().all(|n| n.kind == "remote"));
    let (b, large_peak) = peak_heap(|| run(&large, Some(&base), None));
    assert_eq!(b.page.pictures.len(), 12_000);
    // Keeping four 8 KB copies for each of the 9,000 more pictures would add 288 MB.
    assert!(
        large_peak <= small_peak + 9000 * 2048,
        "{small_peak} vs {large_peak}"
    );
}

#[test]
fn many_places_of_remote_pictures_grow_with_the_input() {
    // Distinct short remote addresses: each is noted, marked and listed once; the memory per
    // picture is a small constant.
    let distinct = |n: usize| -> String {
        (0..n)
            .map(|k| format!("<p><img src=\"https://e.example/{k}.png\"></p>"))
            .collect()
    };
    let (b, few) = peak_heap(|| run(&distinct(2000), None, None));
    assert_eq!(b.embedded.len(), 2000);
    let (b, many) = peak_heap(|| run(&distinct(20_000), None, None));
    assert_eq!(b.embedded.len(), 20_000);
    assert!(many <= few + 18_000 * 4096, "{few} vs {many}");
    // One address at many places: listed once, the places cost their notes and marks only.
    let same = |n: usize| -> String { "<p><img src=\"https://e.example/one.png\"></p>".repeat(n) };
    let (b, few) = peak_heap(|| run(&same(2000), None, None));
    assert_eq!(b.embedded.len(), 1);
    let (b, many) = peak_heap(|| run(&same(20_000), None, None));
    assert_eq!(b.embedded.len(), 1);
    assert_eq!(b.page.pictures.len(), 20_000);
    assert!(many <= few + 18_000 * 4096, "{few} vs {many}");
}
