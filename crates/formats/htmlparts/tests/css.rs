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
        "[a=b c]",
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

/// Work steps and wall time of one scan; the steps are `None` in a release build.
fn measure(css: &str) -> (Option<u64>, std::time::Duration) {
    let before = work_steps();
    let t = std::time::Instant::now();
    let _ = scan(css);
    let took = t.elapsed();
    (before.zip(work_steps()).map(|(a, b)| b - a), took)
}

#[test]
fn escapes_cost_linear_time_not_the_rest_of_the_sheet() {
    // One escape of a character that is not a hex digit, many times: reading each must not
    // look at the rest of the sheet. The work counter did not see that once, so time counts too.
    type Shape = (&'static str, Box<dyn Fn(usize) -> String>);
    let shapes: [Shape; 4] = [
        (
            "selector",
            Box::new(|n| format!(".a{}{{display:none}}", "\\z".repeat(n / 2))),
        ),
        (
            "declaration name",
            Box::new(|n| format!("a{{{}:none}}", "\\z".repeat(n / 2))),
        ),
        (
            "attribute",
            Box::new(|n| format!("[a{}]{{display:none}}", "\\z".repeat(n / 2))),
        ),
        (
            "two-byte character",
            Box::new(|n| format!(".a{}{{display:none}}", "\\\u{e9}".repeat(n / 3))),
        ),
    ];
    for (name, make) in shapes {
        let (small, big) = (make(128 << 10), make(512 << 10));
        let (ws, ts) = measure(&small);
        let (wb, tb) = measure(&big);
        if let (Some(ws), Some(wb)) = (ws, wb) {
            assert!(
                wb < 8 * big.len() as u64,
                "{name}: {wb} steps for {} bytes",
                big.len()
            );
            assert!(wb <= 5 * ws.max(1), "{name}: {ws} then {wb}");
        }
        // The quadratic version took seconds here; a linear scan takes milliseconds.
        assert!(
            tb < std::time::Duration::from_millis(1500),
            "{name}: {tb:?} (small {ts:?})"
        );
    }
}

#[test]
fn attribute_rules_are_indexed_by_their_value() {
    let css: String = (0..40_000)
        .map(|i| format!("div[data-x=\"{i}\"]{{display:none}}"))
        .collect();
    let (s, f) = scan(&css);
    assert_eq!((s.len(), f.unmatched_hiding), (40_000, 0));
    let mut checks = 0;
    assert!(s.hides_counted("div", &[("data-x", "31337")], &mut checks));
    assert!(checks < 20, "{checks}");
    for value in ["nope", "40000", ""] {
        let mut checks = 0;
        assert!(!s.hides_counted("div", &[("data-x", value), ("class", "a b")], &mut checks));
        assert!(checks < 30, "value {value:?}: {checks} checks");
    }
    // The same for `~=` and `|=`, and for a class next to a value.
    let css: String = (0..40_000)
        .map(|i| format!("a[rel~=\"w{i}\"]{{display:none}}b[lang|=\"l{i}-x\"]{{display:none}}"))
        .collect();
    let (s, _) = scan(&css);
    let mut checks = 0;
    assert!(s.hides_counted("a", &[("rel", "nofollow w123 other")], &mut checks));
    assert!(s.hides_counted("b", &[("lang", "l77-x-y")], &mut checks));
    let mut checks = 0;
    assert!(!s.hides_counted("a", &[("rel", "nofollow noopener")], &mut checks));
    assert!(!s.hides_counted("b", &[("lang", "q-x")], &mut checks));
    assert!(checks < 40, "{checks}");
    // The substring operators keep the name key: they are matched correctly, the bucket is the name.
    let (s, f) = scan(
        "[href^=\"http:\"]{display:none} [src$=\".gif\"]{display:none} [alt*=ad]{display:none}",
    );
    assert_eq!(f.unmatched_hiding, 0);
    assert!(s.hides("a", &[("href", "http://x")]) && !s.hides("a", &[("href", "https://x")]));
    assert!(s.hides("img", &[("src", "a.gif")]) && !s.hides("img", &[("src", "a.gifs")]));
    assert!(s.hides("img", &[("alt", "a bad ad")]) && !s.hides("img", &[("alt", "a")]));
    // Operators on their own terms.
    let (s, _) = scan("[a~=x]{display:none}[b|=en]{display:none}");
    assert!(s.hides("p", &[("a", "y x z")]) && !s.hides("p", &[("a", "xx")]));
    assert!(s.hides("p", &[("b", "en")]) && s.hides("p", &[("b", "en-US")]));
    assert!(!s.hides("p", &[("b", "english")]) && !s.hides("p", &[("b", "e")]));
    // Empty values for the substring operators match nothing: not read.
    let (_, f) = scan("[a^=\"\"]{display:none} [a~=\"\"]{display:none} [a~=\"x y\"]{display:none}");
    assert_eq!(f.unmatched_hiding, 3);
}

#[test]
fn html_and_body_are_never_hidden() {
    let (s, f) = scan(
        ".loading{display:none} #root{visibility:hidden} [data-x]{display:none} .ok{display:none}",
    );
    assert_eq!(f.unmatched_hiding, 0);
    for tag in ["html", "HTML", "body"] {
        assert!(!s.hides(tag, &[("class", "loading")]), "{tag}");
        assert!(!s.hides(tag, &[("id", "root")]));
        assert!(!s.hides(tag, &[("data-x", "")]));
        // The caller can see that a rule matched the page root, to count it as unmatched.
        assert!(s.hides_page_root(tag, &[("class", "loading")]));
        assert!(!s.hides_page_root(tag, &[("class", "none")]));
    }
    assert!(s.hides("div", &[("class", "loading")]));
    assert!(!s.hides_page_root("div", &[("class", "loading")]));
}

#[test]
fn attribute_values_that_html_compares_without_case() {
    let (s, _) = scan("input[type=hidden]{display:none} a[href=\"X\"]{display:none}");
    assert!(s.hides("input", &[("type", "HIDDEN")]));
    assert!(s.hides("input", &[("type", "hidden")]));
    assert!(s.hides("a", &[("href", "X")]) && !s.hides("a", &[("href", "x")]));
    let mut checks = 0;
    assert!(s.hides_counted("input", &[("type", "Hidden")], &mut checks));
    let (s, _) = scan("[class=A]{display:none} [rel~=NoFollow]{display:none}");
    assert!(s.hides("p", &[("class", "A")]) && !s.hides("p", &[("class", "a")]));
    assert!(s.hides("a", &[("rel", "nofollow")]));
}

#[test]
fn a_backslash_before_crlf_is_one_line_break() {
    let hides_b = |css: &str| {
        let (s, _) = scan(css);
        hides(&s, "p", &[("class", "b")])
    };
    // The string continues over the escaped CR LF pair; the brace in it is not a brace.
    assert!(hides_b(
        ".a{content:\"x\\\r\n}\";display:none} .b{display:none}"
    ));
    assert!(hides_b(".a{background:url(x\\\r\n) } .b{display:none}"));
    let (s, _) = scan(".a{content:\"x\\\r\n}\";display:none}");
    assert!(hides(&s, "p", &[("class", "a")]));
    // A lone CR or LF after the backslash is one character as well.
    assert!(hides_b(".a{content:\"x\\\n}\"} .b{display:none}"));
}

#[test]
fn skipped_media_rules_are_counted() {
    let css = "@media print { .p { display:none } .q { color:red } @media all { .n { display:none } } } \
               @media (min-width: 600px) { .w { visibility:hidden } } .k { display:none }";
    let (s, f) = scan(css);
    assert_eq!(f.media_skipped, 3);
    assert_eq!(
        (s.len(), f.rules),
        (1, 1),
        "skipped rules are not rules read"
    );
    assert_eq!(f.unmatched_hiding, 0);
    assert!(f.imports.is_empty());
    // Inside a skipped block the depth cap still holds.
    let caps = Caps {
        max_css_depth: 1,
        ..Caps::default()
    };
    let (_, f) = style_sheet("@media print { @media print { .x{display:none} } }", &caps);
    assert!(f.cut.iter().any(|c| c.cap == "css_depth") || f.media_skipped == 0);
    let (_, f) = scan("@media print { @import \"x.css\"; }");
    assert!(f.imports.is_empty());
}

#[test]
fn lost_imports_are_counted_in_the_cut() {
    let many: String = (0..300).map(|i| format!("@import \"{i}.css\";")).collect();
    let (_, f) = scan(&many);
    let hit = f.cut.iter().find(|c| c.cap == "css_imports").unwrap();
    assert_eq!((f.imports.len(), hit.dropped, hit.max), (256, 44, 256));
}

#[test]
fn compounds_with_too_many_tests_are_cut_and_named() {
    let caps = Caps {
        max_css_parts: 3,
        ..Caps::default()
    };
    let (s, f) = style_sheet(".a.b.c{display:none}", &caps);
    assert_eq!(s.len(), 1);
    assert!(f.cut.is_empty() && f.unmatched_hiding == 0);
    let (s, f) = style_sheet(".a.b.c[x].d{display:none}", &caps);
    assert!(s.is_empty());
    assert_eq!(f.unmatched_hiding, 1);
    let hit = f.cut.iter().find(|c| c.cap == "css_parts").unwrap();
    assert_eq!((hit.value, hit.max), (4, 3));
    // Attribute tests count with the classes.
    let (_, f) = style_sheet(".a[x][y][z]{display:none}", &caps);
    assert!(f.cut.iter().any(|c| c.cap == "css_parts"));
    // The default keeps ordinary compounds and cuts a hundred thousand classes at once.
    let long = format!("{}{{display:none}}", ".c".repeat(100_000));
    let (s, f) = scan(&long);
    assert!(s.is_empty() && f.cut.iter().any(|c| c.cap == "css_parts"));
}

#[test]
fn bracket_depth_is_pinned_at_the_cap() {
    let caps = Caps {
        max_css_depth: 3,
        ..Caps::default()
    };
    let rule = |n: usize| {
        format!(
            ".a{{x:{}1{}}} .b{{display:none}}",
            "(".repeat(n),
            ")".repeat(n)
        )
    };
    let (s, f) = style_sheet(&rule(3), &caps);
    assert!(f.cut.is_empty(), "{:?}", f.cut);
    assert!(hides(&s, "p", &[("class", "b")]));
    let (s, f) = style_sheet(&rule(4), &caps);
    let hit = f
        .cut
        .iter()
        .find(|c| c.cap == "css_depth")
        .expect("one over the cap is named");
    assert_eq!((hit.value, hit.max), (4, 3));
    // Where it began: the fourth bracket.
    let text = rule(4);
    assert_eq!(hit.at, Some(text.find("((((").unwrap() as u64 + 3));
    assert!(
        hides(&s, "p", &[("class", "b")]),
        "the scan goes on past the cap"
    );
}

#[test]
fn a_string_ends_at_carriage_return_and_form_feed() {
    for end in ["\r", "\u{c}", "\n"] {
        let (s, _) = scan(&format!(".a{{content:\"x{end}}} .b{{display:none}}"));
        assert!(hides(&s, "p", &[("class", "b")]), "{end:?}");
    }
    // Escaped, the line break stays in the string.
    let (s, _) = scan(".a{content:\"x\\\u{c}\"} .b{display:none}");
    assert!(hides(&s, "p", &[("class", "b")]));
}

#[test]
fn an_unquoted_url_is_one_token() {
    // A quote, a semicolon and a brace inside a bare address are part of it.
    let (s, _) = scan(".a{background:url(x\"y;z}w) } .b{display:none}");
    assert!(hides(&s, "p", &[("class", "b")]));
    assert!(!hides(&s, "p", &[("class", "a")]));
    // A quoted address is a string: its parenthesis does not close the function.
    let (s, _) = scan(".a{background:url(\"a)b\");display:none} .b{color:red}");
    assert!(hides(&s, "p", &[("class", "a")]));
    // `url(` inside a longer name is not a function.
    let (s, _) = scan(".a{background:myurl(x\"y;z} .b{display:none}");
    assert!(!hides(&s, "p", &[("class", "b")]));
    // An escaped parenthesis does not end the bare address.
    let (s, _) = scan(".a{background:url(x\\)y) } .b{display:none}");
    assert!(hides(&s, "p", &[("class", "b")]));
}
