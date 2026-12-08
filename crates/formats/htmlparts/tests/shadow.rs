// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Declarative shadow roots (spec 13.5): the shadow tree is read in place of its host's
//! children, each `slot` takes the light children assigned to it (else shows its fallback),
//! light children no slot takes are hidden, and the read is the same above and below the depth
//! cap.

use htmlparts::{Caps, ControlMap, HBlock, WalkOptions, Walked, hidden, parse_html, walk};

fn walked_with(html: &str, caps: &Caps) -> Walked {
    let t = parse_html(html, caps, &mut || true).tree;
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        caps,
        &mut || true,
    )
}

fn walked(html: &str) -> Walked {
    walked_with(html, &Caps::default())
}

fn blocks(html: &str) -> Vec<HBlock> {
    walked(html).blocks
}

fn dump(w: &Walked) -> String {
    format!("{:?}", w.blocks)
}

/// The position of `word` in `d`, which must hold it.
fn at(d: &str, word: &str) -> usize {
    d.find(word)
        .unwrap_or_else(|| panic!("{word} is missing: {d}"))
}

#[test]
fn slots_assign_light_children() {
    let w = walked(
        "<body><my-card><template shadowrootmode=open>\
         <h2><slot name=title>UNTITLED</slot></h2><p>BEFORE</p><slot>FALLBACK</slot>\
         <p>AFTER <slot name=empty>EMPTYFALLBACK</slot></p></template>\
         <span slot=title>CARDTITLE</span>LIGHTTEXT<b>BOLD</b></my-card>",
    );
    let d = dump(&w);
    // Named to named, the rest to the first unnamed slot, in place of the slot.
    assert!(at(&d, "CARDTITLE") < at(&d, "BEFORE"), "{d}");
    assert!(at(&d, "BEFORE") < at(&d, "LIGHTTEXT"), "{d}");
    assert!(at(&d, "LIGHTTEXT") < at(&d, "BOLD"), "{d}");
    assert!(at(&d, "BOLD") < at(&d, "AFTER"), "{d}");
    // A slot with assigned children does not show its fallback; an empty one does.
    assert!(at(&d, "AFTER") < at(&d, "EMPTYFALLBACK"), "{d}");
    assert!(!d.contains("UNTITLED") && !d.contains("\"FALLBACK"), "{d}");
    assert!(
        matches!(&w.blocks[0], HBlock::Heading { level: 2, .. }),
        "{d}"
    );
    assert_eq!(w.facts.hidden, 0);
}

#[test]
fn white_space_assigned_to_a_slot_hides_its_fallback() {
    // A text child of the host is assigned to the unnamed slot, white space too (DOM "find
    // slottables"): the fallback is not shown.
    let d = dump(&walked(
        "<my-el>\n<template shadowrootmode=open><p>S <slot>FALLBACK</slot></p></template>\n</my-el>",
    ));
    assert!(d.contains("\"S\""), "{d}");
    assert!(!d.contains("FALLBACK"), "{d}");
    let d = dump(&walked(
        "<my-el><template shadowrootmode=open><p>S <slot>FALLBACK</slot></p></template></my-el>",
    ));
    assert!(d.contains("FALLBACK"), "{d}");
}

#[test]
fn unslotted_children_count_as_hidden() {
    let w = walked(
        "<body><my-el><template shadowrootmode=open><p>SHADOW</p><slot name=a></slot></template>\
         <i>UNSLOTTED</i><b slot=zzz>WRONGSLOT</b><b slot=a>KEPT</b></my-el>",
    );
    let d = dump(&w);
    assert!(at(&d, "SHADOW") < at(&d, "KEPT"), "{d}");
    assert!(!d.contains("UNSLOTTED") && !d.contains("WRONGSLOT"), "{d}");
    // Two light children no slot takes: hidden parts, the first one named.
    assert_eq!(w.facts.hidden, 2);
    assert_eq!(w.facts.hidden_first.as_deref(), Some("UNSLOTTED"));
}

#[test]
fn nested_shadow_roots_pass_slotted_content_on() {
    // The outer light child goes to the outer slot, which is itself a light child of the
    // inner host and goes to the inner slot.
    let d = dump(&walked(
        "<outer-el><template shadowrootmode=open><inner-el>\
         <template shadowrootmode=open><p>IN1 <slot></slot> IN2</p></template>\
         <slot></slot></inner-el></template><b>LIGHT</b></outer-el>",
    ));
    assert!(at(&d, "IN1") < at(&d, "LIGHT"), "{d}");
    assert!(at(&d, "LIGHT") < at(&d, "IN2"), "{d}");
}

/// Carry 5 (B8a review): a `template shadowrootmode` that fails to attach is an ordinary
/// inert template: not read, counted.
#[test]
fn a_shadow_root_that_does_not_attach_is_an_inert_template() {
    let w = walked(
        "<div><template shadowrootmode=open><p>FIRSTROOT</p></template>\
         <template shadowrootmode=open><p>SECONDROOT</p></template></div>\
         <a href=x><template shadowrootmode=open><p>ANCHORROOT</p></template>link</a>\
         <section><template shadowrootmode=closed><p>CLOSEDROOT</p></template></section>",
    );
    let d = dump(&w);
    assert!(d.contains("FIRSTROOT") && d.contains("CLOSEDROOT"), "{d}");
    // The host already has a shadow root; an `a` cannot take one.
    assert!(
        !d.contains("SECONDROOT") && !d.contains("ANCHORROOT"),
        "{d}"
    );
    assert_eq!(w.facts.templates, 2);
}

#[test]
fn script_in_shadow_content_stays_out() {
    let w = walked(
        "<my-el><template shadowrootmode=open><p>SHOWN</p><script>SECRETJS</script>\
         <slot><script>FALLJS</script>FB</slot></template></my-el>",
    );
    let d = dump(&w);
    assert!(d.contains("SHOWN") && d.contains("FB"), "{d}");
    assert!(!d.contains("SECRETJS") && !d.contains("FALLJS"), "{d}");
}

/// The numbered words of the blocks, in order.
fn words(b: &[HBlock]) -> Vec<String> {
    let d = format!("{b:?}");
    d.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 1 && w.starts_with('w') && w[1..].bytes().all(|c| c.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

/// A small fixed-seed generator (xorshift64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A host with a declarative shadow root: shadow content of text, blocks, inline elements
/// and slots (named, unnamed, with and without fallback, some inside a block), and light
/// children with and without a `slot` attribute (some naming no slot), some hidden, some
/// holding a nested host.
fn host(rng: &mut Rng, word: &mut u32, depth: u32) -> String {
    fn next_word(rng: &mut Rng, word: &mut u32) -> String {
        *word += 1;
        if rng.below(3) == 0 {
            format!(" w{word} ")
        } else {
            format!("w{word}")
        }
    }
    let names = ["", "a", "b"];
    let mut shadow = String::new();
    for _ in 0..=rng.below(4) {
        match rng.below(6) {
            0 => shadow.push_str(&next_word(rng, word)),
            1 => shadow.push_str(&format!("<p>{}</p>", next_word(rng, word))),
            2 => shadow.push_str(&format!("<em>{}</em>", next_word(rng, word))),
            3 => {
                let name = names[rng.below(3) as usize];
                let fb = if rng.below(2) == 0 {
                    next_word(rng, word)
                } else {
                    String::new()
                };
                let slot = if name.is_empty() {
                    format!("<slot>{fb}</slot>")
                } else {
                    format!("<slot name={name}>{fb}</slot>")
                };
                if rng.below(2) == 0 {
                    shadow.push_str(&format!("<div>{slot}</div>"));
                } else {
                    shadow.push_str(&slot);
                }
            }
            4 => shadow.push_str(&format!("<div hidden>{}</div>", next_word(rng, word))),
            _ => {
                let name = names[rng.below(3) as usize];
                shadow.push_str(&format!(
                    "<p>{} <slot name={name}></slot></p>",
                    next_word(rng, word)
                ));
            }
        }
    }
    let mut light = String::new();
    for _ in 0..=rng.below(4) {
        let slot = ["", " slot=a", " slot=b", " slot=zz"][rng.below(4) as usize];
        match rng.below(6) {
            0 => light.push_str(&next_word(rng, word)),
            1 => light.push_str(&format!("<span{slot}>{}</span>", next_word(rng, word))),
            2 => light.push_str(&format!("<p{slot}>{}</p>", next_word(rng, word))),
            3 => light.push_str(&format!("<b{slot} hidden>{}</b>", next_word(rng, word))),
            4 if depth > 0 => {
                let inner = host(rng, word, depth - 1);
                light.push_str(&format!("<div{slot}>{inner}</div>"));
            }
            _ => light.push_str(&format!("<i{slot}>{}</i>", next_word(rng, word))),
        }
    }
    format!("<my-el><template shadowrootmode=open>{shadow}</template>{light}</my-el>")
}

/// Carry 2 (B3a ruling): below the depth cap a declarative shadow root reads as it does above
/// it: slots take their light children, unslotted children stay hidden. The cap falls before
/// the host (300), at the host, inside the shadow tree and inside a light child (250 to 254).
#[test]
fn below_the_depth_cap_a_shadow_root_reads_as_above_it() {
    let mut cases: Vec<String> = [
        "<my-el><template shadowrootmode=open><p>S1</p><slot></slot><p>S2</p></template>\
         <b>L</b></my-el>",
        "<my-el><template shadowrootmode=open>A<slot name=x>F</slot>B</template>\
         <i>U</i><span slot=x>X</span></my-el>",
        "<my-el><template shadowrootmode=open><slot>F</slot></template></my-el>after",
        "before<my-el><template shadowrootmode=open>T</template>L</my-el>",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let mut rng = Rng(0x5ad0_57a7);
    for _ in 0..300 {
        let mut word = 0;
        cases.push(host(&mut rng, &mut word, 1));
    }
    for case in &cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let ten = blocks(&page(10));
        assert_eq!(blocks(&page(300)), ten, "300: {case}");
        // Where the cap falls inside a shadow tree or a light child, a slot's light children
        // stand in a flat run without being part of it: the words are the same, in the same
        // order, none lost or doubled; how runs split into paragraphs may differ.
        for levels in [250, 251, 252, 253, 254] {
            assert_eq!(
                words(&blocks(&page(levels))),
                words(&ten),
                "{levels}: {case}"
            );
        }
        let hid = |levels: usize| {
            let w = walked(&page(levels));
            (w.facts.hidden, w.facts.hidden_first)
        };
        assert_eq!(hid(300), hid(10), "hidden: {case}");
    }
}
