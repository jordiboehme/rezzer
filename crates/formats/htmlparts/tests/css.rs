// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hiding-rule scanner: which rules hide, which are counted but not applied, the caps and
//! the work bound on hostile sheets.

use htmlparts::{Caps, CssFacts, StyleSheet, inline_style_hides, style_sheet, work_steps};

fn scan(css: &str) -> (StyleSheet, CssFacts) {
    style_sheet(css, &Caps::default())
}

fn hides(sheet: &StyleSheet, tag: &str, attrs: &[(&str, &str)]) -> bool {
    sheet.hides(tag, attrs)
}

#[test]
fn style_rule_on_class_hides() {
    let (s, f) = scan(
        ".gone { display: none } #x{visibility:hidden} p.a[data-x=\"1\"]{visibility:collapse}",
    );
    assert_eq!(f.rules, 3);
    assert_eq!(f.unmatched_hiding, 0);
    assert!(hides(&s, "div", &[("class", "a gone b")]));
    assert!(!hides(&s, "div", &[("class", "gones")]));
    assert!(hides(&s, "span", &[("id", "x")]));
    assert!(!hides(&s, "span", &[("id", "y")]));
    assert!(hides(&s, "P", &[("class", "a"), ("data-x", "1")]));
    assert!(!hides(&s, "p", &[("class", "a"), ("data-x", "2")]));
    assert!(
        !hides(&s, "div", &[("class", "a"), ("data-x", "1")]),
        "the type must match"
    );
    // A rule that does not hide leaves the page alone.
    let (s, f) = scan(".a{display:block} .b{color:red} .c{visibility:visible}");
    assert!(s.is_empty());
    assert_eq!(f.rules, 3);
}

#[test]
fn selector_lists_and_attribute_and_type_selectors() {
    let (s, f) = scan("h1, .a , [hidden], [role=\"banner\"], img[alt] {display:none}");
    assert_eq!(f.unmatched_hiding, 0);
    assert_eq!(s.len(), 5);
    assert!(hides(&s, "h1", &[]));
    assert!(hides(&s, "div", &[("class", "a")]));
    assert!(hides(&s, "div", &[("HIDDEN", "")]));
    assert!(hides(&s, "div", &[("role", "banner")]));
    assert!(hides(&s, "img", &[("alt", "x")]));
    assert!(!hides(&s, "img", &[("src", "x")]));
    assert!(!hides(&s, "div", &[("role", "main")]));
    // Escapes in a class name are decoded.
    let (s, _) = scan(".cl\\61 ss, .a\\.b {display:none}");
    assert!(hides(&s, "p", &[("class", "class")]));
    assert!(hides(&s, "p", &[("class", "a.b")]));
}

#[test]
fn descendant_selector_rule_is_unmatched_and_counted() {
    for sel in [
        ".a .b",
        ".a > .b",
        ".a + .b",
        ".a ~ .b",
        "a:hover",
        "a::before",
        ".a:not(.b)",
        "*",
        "html",
        "body",
        "body.loading",
        "html .x",
        "[a^=x]",
        "[a=b i]",
        "&.x",
        "div,",
    ] {
        let (s, f) = scan(&format!("{sel} {{ display: none }}"));
        assert_eq!(f.unmatched_hiding, 1, "{sel}");
        assert!(
            !hides(&s, "div", &[("class", "a b")]) || sel == "div,",
            "{sel}"
        );
    }
    // The readable part of a list still applies; the rule is counted once.
    let (s, f) = scan(".ok, .a .b { display: none }");
    assert_eq!(f.unmatched_hiding, 1);
    assert!(hides(&s, "p", &[("class", "ok")]));
    // A rule that does not hide is never counted.
    let (_, f) = scan(".a .b { color: red }");
    assert_eq!(f.unmatched_hiding, 0);
}

#[test]
fn declarations_follow_the_block_order_and_important() {
    let hide = |block: &str| {
        let (s, _) = scan(&format!(".x {{ {block} }}"));
        hides(&s, "p", &[("class", "x")])
    };
    assert!(hide("display:none"));
    assert!(hide("DISPLAY : NONE ;"));
    assert!(hide("display: none !important"));
    assert!(hide("display:none!important"));
    assert!(hide("display: /* c */ none"));
    assert!(hide("color:red;visibility:hidden"));
    assert!(!hide("display:none; display:block"));
    assert!(hide("display:none !important; display:block"));
    assert!(!hide("display:none !important; display:block !important"));
    assert!(hide("display:none; display:somegarbage"));
    assert!(!hide("display:none none"));
    assert!(!hide("display:none\\9"));
    assert!(!hide("display"));
    assert!(!hide("display:"));
    assert!(!hide("color: display:none"));
    assert!(!hide("background: url(a;display:none)"));
    assert!(!hide("content: \"; display:none\""));
    assert!(hide("content: \"a;b\"; display:none"));
    // Positioned rules are counted, whether or not they hide.
    let (_, f) = scan(
        ".a{position:absolute} .b{position:fixed;display:none} .c{position:relative} .d{position:fixed;position:static}",
    );
    assert_eq!(f.positioned, 2);
}

#[test]
fn inline_style_reads_the_same_declarations() {
    assert!(inline_style_hides("display:none"));
    assert!(inline_style_hides("color: red; VISIBILITY: Hidden"));
    assert!(inline_style_hides("visibility:collapse !important"));
    assert!(!inline_style_hides("display:none; display:block"));
    assert!(!inline_style_hides("color:red"));
    assert!(!inline_style_hides(""));
    // An unterminated comment ends at the end of the text, so the value is complete.
    assert!(inline_style_hides("display:none /* unterminated"));
    assert!(!inline_style_hides("background:url(\"a;display:none\")"));
}

#[test]
fn print_media_rule_is_skipped() {
    let css = "@media print { .p { display:none } } @media screen { .s { display:none } } \
               @media all { .a { display:none } } @media only screen { .o { display:none } } \
               @media (min-width: 600px) { .w { display:none } } \
               @media screen and (max-width:10px) { .m { display:none } } \
               @media (prefers-color-scheme: dark) { .d { display:none } } \
               @media screen, print { .sp { display:none } } @media { .n { display:none } } \
               @media not print { .np { display:none } }";
    let (s, f) = scan(css);
    for (class, want) in [
        ("p", false),
        ("s", true),
        ("a", true),
        ("o", true),
        ("w", false),
        ("m", false),
        ("d", false),
        ("sp", true),
        ("n", true),
        ("np", false),
    ] {
        assert_eq!(hides(&s, "p", &[("class", class)]), want, "{class}");
    }
    assert_eq!(f.unmatched_hiding, 0, "skipped rules are not counted");
    // @supports and @layer are read; @supports not (...) and unknown at-rules are not.
    let (s, _) = scan(
        "@supports (display:grid) { .g{display:none} } @layer base { .l{display:none} } @supports not (display:grid) { .ng{display:none} } @font-face { font-family:x } @keyframes k { from { display:none } } @page { margin:0 }",
    );
    assert!(hides(&s, "p", &[("class", "g")]));
    assert!(hides(&s, "p", &[("class", "l")]));
    assert!(!hides(&s, "p", &[("class", "ng")]));
    assert_eq!(s.len(), 2);
    // A rule after a skipped block is still read.
    let (s, _) = scan("@media print { .p { display:none } } .after { display:none }");
    assert!(hides(&s, "p", &[("class", "after")]));
}

#[test]
fn imports_are_returned_not_fetched() {
    let css = "@charset \"utf-8\";\n@import url(a.css);\n@import url( \"b.css\" ) screen;\n@import 'c.css';\n\
               @import url(print.css) print;\n@import \"https://example.com/d.css\" layer(x);\n@import ;\n.x{display:none}";
    let (s, f) = scan(css);
    assert_eq!(
        f.imports,
        ["a.css", "b.css", "c.css", "https://example.com/d.css"]
    );
    assert!(hides(&s, "p", &[("class", "x")]));
    // Never resolved or changed: relative, escaped and odd targets come back as written.
    let (_, f) = scan("@import url(../a%20b.css?x=1#y);");
    assert_eq!(f.imports, ["../a%20b.css?x=1#y"]);
    // An import without `;` at the end of the text, and a very long target.
    let (_, f) = scan("@import \"z.css\"");
    assert_eq!(f.imports, ["z.css"]);
    let (_, f) = scan(&format!("@import url({});", "a".repeat(3000)));
    assert!(f.imports.is_empty());
    // Many imports are cut at a count.
    let many: String = (0..300).map(|i| format!("@import \"{i}.css\";")).collect();
    let (_, f) = scan(&many);
    assert_eq!(f.imports.len(), 256);
    assert!(f.cut.iter().any(|c| c.cap == "css_imports"));
}

#[test]
fn css_caps_cut_both_ways() {
    let rules = |n: usize| {
        (0..n)
            .map(|i| format!(".r{i}{{display:none}}"))
            .collect::<String>()
    };
    let caps = Caps {
        max_css_rules: 3,
        ..Caps::default()
    };
    let (s, f) = style_sheet(&rules(3), &caps);
    assert_eq!((s.len(), f.rules), (3, 3));
    assert!(f.cut.is_empty());
    let (s, f) = style_sheet(&rules(4), &caps);
    assert_eq!((s.len(), f.rules), (3, 3));
    let hit = f.cut.iter().find(|c| c.cap == "css_rules").unwrap();
    assert_eq!((hit.max, hit.at.is_some()), (3, true));
    assert!(hides(&s, "p", &[("class", "r2")]) && !hides(&s, "p", &[("class", "r3")]));
    // Selectors kept share the cap: one rule with a long list.
    let (s, f) = style_sheet(".a,.b,.c,.d{display:none}", &caps);
    assert_eq!(s.len(), 3);
    assert!(f.cut.iter().any(|c| c.cap == "css_rules"));

    // Bytes: 100 whole, 101 cut after the 100th byte.
    let pad = |n: usize| {
        format!(
            ".a{{display:none}}{}",
            " ".repeat(n - ".a{display:none}".len())
        )
    };
    let caps = Caps {
        max_css_bytes: 100,
        ..Caps::default()
    };
    let (s, f) = style_sheet(&pad(100), &caps);
    assert!(f.cut.is_empty() && hides(&s, "p", &[("class", "a")]));
    let text = format!("{}.b{{display:none}}", pad(100));
    let (s, f) = style_sheet(&text, &caps);
    let hit = f.cut.iter().find(|c| c.cap == "css_bytes").unwrap();
    assert_eq!(
        (hit.value, hit.max, hit.unread),
        (text.len() as u64, 100, text.len() as u64 - 100)
    );
    assert!(hides(&s, "p", &[("class", "a")]) && !hides(&s, "p", &[("class", "b")]));
    // The cut falls on a character boundary.
    let (_, f) = style_sheet(&format!("{}\u{e9}", " ".repeat(99)), &caps);
    assert!(f.cut.iter().any(|c| c.cap == "css_bytes"));
    // Depth: blocks nested to the cap are read, deeper ones are skipped and named.
    let caps = Caps {
        max_css_depth: 2,
        ..Caps::default()
    };
    let nest = |n: usize| {
        format!(
            "{}.x{{display:none}}{}",
            "@media all{".repeat(n),
            "}".repeat(n)
        )
    };
    let (s, f) = style_sheet(&nest(2), &caps);
    assert!(
        hides(&s, "p", &[("class", "x")]) && f.cut.is_empty(),
        "{:?}",
        f.cut
    );
    let (s, f) = style_sheet(&nest(3), &caps);
    assert!(s.is_empty());
    assert!(f.cut.iter().any(|c| c.cap == "css_depth"));
}

#[test]
fn hostile_text_ends_at_the_end_of_the_text() {
    // Unterminated comment, string, url, block, at-rule, escape: nothing panics, nothing hangs.
    for css in [
        "/* never closed .a{display:none}",
        ".a{display:none} /* x",
        ".a{content:\"abc",
        ".a{content:\"abc\n} .b{display:none}",
        ".a{background:url(abc",
        ".a{display:none",
        "@media screen{.a{display:none}",
        "@media",
        "@import",
        "@",
        ".a\\",
        ".a{\\",
        "}}}.a{display:none}",
        "{{{{",
        "))))]]]]",
        "<!-- .a{display:none} -->",
        "\u{e9}\u{1f600}{display:none}",
    ] {
        let _ = scan(css);
    }
    let (s, _) = scan(".a{content:\"abc\n} .b{display:none}");
    assert!(
        hides(&s, "p", &[("class", "b")]),
        "a bad string ends at its newline"
    );
    let (s, _) = scan("<!-- .a{display:none} -->");
    assert!(hides(&s, "p", &[("class", "a")]));
    let (s, _) = scan("}}} .a{display:none}");
    assert!(hides(&s, "p", &[("class", "a")]));
    let (s, _) = scan(".a{background:url(a;b}c) } .b{display:none}");
    assert!(hides(&s, "p", &[("class", "b")]));
    assert!(!hides(&s, "p", &[("class", "a")]));
    // Nested rules inside a rule are not read; the outer block ends at its own brace.
    let (s, _) = scan(".o{ .i{display:none} } .z{display:none}");
    assert!(hides(&s, "p", &[("class", "z")]));
    assert!(!hides(&s, "p", &[("class", "i")]));
}

/// Work steps of a scan, `None` in a release build.
fn steps(css: &str) -> Option<u64> {
    let before = work_steps()?;
    let _ = scan(css);
    Some(work_steps()? - before)
}

#[test]
fn work_is_linear_on_hostile_sheets() {
    if work_steps().is_none() {
        return;
    }
    type Shape = (&'static str, Box<dyn Fn(usize) -> String>);
    let shapes: [Shape; 8] = [
        ("deep braces", Box::new(|n| "{".repeat(n))),
        ("deep media", Box::new(|n| "@media all{".repeat(n / 11))),
        (
            "deep parens",
            Box::new(|n| format!(".a{{x:{}", "(".repeat(n))),
        ),
        (
            "unterminated comment",
            Box::new(|n| format!("/*{}", "a".repeat(n))),
        ),
        (
            "unterminated string",
            Box::new(|n| format!(".a{{content:\"{}", "a".repeat(n))),
        ),
        (
            "many selectors",
            Box::new(|n| format!("{}{{display:none}}", ".a,".repeat(n / 3))),
        ),
        (
            "distinct selectors",
            Box::new(|n| {
                format!(
                    "{}.z{{display:none}}",
                    (0..n / 8).map(|i| format!(".c{i},")).collect::<String>()
                )
            }),
        ),
        (
            "long escapes",
            Box::new(|n| format!(".a\\{}{{display:none}}", "0".repeat(n))),
        ),
    ];
    for (name, make) in shapes {
        let (small, big) = (make(1 << 18), make(1 << 20));
        let (a, b) = (steps(&small).unwrap(), steps(&big).unwrap());
        assert!(
            b < 8 * big.len() as u64,
            "{name}: {b} steps for {} bytes",
            big.len()
        );
        // Four times the bytes, at most about four times the work.
        assert!(b <= 5 * a.max(1), "{name}: {a} then {b}");
    }
    // Many hiding rules on the same key: matching one element costs its own bucket only.
    let css: String = (0..20_000)
        .map(|i| format!(".a.b{i}{{display:none}}"))
        .collect();
    let (s, _) = scan(&css);
    assert!(!hides(&s, "p", &[("class", "a")]));
    assert!(hides(&s, "p", &[("class", "a b19999")]));
}

#[test]
fn identical_selectors_are_kept_once() {
    let css = ".a{display:none}".repeat(1000);
    let (s, f) = scan(&css);
    assert_eq!((s.len(), f.rules), (1, 1000));
}

#[test]
fn never_panics_on_odd_text() {
    let pieces = [
        "@media",
        "@import",
        "@",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ";",
        ":",
        ",",
        ".",
        "#",
        "*",
        "\\",
        "/*",
        "*/",
        "\"",
        "'",
        "url(",
        "display",
        "none",
        "visibility",
        "hidden",
        "!important",
        " ",
        "\n",
        ".a",
        "\u{e9}",
        "\u{1f600}",
        "<!--",
        "-->",
        "=",
        "print",
        "screen",
        "and",
    ];
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m as u64) as usize
    };
    let caps = Caps {
        max_css_depth: 4,
        max_css_rules: 20,
        ..Caps::default()
    };
    for _ in 0..30_000 {
        let css: String = (0..next(40)).map(|_| pieces[next(pieces.len())]).collect();
        let _ = style_sheet(&css, &caps);
        let _ = inline_style_hides(&css);
    }
}
