// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Declarative shadow roots (spec 13.5): the shadow tree is read in place of its host's
//! children, each `slot` takes the light children assigned to it (else shows its fallback),
//! light children no slot takes are hidden, and the read is the same above and below the depth
//! cap.

use htmlparts::{
    Caps, ControlMap, HBlock, WalkOptions, Walked, hidden, parse_html, walk, work_steps,
};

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
        // Where the cap falls inside a shadow tree or a light child, the read is the same.
        for levels in [245, 248, 250, 251, 252, 253, 254, 255, 256] {
            assert_eq!(blocks(&page(levels)), ten, "{levels}: {case}");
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

/// What a read gives that a cap must not change: the blocks and the counts of what was left
/// out, listed or counted.
fn read_facts(w: &Walked) -> String {
    let scripts = w
        .listed
        .iter()
        .filter(|l| matches!(l, htmlparts::Listed::Script { .. }))
        .count();
    format!(
        "{:?}\nhidden={} first={:?} left={} pics={} handlers={} not_read={} scripts={scripts}",
        w.blocks,
        w.facts.hidden,
        w.facts.hidden_first,
        w.facts.slotted_left_out,
        w.facts.slotted_pictures,
        w.facts.handlers,
        w.facts.not_read,
    )
}

/// Re-review N1 and N4: light children of a slot the read never enters, and unslotted light
/// children in a formula, read below the depth cap exactly as above it: left out, counted,
/// their scripts listed.
#[test]
fn slots_never_entered_read_the_same_below_the_cap() {
    let cases = [
        "<my-el><template shadowrootmode=open><select><option><slot></slot></option></select>\
         </template><b>INSEL</b><script>SELJS</script></my-el>",
        "<my-el><template shadowrootmode=open><object data=x.png type=image/png><slot></slot>\
         </object></template><b>INOBJ</b><img src=p.png alt=OBJALT></my-el>",
        "<my-el><template shadowrootmode=open><p>M <math><semantics><mi>x</mi>\
         <annotation-xml encoding='application/xhtml+xml'><slot></slot></annotation-xml>\
         </semantics></math></p></template><b>INANN</b></my-el>",
        "<p>M <math><mtext><my-el><template shadowrootmode=open>SHADOWINMATH <slot></slot>\
         </template><b>LIGHTINMATH</b><i slot=no>UNSLOTTED</i></my-el></mtext></math></p>",
        "<my-el><template shadowrootmode=open><p>M <math><mtext><slot>FALLBACKFB</slot>\
         </mtext></math></p></template><b>LIGHTWORD</b></my-el>",
        "<my-el><template shadowrootmode=open><p>S <slot name=a></slot></p></template>\
         <b>UNSLOTTEDPLAIN</b></my-el>",
    ];
    for case in cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let ten = read_facts(&walked(&page(10)));
        for t in [
            "INSEL",
            "INOBJ",
            "OBJALT",
            "INANN",
            "UNSLOTTED<",
            "FALLBACKFB",
            "UNSLOTTEDPLAIN",
        ] {
            assert!(
                !ten.split('\n').next().unwrap().contains(t),
                "{t} at 10: {ten}"
            );
        }
        for levels in [245, 248, 250, 251, 252, 253, 254, 300] {
            let got = read_facts(&walked(&page(levels)));
            if case.contains("<math>") {
                // Below the cap a formula's text is cut where the cap falls in it (the older
                // flat-tree limit of formulas): the counts are the same, and no left out word
                // is shown.
                assert_eq!(
                    got.split('\n').nth(1),
                    ten.split('\n').nth(1),
                    "{levels}: {case}"
                );
                let shown = got.split('\n').next().unwrap();
                for t in ["INANN", "UNSLOTTED\"", "FALLBACKFB"] {
                    assert!(!shown.contains(t), "{t} at {levels}: {got}");
                }
            } else {
                assert_eq!(got, ten, "{levels}: {case}");
            }
        }
    }
}

/// Re-review N4: a host's light child that no slot takes, inside a formula, is counted.
#[test]
fn an_unslotted_light_child_in_a_formula_is_counted() {
    let w = walked(
        "<p>M <math><mtext><my-el><template shadowrootmode=open>SHADOWINMATH <slot></slot>\
         </template><b>LIGHTINMATH</b><i slot=no>UNSLOTTED</i></my-el></mtext></math></p>",
    );
    assert!(!dump(&w).contains("UNSLOTTED<") && !dump(&w).contains("UNSLOTTED\""));
    assert_eq!(w.facts.slotted_left_out, 1, "{:?}", w.facts);
}

const TABLE: &str = "<tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr>";

/// The table descriptions of a page read at a depth.
fn descriptions(case: &str, levels: usize) -> (Vec<String>, u32) {
    let w = walked(&format!("<body>{}{case}", "<div>".repeat(levels)));
    let d = format!("{:?}", w.blocks);
    let found = d
        .match_indices("description: ")
        .map(|(i, _)| {
            let rest = &d[i + 13..];
            let end = rest.find(", ").unwrap_or(rest.len());
            rest[..end].to_owned()
        })
        .collect();
    (found, w.facts.descriptions_left_out)
}

/// Re-review N2: the description budget counts the text of shadow trees.
#[test]
fn a_description_read_from_a_shadow_tree_fits_the_budget() {
    let cases = [
        (
            format!(
                "<table aria-describedby=d>{TABLE}</table><div id=d><template shadowrootmode=open>\
                 SHADOWTEXT is longer than the light text <slot></slot></template>L</div>"
            ),
            "Some(\"SHADOWTEXT is longer than the light text L\")",
        ),
        (
            format!(
                "<table aria-describedby=d>{TABLE}</table><div id=d><x-a><template \
                 shadowrootmode=open>XA <slot></slot></template><y-b><template \
                 shadowrootmode=open>YB <slot></slot></template>DEEP</y-b></x-a></div>"
            ),
            "Some(\"XA YB DEEP\")",
        ),
    ];
    for (case, want) in &cases {
        for levels in [0, 10, 252] {
            assert_eq!(
                descriptions(case, levels),
                (vec![(*want).to_owned()], 0),
                "{levels}: {case}"
            );
        }
    }
}

/// Re-review N3: an id is looked up in the tree of the element that names it: a reference in
/// a shadow tree finds its target there (slots filled), never a document element with the
/// same id; a document reference never finds an element inside a shadow tree.
#[test]
fn references_resolve_in_their_own_tree() {
    let cases = [
        (
            format!(
                "<my-el><template shadowrootmode=open><table aria-describedby=d>{TABLE}</table>\
                 <div id=d>SHADOWD <slot></slot></div></template><b>LIGHTD</b></my-el>"
            ),
            Some("Some(\"SHADOWD LIGHTD\")"),
        ),
        (
            format!(
                "<my-el><template shadowrootmode=open><table aria-describedby=d>{TABLE}</table>\
                 <div id=d>SHADOWD <slot>FBD</slot></div></template><b>LIGHTD</b></my-el>\
                 <p id=d>DOCWRONGD</p>"
            ),
            Some("Some(\"SHADOWD LIGHTD\")"),
        ),
        (
            format!(
                "<table aria-describedby=d>{TABLE}</table><my-el><template shadowrootmode=open>\
                 <div id=d>SHADOWONLYD</div></template></my-el>"
            ),
            None,
        ),
        (
            format!(
                "<o-el><template shadowrootmode=open><i-el><template shadowrootmode=open>\
                 <table aria-describedby=d>{TABLE}</table><div id=d>IN <slot></slot></div>\
                 </template><slot></slot></i-el></template><b>FWD</b></o-el>"
            ),
            Some("Some(\"IN FWD\")"),
        ),
    ];
    for (case, want) in &cases {
        // Below the cap (300) an element's text stands after it, so a description reads
        // nothing there (as for any target); it must never read the document's element.
        let (deep, _) = descriptions(case, 300);
        assert!(
            !deep.iter().any(|d| d.contains("DOCWRONG")),
            "300: {deep:?}"
        );
        for levels in [10, 240] {
            let (got, _) = descriptions(case, levels);
            let want: Vec<String> = want.iter().map(|w| (*w).to_owned()).collect();
            if want.is_empty() {
                assert!(
                    got.is_empty() || got == ["None"],
                    "{levels}: {got:?} {case}"
                );
            } else {
                assert_eq!(got, want, "{levels}: {case}");
            }
        }
    }
    // A landmark label the same way.
    for levels in [10, 240] {
        let page = format!(
            "<body>{}<my-el><template shadowrootmode=open><nav aria-labelledby=l><a href=/a>A</a>\
             </nav><h2 id=l>SHADOWL <slot></slot></h2></template><b>LIGHTL</b></my-el>\
             <p id=l>DOCWRONG</p>",
            "<div>".repeat(levels)
        );
        let t = parse_html(&page, &Caps::default(), &mut || true).tree;
        let h = hidden(&t, &[], &|_| false);
        let w = walk(
            &t,
            &h,
            &ControlMap::default(),
            &WalkOptions { regions: true },
            &Caps::default(),
            &mut || true,
        );
        let d = dump(&w);
        assert!(d.contains("SHADOWL LIGHTL"), "{levels}: {d}");
        assert!(!d.contains("label: Some(\"DOCWRONG"), "{levels}: {d}");
    }
}

/// The work steps of parsing and walking a page with regions.
fn steps(page: &str) -> u64 {
    let before = work_steps().unwrap_or(0);
    let t = parse_html(page, &Caps::default(), &mut || true).tree;
    let h = hidden(&t, &[], &|_| false);
    let _ = walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions { regions: true },
        &Caps::default(),
        &mut || true,
    );
    work_steps().unwrap_or(0) - before
}

/// Re-review 2 R1: targets inside one shadow tree share one slot assignment: the work of k
/// descriptions and labels grows with k, not with its square.
#[test]
fn targets_in_a_shadow_tree_cost_linear_work() {
    if work_steps().is_none() {
        return;
    }
    let page = |k: usize| {
        let mut s = String::from("<my-el><template shadowrootmode=open>");
        for i in 0..k {
            s.push_str(&format!(
                "<table aria-describedby=d{i}><tr><td>1</td></tr></table><p id=d{i}>D{i}</p>\
                 <nav aria-labelledby=l{i}><a href=/a>A</a></nav><h2 id=l{i}>L{i}</h2>"
            ));
        }
        s.push_str("<slot></slot></template><b>LIGHT</b></my-el>");
        s
    };
    let small = steps(&page(150));
    let large = steps(&page(600));
    assert!(large < small * 6, "150: {small}, 600: {large}");
}

/// Re-review 2 R5: on a page with a shadow root, telling whether an element is in a shadow
/// tree costs no walk up its ancestors.
#[test]
fn ids_deep_in_a_page_with_a_shadow_root_cost_no_climb() {
    if work_steps().is_none() {
        return;
    }
    let page = |shadow: bool| {
        let mut s = "<div>".repeat(240);
        for i in 0..2000 {
            s.push_str(&format!("<b id=b{i}>x</b>"));
        }
        if shadow {
            s.push_str("<my-el><template shadowrootmode=open>S</template></my-el>");
        }
        s
    };
    let plain = steps(&page(false));
    let with = steps(&page(true));
    assert!(
        with < plain + plain / 2,
        "plain {plain}, with a shadow root {with}"
    );
}

/// Re-review 2 R2: below the depth cap an `object` picture reads its alt text, its inner
/// picture and link count as at depth 10.
#[test]
fn an_object_picture_reads_the_same_below_the_cap() {
    let cases = [
        "<object data=x.png type=image/png><p>OBJFB <b>BOLD</b></p><img src=i.png alt=IMGALT>\
         <a href=/l>OBJLINK</a></object><p>AFTER</p>",
        "<object data=x.png type=image/png><object data=y.png type=image/png>NESTFB</object>\
         OUTERFB</object><p>AFTER</p>",
    ];
    for case in cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let ten = walked(&page(10));
        let want = (read_facts(&ten), ten.facts.object_fallback_parts);
        for levels in [245, 248, 250, 251, 252, 253, 254, 255, 256, 300] {
            let w = walked(&page(levels));
            assert_eq!(
                (read_facts(&w), w.facts.object_fallback_parts),
                want,
                "{levels}: {case}"
            );
        }
    }
}

/// Re-review 2 R2: where the cap falls in a formula, its TeX annotation is read as above the
/// cap, or what is left out of it is counted; an `annotation-xml` part counts as a part.
#[test]
fn a_formula_annotation_below_the_cap_is_read_or_counted() {
    let case = "<p>M <math><semantics><mrow><mi>x</mi></mrow>\
                <annotation encoding=application/x-tex>TEXANN</annotation></semantics></math></p>";
    for levels in [10, 245, 248, 249, 250, 251, 252, 253, 254, 256, 300] {
        let w = walked(&format!("<body>{}{case}", "<div>".repeat(levels)));
        let d = dump(&w);
        assert!(
            // Where the cap lifts the annotation itself out of the formula it is a part of
            // a formula outside it, named as such.
            d.contains("TEXANN") || w.facts.lifted_left_out > 0 || w.facts.foreign_parts > 0,
            "{levels}: {d} {:?}",
            w.facts
        );
    }
    let xml = |inner: &str, levels: usize| {
        walked(&format!(
            "<body>{}<p>M <math><semantics><mi>x</mi>{inner}</semantics></math></p>",
            "<div>".repeat(levels)
        ))
        .facts
    };
    for levels in [253, 300] {
        let a = xml(
            "<annotation-xml encoding=MathML-Content><ci>CI</ci></annotation-xml>",
            levels,
        );
        let m = xml("<mrow><ci>CI</ci></mrow>", levels);
        assert_eq!(a.foreign_parts, m.foreign_parts, "{levels}");
    }
}

/// Re-review 2 R3: content the walk does not read below the cap does not split the line.
#[test]
fn an_unread_select_does_not_split_the_line_below_the_cap() {
    let case = "<p>X <select><option>A</option><option>B</option></select> Y</p>";
    let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
    let ten = blocks(&page(10));
    for levels in [250, 252, 253, 254, 256, 300] {
        assert_eq!(blocks(&page(levels)), ten, "{levels}");
    }
}

fn walked_page(html: &str, xml: bool) -> Walked {
    let caps = Caps::default();
    let t = htmlparts::parse_page(html, xml, &caps, &mut || true).0.tree;
    let h = hidden(&t, &[], &|_| false);
    walk(
        &t,
        &h,
        &ControlMap::default(),
        &WalkOptions::default(),
        &caps,
        &mut || true,
    )
}

/// Every `latex: Some(..)` value in a dump.
fn latex_values(d: &str) -> Vec<String> {
    d.match_indices("latex: Some(\"")
        .map(|(i, _)| {
            let rest = &d[i + 13..];
            rest[..rest.find('"').unwrap_or(rest.len())].to_owned()
        })
        .collect()
}

/// Re-review 3 C1: below the depth cap the alt text of an `object` picture and the TeX of a
/// formula take no text a browser never shows (script, style, raw text, template content,
/// element children of those in XHTML): the alt reads as at depth 10, the TeX is the
/// annotation's own text.
#[test]
fn lifted_alt_and_tex_take_no_raw_text() {
    let x = |levels: usize, body: &str| {
        format!(
            "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" \
             xmlns:h=\"http://www.w3.org/1999/xhtml\"><body>{}{body}{}</body></html>",
            "<div>".repeat(levels),
            "</div>".repeat(levels)
        )
    };
    let h = |levels: usize, body: &str| format!("<body>{}{body}", "<div>".repeat(levels));
    let obj = |inner: &str| {
        format!("<object data=\"x.png\" type=\"image/png\">OFB {inner} TAIL</object><p>AFTER</p>")
    };
    let mut cases: Vec<(String, bool)> = vec![
        (obj("<svg><script><g>TOKS</g></script></svg>"), false),
        (obj("<svg><style><g>RAWTAG</g></style></svg>"), false),
    ];
    for raw in [
        "script", "textarea", "style", "iframe", "noembed", "title", "template",
    ] {
        cases.push((obj(&format!("<{raw}>TOKS<b>RAWTAG</b></{raw}>")), true));
        cases.push((
            obj(&format!(
                "<span><{raw}><p>TOKS</p><b>RAWTAG</b></{raw}></span>"
            )),
            true,
        ));
    }
    for (case, xml) in &cases {
        let page = |levels: usize| {
            if *xml {
                x(levels, case)
            } else {
                h(levels, case)
            }
        };
        let ten = walked_page(&page(10), *xml);
        let want = (read_facts(&ten), ten.facts.object_fallback_parts);
        assert!(want.0.contains("OFB TAIL"), "{case}: {}", want.0);
        for levels in [245, 248, 250, 251, 252, 253, 254, 255, 256, 300] {
            let w = walked_page(&page(levels), *xml);
            let got = (read_facts(&w), w.facts.object_fallback_parts);
            assert!(
                !got.0.contains("TOKS") && !got.0.contains("RAWTAG"),
                "{levels}: {case}: {}",
                got.0
            );
            assert_eq!(got, want, "{levels}: {case}");
        }
    }
    // The TeX is the annotation's own text, never text of an element in it.
    let math = |inner: &str| {
        format!(
            "<p>M <m:math xmlns:m=\"http://www.w3.org/1998/Math/MathML\" display=\"block\">\
             <m:semantics><m:mi>x</m:mi><m:annotation encoding=\"application/x-tex\">\
             TEXA{inner}</m:annotation></m:semantics></m:math></p>"
        )
    };
    let tex = [
        (
            math("<h:script>TOKS<h:b>RAWTAG</h:b></h:script>"),
            true,
            "TEXA",
        ),
        (
            math("<h:span><h:script>TOKS<h:b>RAWTAG</h:b></h:script></h:span>"),
            true,
            "TEXA",
        ),
        (
            math("<h:textarea>TOKS<h:b>RAWTAG</h:b></h:textarea>"),
            true,
            "TEXA",
        ),
        (
            "<p>M <math display=block><semantics><mi>x</mi><annotation \
             encoding=application/x-tex>TA<mi>RAWTAG</mi>TC</annotation></semantics></math></p>"
                .to_owned(),
            false,
            "TATC",
        ),
    ];
    for (case, xml, want) in &tex {
        let page = |levels: usize| {
            if *xml {
                x(levels, case)
            } else {
                h(levels, case)
            }
        };
        let ten = dump(&walked_page(&page(10), *xml));
        assert_eq!(
            latex_values(&ten),
            vec![(*want).to_owned()],
            "{case}: {ten}"
        );
        for levels in [0, 245, 248, 249, 250, 251, 252, 253, 254, 256, 300] {
            let d = dump(&walked_page(&page(levels), *xml));
            assert!(
                !d.contains("TOKS") && !d.contains("RAWTAG"),
                "{levels}: {case}: {d}"
            );
            for v in latex_values(&d) {
                assert_eq!(v, *want, "{levels}: {case}: {d}");
            }
        }
    }
}

/// Re-review 3 I1: below the depth cap an svg or a formula in the fallback of an object
/// picture, a video or a select is named once, as at depth 10: by the alt text or the loss of
/// its element, not again as a part of svg or math left out.
#[test]
fn lifted_svg_and_math_in_named_content_count_once() {
    let cases = [
        "<object data=x.png type=image/png>OFB <svg width=9 height=9><circle r=2></circle>\
         <rect width=3 height=3></rect></svg> TAIL</object><p>AFTER</p>",
        "<object data=x.png type=image/png>OFB <math><mi>MX</mi><mn>2</mn></math> TAIL</object>\
         <p>AFTER</p>",
        "<video src=v.mp4>VFB <svg width=9 height=9><rect width=3 height=3></rect></svg></video>\
         <p>AFTER</p>",
        "<p>X <select><option>A <svg width=9 height=9><rect width=3 height=3></rect></svg>\
         </option></select> Y</p>",
    ];
    for case in cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let ten = walked(&page(10)).facts;
        let want = (
            ten.foreign_parts,
            ten.object_fallback_parts,
            ten.lifted_left_out,
        );
        for levels in [245, 248, 250, 251, 252, 253, 254, 255, 256, 300] {
            let f = walked(&page(levels)).facts;
            assert_eq!(
                (f.foreign_parts, f.object_fallback_parts, f.lifted_left_out),
                want,
                "{levels}: {case}"
            );
        }
    }
}

/// The label of the first `nav` of a page.
fn nav_label(html: &str) -> Option<String> {
    let t = parse_html(html, &Caps::default(), &mut || true).tree;
    let h = hidden(&t, &[], &|_| false);
    let nav = (0..t.len() as u32)
        .map(htmlparts::NodeId)
        .find(|&n| t.element(n).is_some_and(|e| e.local == "nav"))
        .unwrap();
    htmlparts::Landmarks::new(&t, &h).classify(nav).unwrap().1
}

/// Re-review 3 M1: element text keeps words apart where a block or a `br` ends or starts, at
/// every depth: descriptions, labels and alt text never join two words.
#[test]
fn element_text_keeps_words_apart_at_blocks() {
    let targets = [
        ("<div>NAMEA</div>SMITHB", "NAMEA SMITHB"),
        ("<p>ONE</p><p>TWO</p>THREE", "ONE TWO THREE"),
        ("<div><div><p>DA</p></div>DB</div>DC", "DA DB DC"),
        (
            "<template shadowrootmode=open>SHA<slot></slot></template><p>LIA</p>LIB",
            "SHA LIA LIB",
        ),
        ("BRA<br>BRB", "BRA BRB"),
        ("IN<b>LINE</b>X <i>Y</i>", "INLINEX Y"),
    ];
    for (inner, want) in targets {
        for levels in [0, 10, 248, 249, 250, 251, 252, 253, 254, 255, 256] {
            let pre = "<div>".repeat(levels);
            // From 253 on the cap lifts the target itself, and a target's text is read from
            // its own children only: no description or label there (an older limit, not a
            // join).
            if levels <= 252 {
                let (desc, _) = descriptions(
                    &format!("<table aria-describedby=d>{TABLE}</table><div id=d>{inner}</div>"),
                    levels,
                );
                assert_eq!(desc, vec![format!("Some(\"{want}\")")], "{levels}: {inner}");
                let label = nav_label(&format!(
                    "<body>{pre}<nav aria-labelledby=l><a href=x>a</a></nav><div id=l>{inner}</div>"
                ));
                assert_eq!(label.as_deref(), Some(want), "{levels}: {inner}");
            }
            if inner.contains("template") {
                // An object cannot host a shadow root.
                continue;
            }
            let w = walked(&format!(
                "<body>{pre}<object data=x.png type=image/png>{inner}</object><p>AFTER</p>"
            ));
            let d = dump(&w);
            assert!(d.contains(&format!("\"{want}\"")), "{levels}: {inner}: {d}");
        }
    }
}

/// Re-review 3 M2: a description target too long for the budget left is not read to its end:
/// nested targets each naming all the text below them cost work near the page's size, not the
/// sum of their sizes.
#[test]
fn a_description_too_long_for_the_budget_stops_its_read() {
    if work_steps().is_none() {
        return;
    }
    let page = |described: bool| {
        let k = 200;
        let mut s = String::new();
        for i in 0..k {
            if described {
                s.push_str(&format!("<table aria-describedby=d{i}>{TABLE}</table>"));
            } else {
                s.push_str(&format!("<table>{TABLE}</table>"));
            }
        }
        for i in 0..k {
            s.push_str(&format!("<div id=d{i}>"));
            for _ in 0..20 {
                s.push_str("<b>word</b> ");
            }
        }
        s
    };
    let plain = steps(&page(false));
    let with = steps(&page(true));
    assert!(
        with < plain * 2,
        "without descriptions {plain}, with {with}"
    );
}
