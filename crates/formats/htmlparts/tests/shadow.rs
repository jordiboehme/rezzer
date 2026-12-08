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

/// The numbered words of the blocks in order, each with the marks of its text run (`em`,
/// `strong`, `strike`, `code`) and the kind of block it is in (paragraph splits aside).
fn marked(b: &[HBlock]) -> Vec<String> {
    let d = format!("{b:?}");
    let mut out = Vec::new();
    let mut rest = d.as_str();
    let mut seen = 0usize;
    while let Some(at) = rest.find("Text { text: \"") {
        let before = &d[..seen + at];
        let kind = ["Heading", "List", "Quote", "Code", "Table", "Details"]
            .iter()
            .filter_map(|k| before.rfind(k).map(|i| (i, *k)))
            .max()
            .map_or("", |(_, k)| k);
        rest = &rest[at + 14..];
        seen += at + 14;
        let end = rest.find("\", em: ").unwrap_or(rest.len());
        let text = &rest[..end];
        let marks = rest[end..].find('}').map_or("", |e| &rest[end..end + e]);
        for w in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            if w.len() > 1 && w.starts_with('w') && w[1..].bytes().all(|c| c.is_ascii_digit()) {
                out.push(format!("{w}{marks}{kind}"));
            }
        }
    }
    out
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
        // Where the cap falls inside a shadow tree or a light child, each word keeps its
        // place and its marks (emphasis, strong, struck, code). Only how runs split into
        // paragraphs may differ: that is the older behaviour of plain content at the cap.
        for levels in [245, 248, 250, 251, 252, 253, 254, 255, 256] {
            assert_eq!(
                marked(&blocks(&page(levels))),
                marked(&ten),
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

/// Review finding 2: the cap inside a light child that holds a nested host keeps the
/// emphasis of the shadow content after the slot.
#[test]
fn a_nested_flat_run_keeps_the_emphasis_after_it() {
    let case = "<my-el><template shadowrootmode=open><p>w1 <slot name=></slot></p><em>w2</em>\
                </template><div><my-el><template shadowrootmode=open><p> w8 </p></template>\
                <i>w9</i></my-el></div></my-el>";
    let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
    for levels in [250, 251, 252, 253] {
        assert_eq!(blocks(&page(levels)), blocks(&page(10)), "{levels}");
    }
}

/// Review finding 3: a slot inside a formula reads its light children, never the fallback of
/// a filled slot.
#[test]
fn a_slot_inside_a_formula_reads_its_light_children() {
    let d = dump(&walked(
        "<my-el><template shadowrootmode=open><p>M <math><mtext><slot>FALLBACKFB</slot>\
         </mtext></math></p></template><b>LIGHTWORD</b></my-el>",
    ));
    assert!(d.contains("LIGHTWORD"), "{d}");
    assert!(!d.contains("FALLBACKFB"), "{d}");
    let d = dump(&walked(
        "<my-el><template shadowrootmode=open><p>M <math><mtext><slot>FALLBACKFB</slot>\
         </mtext></math></p></template></my-el>",
    ));
    assert!(d.contains("FALLBACKFB"), "{d}");
}

/// Review finding 3: light children whose slot the read never enters (the fallback of an
/// `object` shown as a picture) are counted as left out; their scripts and handlers are
/// listed and counted.
#[test]
fn light_children_of_a_slot_never_entered_are_counted() {
    let w = walked(
        "<my-el><template shadowrootmode=open><object data=x.png type=image/png>\
         <slot></slot></object></template><script>var x=1</script>\
         <b onclick=\"go()\">BWORD</b><img src=pic.png alt=PICALT></my-el>",
    );
    assert!(
        w.listed
            .iter()
            .any(|l| matches!(l, htmlparts::Listed::Script { .. })),
        "{:?}",
        w.listed
    );
    assert_eq!(w.facts.handlers, 1);
    assert_eq!(w.facts.slotted_left_out, 3);
    assert_eq!(w.facts.slotted_pictures, 1);
    assert!(!dump(&w).contains("BWORD"));
}

/// Review finding 4: a table description and a landmark label read what a browser renders.
#[test]
fn descriptions_and_labels_read_the_rendered_tree() {
    let d = dump(&walked(
        "<table aria-describedby=d><tr><th>h</th></tr><tr><td>1</td></tr></table>\
         <div id=d><template shadowrootmode=open>SHOWNDESC <slot name=n></slot></template>\
         UNSLOTTEDDESC<b slot=n>SLOTTEDDESC</b></div>",
    ));
    assert!(d.contains("SHOWNDESC SLOTTEDDESC"), "{d}");
    assert!(!d.contains("UNSLOTTEDDESC"), "{d}");
    let t = parse_html(
        "<nav aria-labelledby=l><a href=x>a</a></nav><h2 id=l><template shadowrootmode=open>\
         SHOWNLABEL <slot>FALLBACKLABEL</slot></template><b slot=zz>UNSLOTTEDLABEL</b></h2>",
        &Caps::default(),
        &mut || true,
    )
    .tree;
    let h = hidden(&t, &[], &|_| false);
    let nav = (0..t.len() as u32)
        .map(htmlparts::NodeId)
        .find(|&n| t.element(n).is_some_and(|e| e.local == "nav"))
        .unwrap();
    let (_, label) = htmlparts::Landmarks::new(&t, &h).classify(nav).unwrap();
    assert_eq!(label.as_deref(), Some("SHOWNLABEL FALLBACKLABEL"));
}

/// Review finding 10: `shadowrootmode` is an enumerated attribute, compared without case.
#[test]
fn shadowrootmode_is_read_without_case() {
    let w = walked("<my-el><template shadowrootmode=OPEN><p>UPPERROOT</p></template></my-el>");
    assert!(dump(&w).contains("UPPERROOT"));
    assert_eq!(w.facts.templates, 0);
}

/// Review finding 11: two slots of one name: the first takes the light children, the second
/// shows its fallback.
#[test]
fn the_first_slot_of_a_name_takes_the_light_children() {
    let d = dump(&walked(
        "<my-el><template shadowrootmode=open><p>A <slot name=s>FB1</slot></p>\
         <p>B <slot name=s>FB2</slot></p></template><b slot=s>LIGHT</b></my-el>",
    ));
    assert!(
        d.contains("LIGHT") && d.contains("FB2") && !d.contains("FB1"),
        "{d}"
    );
    assert!(d.find("LIGHT") < d.find("FB2"), "{d}");
}

/// Review finding 6: custom elements are inline, so the math path stops at the block around
/// them: the formula is shown, the hidden block's other text is not (EPUB reads the same).
#[test]
fn a_custom_element_is_inline_on_the_math_path() {
    let w = walked("<div hidden><x-f><math><mi>x</mi></math></x-f>SECRETWORD</div>");
    let d = dump(&w);
    assert!(d.contains("Math"), "{d}");
    assert!(!d.contains("SECRETWORD"), "{d}");
}
