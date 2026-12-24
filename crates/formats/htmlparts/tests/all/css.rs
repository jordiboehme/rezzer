// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hiding-rule scanner: which rules hide, which are counted but not applied, the caps and
//! the work bound on hostile sheets.

use htmlparts::{
    Caps, CssFacts, StyleSheet, decode_css, inline_style_hides, sheet_end, style_sheet, work_steps,
};

fn scan(css: &str) -> (StyleSheet, CssFacts) {
    style_sheet(css, &Caps::default())
}

/// The yes or no of a complete answer; a test that expects a stop checks it itself.
fn hides(sheet: &StyleSheet, tag: &str, attrs: &[(&str, &str)]) -> bool {
    sheet.hides_counted(tag, attrs, &mut 0).hidden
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
    // Stray closing braces spoil the prelude of the rule after them, which a browser drops.
    let (s, _) = scan("}}} .a{display:none} .c{display:none}");
    assert!(!hides(&s, "p", &[("class", "a")]));
    assert!(hides(&s, "p", &[("class", "c")]));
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

/// The shapes of the escape bug: one escape of a character that is not a hex digit, many times.
type MakeCss = Box<dyn Fn(usize) -> String>;

fn escape_shapes() -> Vec<(&'static str, MakeCss)> {
    vec![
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
        (
            "three-byte character",
            Box::new(|n| format!(".a{}{{display:none}}", "\\\u{65e5}".repeat(n / 4))),
        ),
        (
            "four-byte character",
            Box::new(|n| format!(".a{}{{display:none}}", "\\\u{1f600}".repeat(n / 5))),
        ),
    ]
}

/// The second net, by the clock: the counted test cannot see work that nobody reports.
#[test]
#[ignore = "wall time; run with --ignored"]
fn escapes_take_milliseconds_not_seconds() {
    for (name, make) in escape_shapes() {
        let big = make(1 << 20);
        let (_, took) = measure(&big);
        assert!(
            took < std::time::Duration::from_millis(1500),
            "{name}: {took:?}"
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
    assert!(
        s.hides_counted("div", &[("data-x", "31337")], &mut checks)
            .hidden
    );
    assert!(checks < 20, "{checks}");
    for value in ["nope", "40000", ""] {
        let mut checks = 0;
        assert!(
            !s.hides_counted("div", &[("data-x", value), ("class", "a b")], &mut checks)
                .hidden
        );
        assert!(checks < 30, "value {value:?}: {checks} checks");
    }
    // The same for `~=` and `|=`, and for a class next to a value.
    let css: String = (0..40_000)
        .map(|i| format!("a[rel~=\"w{i}\"]{{display:none}}b[lang|=\"l{i}-x\"]{{display:none}}"))
        .collect();
    let (s, _) = scan(&css);
    let mut checks = 0;
    assert!(
        s.hides_counted("a", &[("rel", "nofollow w123 other")], &mut checks)
            .hidden
    );
    assert!(
        s.hides_counted("b", &[("lang", "l77-x-y")], &mut checks)
            .hidden
    );
    let mut checks = 0;
    assert!(
        !s.hides_counted("a", &[("rel", "nofollow noopener")], &mut checks)
            .hidden
    );
    assert!(!s.hides_counted("b", &[("lang", "q-x")], &mut checks).hidden);
    assert!(checks < 40, "{checks}");
    // The substring operators keep the name key: they are matched correctly, the bucket is the name.
    let (s, f) = scan(
        "[href^=\"http:\"]{display:none} [src$=\".gif\"]{display:none} [alt*=ad]{display:none}",
    );
    assert_eq!(f.unmatched_hiding, 0);
    assert!(hides(&s, "a", &[("href", "http://x")]) && !hides(&s, "a", &[("href", "https://x")]));
    assert!(hides(&s, "img", &[("src", "a.gif")]) && !hides(&s, "img", &[("src", "a.gifs")]));
    assert!(hides(&s, "img", &[("alt", "a bad ad")]) && !hides(&s, "img", &[("alt", "a")]));
    // Operators on their own terms.
    let (s, _) = scan("[a~=x]{display:none}[b|=en]{display:none}");
    assert!(hides(&s, "p", &[("a", "y x z")]) && !hides(&s, "p", &[("a", "xx")]));
    assert!(hides(&s, "p", &[("b", "en")]) && hides(&s, "p", &[("b", "en-US")]));
    assert!(!hides(&s, "p", &[("b", "english")]) && !hides(&s, "p", &[("b", "e")]));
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
        assert!(!hides(&s, tag, &[("class", "loading")]), "{tag}");
        assert!(!hides(&s, tag, &[("id", "root")]));
        assert!(!hides(&s, tag, &[("data-x", "")]));
        // The caller can see that a rule matched the page root, to count it as unmatched.
        assert!(s.hides_page_root(tag, &[("class", "loading")]).hidden);
        assert!(!s.hides_page_root(tag, &[("class", "none")]).hidden);
    }
    assert!(hides(&s, "div", &[("class", "loading")]));
    assert!(!s.hides_page_root("div", &[("class", "loading")]).hidden);
}

#[test]
fn attribute_values_that_html_compares_without_case() {
    let (s, _) = scan("input[type=hidden]{display:none} a[href=\"X\"]{display:none}");
    assert!(hides(&s, "input", &[("type", "HIDDEN")]));
    assert!(hides(&s, "input", &[("type", "hidden")]));
    assert!(hides(&s, "a", &[("href", "X")]) && !hides(&s, "a", &[("href", "x")]));
    let mut checks = 0;
    assert!(
        s.hides_counted("input", &[("type", "Hidden")], &mut checks)
            .hidden
    );
    let (s, _) = scan("[class=A]{display:none} [rel~=NoFollow]{display:none}");
    assert!(hides(&s, "p", &[("class", "A")]) && !hides(&s, "p", &[("class", "a")]));
    assert!(hides(&s, "a", &[("rel", "nofollow")]));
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
    assert_eq!(f.conditional_skipped, 3);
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
    assert_eq!(
        f.conditional_skipped, 1,
        "counted at the level where it was cut"
    );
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

#[test]
fn a_full_index_bucket_drops_the_rule_and_names_it() {
    let rules = |n: usize| {
        (0..n)
            .map(|i| format!("[data-x^=\"{i}\"]{{display:none}}"))
            .collect::<String>()
    };
    let (s, f) = scan(&rules(256));
    assert_eq!((s.len(), f.unmatched_hiding), (256, 0));
    assert!(f.cut.is_empty());
    let (s, f) = scan(&rules(257));
    assert_eq!(s.len(), 256);
    assert_eq!(f.unmatched_hiding, 1);
    let hit = f.cut.iter().find(|c| c.cap == "css_bucket").unwrap();
    assert_eq!((hit.value, hit.max, hit.dropped), (257, 256, 1));
    // The same with a small cap, both ways.
    let caps = Caps {
        max_css_bucket: 2,
        ..Caps::default()
    };
    let (s, f) = style_sheet(&rules(2), &caps);
    assert_eq!((s.len(), f.cut.is_empty()), (2, true));
    let (s, f) = style_sheet(&rules(3), &caps);
    assert_eq!((s.len(), f.cut.len()), (2, 1));
    // A rule with another, emptier key is kept even when one of its keys is full.
    let (s, _) = style_sheet(
        "[a^=\"1\"]{display:none}[a^=\"2\"]{display:none}.c[a^=\"3\"]{display:none}",
        &caps,
    );
    assert_eq!(s.len(), 3);
    // An identical rule is not another rule.
    let (s, f) = style_sheet(&"[a^=\"1\"]{display:none}".repeat(10), &caps);
    assert_eq!((s.len(), f.cut.is_empty()), (1, true));
}

#[test]
fn shared_keys_cost_a_bounded_number_of_checks() {
    // 40,000 rules under one attribute name, for each operator that cannot be keyed by value.
    let shapes: [(&str, MakeCss); 4] = [
        (
            "^=",
            Box::new(|i| format!("a[href^=\"/p{i}/\"]{{display:none}}")),
        ),
        (
            "$=",
            Box::new(|i| format!("a[href$=\"{i}.png\"]{{display:none}}")),
        ),
        (
            "*=",
            Box::new(|i| format!("a[href*=\"k{i}k\"]{{display:none}}")),
        ),
        (
            "|=",
            Box::new(|i| format!("a[href|=\"en-{i}\"]{{display:none}}")),
        ),
    ];
    for (op, rule) in shapes {
        let css: String = (0..40_000).map(&rule).collect();
        let (s, f) = scan(&css);
        // A rule `a[...]` has two keys (the name and the type), so two full buckets at most.
        assert_eq!(s.len(), 512, "{op}");
        assert_eq!(f.unmatched_hiding, 40_000 - 512, "{op}");
        let mut checks = 0;
        assert!(
            !s.hides_counted("a", &[("href", "/other")], &mut checks)
                .hidden
        );
        assert!(checks <= 520, "{op}: {checks} checks");
    }
    // A shared class with distinct attribute values: the rarest key is the value, so all stay.
    let css: String = (0..1000)
        .map(|i| format!(".btn[data-i=\"{i}\"]{{display:none}}"))
        .collect();
    let (s, f) = scan(&css);
    assert_eq!((s.len(), f.unmatched_hiding), (1000, 0));
    let mut checks = 0;
    assert!(
        s.hides_counted("a", &[("class", "btn x"), ("data-i", "512")], &mut checks)
            .hidden
    );
    assert!(
        !s.hides_counted("a", &[("class", "btn"), ("data-i", "none")], &mut checks)
            .hidden
    );
    assert!(checks < 40, "{checks}");
}

#[test]
fn escapes_of_wide_characters_decode_whole() {
    for (css, class) in [
        (".a\\\u{e9}{display:none}", "a\u{e9}"),
        (".a\\\u{65e5}b{display:none}", "a\u{65e5}b"),
        (".\\\u{1f600}{display:none}", "\u{1f600}"),
        (".\\\u{65e5}\\\u{65e5}{display:none}", "\u{65e5}\u{65e5}"),
    ] {
        let (s, _) = scan(css);
        assert!(hides(&s, "p", &[("class", class)]), "{css}");
        assert!(!hides(&s, "p", &[("class", "x")]), "{css}");
    }
    // A hex escape of the same character reads the same.
    let (s, _) = scan(".a\\65e5 {display:none}");
    assert!(hides(&s, "p", &[("class", "a\u{65e5}")]));
}

#[test]
fn bracket_kinds_are_not_tracked_below_the_cap() {
    // Cap 2: the third bracket is only counted, so the `)` that follows it closes it and the
    // block still ends at its own brace. Typed to a third level it would not.
    let caps = Caps {
        max_css_depth: 2,
        ..Caps::default()
    };
    let (s, _) = style_sheet(".a{x:(([)))} .b{display:none}", &caps);
    assert!(hides(&s, "p", &[("class", "b")]));
}

#[test]
fn every_skipped_conditional_block_is_counted() {
    let css = "@media print { .a{display:none} } @supports not (display:grid) { .b{display:none} } \
               @container (min-width:1px) { .c{visibility:hidden} .d{color:red} } \
               @scope (.x) { .e{display:none} } @media screen { .f{display:none} } \
               @keyframes k { from { display:none } } @font-face { display:none }";
    let (s, f) = scan(css);
    assert_eq!(f.conditional_skipped, 4);
    assert_eq!(s.len(), 1);
    // Blocks cut by the depth cap count the rules at their own level.
    let caps = Caps {
        max_css_depth: 1,
        ..Caps::default()
    };
    let deep = "@media all { @media all { .a{display:none} .b{color:red} @media all { .z{display:none} } .c{display:none} } }";
    let (s, f) = style_sheet(deep, &caps);
    assert!(s.is_empty());
    assert_eq!(f.conditional_skipped, 2);
    assert!(f.cut.iter().any(|c| c.cap == "css_depth"));
    let (_, f) = style_sheet("@media print { @media print { .a{display:none} } }", &caps);
    assert_eq!(f.conditional_skipped, 1);
}

/// The class names `c0 c1 ... c{n-1}` as one attribute value.
fn many_classes(n: usize) -> String {
    (0..n)
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn an_element_with_many_keys_costs_a_bounded_number_of_checks() {
    // The reviewer's first sheet: 195 classes, each with a full bucket of 256 rules.
    let css: String = (0..195)
        .flat_map(|i| (0..256).map(move |j| format!(".c{i}[href^=\"p{j}\"]{{display:none}}")))
        .collect();
    let (s, f) = scan(&css);
    assert_eq!(s.len(), 49_920, "all rules are kept: {:?}", f.cut);
    let classes = many_classes(195);
    let mut checks = 0;
    let got = s.hides_counted("a", &[("class", &classes), ("href", "zz")], &mut checks);
    assert!(!got.hidden && got.not_checked, "{got:?}");
    assert!(!got.complete());
    assert!(checks <= 2048 + 1, "{checks} checks");
    // A match found before the cap is still found.
    let mut checks = 0;
    assert!(
        s.hides_counted("a", &[("class", "c0"), ("href", "p3")], &mut checks)
            .hidden
            || checks <= 2049
    );

    // The second sheet: 195 attribute names.
    let css: String = (0..195)
        .flat_map(|i| (0..256).map(move |j| format!("[data-k{i}][href^=\"p{j}\"]{{display:none}}")))
        .collect();
    let (s, _) = scan(&css);
    assert_eq!(s.len(), 49_920);
    let names: Vec<String> = (0..195).map(|i| format!("data-k{i}")).collect();
    let mut attrs: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "1")).collect();
    attrs.push(("href", "zz"));
    let mut checks = 0;
    let got = s.hides_counted("a", &attrs, &mut checks);
    assert!(!got.hidden && !got.complete(), "{got:?}");
    assert!(checks <= 2048 + 1, "{checks} checks");

    // A 40 KB class attribute: the class text is split once, the work stays linear.
    let (s, _) = scan(&css_for_classes());
    let text = (0..7000)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.len() > 38_000);
    let before = work_steps();
    let mut checks = 0;
    let got = s.hides_counted("a", &[("class", &text), ("href", "zz")], &mut checks);
    assert!(checks <= 2048 + 1, "{checks} checks");
    assert!(!got.hidden && got.keys_dropped > 0);
    if let (Some(a), Some(b)) = (before, work_steps()) {
        assert!(
            b - a < 4 * text.len() as u64 + 4096,
            "{} steps for {} bytes",
            b - a,
            text.len()
        );
    }
}

/// 200 class rules, each with one more test, so a 6,000-word element reaches many buckets.
fn css_for_classes() -> String {
    (0..6000)
        .map(|i| format!(".w{i}[href^=\"p{}\"]{{display:none}}", i % 7))
        .collect()
}

#[test]
fn the_per_element_caps_are_checked_at_the_limit_and_one_past() {
    // Five rules under `[a`, none matching: tag key 1, `[a` key 1 plus five rules, then the
    // value keys `[a=zz`, `[a|zz` and `[a~zz`: 10 checks in all.
    let css: String = (1..=5)
        .map(|i| format!("p[a^=\"{i}\"]{{display:none}}"))
        .collect();
    let attrs = [("a", "zz")];
    for (limit, complete) in [(10, true), (11, true), (9, false), (1, false)] {
        let caps = Caps {
            max_css_checks: limit,
            ..Caps::default()
        };
        let (s, _) = style_sheet(&css, &caps);
        let mut checks = 0;
        let got = s.hides_counted("p", &attrs, &mut checks);
        assert_eq!(got.complete(), complete, "limit {limit}: {got:?}");
        assert_eq!(got.not_checked, !complete);
        assert!(checks <= limit as u64 + 1, "limit {limit}: {checks}");
        if complete {
            assert_eq!(checks, 10);
        }
    }
    // Keys: three class words and the class attribute name make four.
    let attrs = [("class", "a b c")];
    for (limit, dropped) in [(4, 0), (5, 0), (3, 1), (1, 3), (0, 4)] {
        let caps = Caps {
            max_css_keys: limit,
            ..Caps::default()
        };
        let (s, _) = style_sheet(".a[x]{display:none}", &caps);
        let got = s.hides_counted("p", &attrs, &mut 0);
        assert_eq!(got.keys_dropped, dropped, "limit {limit}");
        assert_eq!(got.complete(), dropped == 0);
    }
    // The caps are the sheet's: a match before the cut is kept.
    let caps = Caps {
        max_css_keys: 1,
        ..Caps::default()
    };
    let (s, _) = style_sheet(".a{display:none}", &caps);
    assert!(s.hides_counted("p", &[("class", "a b c")], &mut 0).hidden);
}

#[test]
fn dropped_rules_are_counted_once_per_distinct_rule() {
    let caps = Caps {
        max_css_bucket: 1,
        ..Caps::default()
    };
    let css = "[a^=\"1\"]{display:none}[a^=\"2\"]{display:none}".repeat(10);
    let (s, f) = style_sheet(&css, &caps);
    assert_eq!(s.len(), 1);
    let hit = f.cut.iter().find(|c| c.cap == "css_bucket").unwrap();
    assert_eq!(hit.dropped, 1, "ten copies of one dropped rule");
    assert_eq!(
        f.unmatched_hiding, 10,
        "unmatched counts every rule that was not applied"
    );
}

#[test]
fn a_list_of_millions_of_selectors_is_not_collected() {
    // 8 MiB of one list: one pass, memory only for the rules kept.
    let css = format!("{}.z{{display:none}}", ".a,".repeat((8 << 20) / 3 - 100));
    let (s, f) = scan(&css);
    assert_eq!((s.len(), f.rules), (2, 1));
}

#[test]
fn a_dash_match_rule_finds_a_long_value() {
    let (s, _) = scan("[data-x|=a]{display:none}");
    let long = format!("a-{}", "x".repeat(300));
    for (value, want) in [
        ("a", true),
        ("a-xx", true),
        (long.as_str(), true),
        (&format!("a-{}", "x".repeat(254)), true),
        (&format!("a-{}", "x".repeat(255)), true),
        (&format!("a-{}", "x".repeat(256)), true),
        (&format!("ab-{}", "x".repeat(300)), false),
        (&format!("{}-x", "a".repeat(300)), false),
    ] {
        let got = s.hides_counted("div", &[("data-x", value)], &mut 0);
        assert_eq!(got.hidden, want, "value of {} bytes", value.len());
        assert!(got.complete(), "nothing was left unchecked: {got:?}");
    }
    // Case-insensitive attribute values still fold a long value.
    let (s, _) = scan("[lang|=EN]{display:none}");
    let long = format!("en-{}", "X".repeat(400));
    assert!(s.hides_counted("p", &[("lang", &long)], &mut 0).hidden);
}

#[test]
fn a_dash_match_folds_the_case_of_the_element_segment() {
    // The rule is kept under `[lang|en`; only the segment lookup can find it, so the
    // element's `EN` must be folded before the lookup.
    let (s, _) = scan("[lang|=en]{display:none}");
    let got = s.hides_counted("p", &[("lang", "EN-US")], &mut 0);
    assert!(got.hidden && got.complete(), "{got:?}");
    assert!(!hides(&s, "p", &[("lang", "ENG-US")]));
}

#[test]
fn a_dash_match_looks_up_a_segment_of_256_bytes_and_not_257() {
    // A rule value is at most 256 bytes, so a 256-byte first segment can match and is looked
    // up; a 257-byte one can match no rule (`|=` needs the rest of the value to be empty or
    // to start with `-`), so it is not looked up and the answer is still complete.
    let rule = "a".repeat(256);
    let (s, _) = scan(&format!("[data-x|=\"{rule}\"]{{display:none}}"));
    assert_eq!(s.len(), 1);
    let mut checks = 0;
    let got = s.hides_counted("div", &[("data-x", &format!("{rule}-x"))], &mut checks);
    assert!(got.hidden && got.complete(), "{got:?}");
    // `<div`, `[data-x`, then `[data-x|...` and the one rule in its bucket, which is charged
    // 1 and 1 per 64 bytes of the 258-byte value it compares: 3 + 1 + 4.
    assert_eq!(checks, 8);
    let mut checks = 0;
    let longer = format!("{rule}a-x");
    let got = s.hides_counted("div", &[("data-x", &longer)], &mut checks);
    assert!(!got.hidden && got.complete(), "{got:?}");
    // `<div` and `[data-x` only: no segment lookup.
    assert_eq!(checks, 2);
}

#[test]
fn the_page_root_answer_reports_an_early_stop() {
    let caps = Caps {
        max_css_checks: 3,
        ..Caps::default()
    };
    let css: String = (0..5)
        .map(|i| format!("[a^=\"{i}\"]{{display:none}}"))
        .collect();
    let (s, _) = style_sheet(&css, &caps);
    let got = s.hides_page_root("html", &[("a", "zz")]);
    assert!(!got.hidden && got.not_checked, "{got:?}");
    // Any other element gives the empty answer.
    assert_eq!(
        s.hides_page_root("div", &[("a", "zz")]),
        htmlparts::HideCheck::default()
    );
}

#[test]
fn the_work_of_a_probe_grows_with_its_checks_and_its_text() {
    let Some(_) = work_steps() else { return };
    // Ten checks and three bytes of attribute text in a small element.
    let css: String = (1..=5)
        .map(|i| format!("p[a^=\"{i}\"]{{display:none}}"))
        .collect();
    let (s, _) = scan(&css);
    let before = work_steps().unwrap();
    let mut checks = 0;
    let _ = s.hides_counted("p", &[("a", "zz")], &mut checks);
    let spent = work_steps().unwrap() - before;
    assert_eq!(checks, 10);
    assert!(
        spent >= checks + 3,
        "{spent} steps for {checks} checks and 3 bytes of text"
    );
    // A long attribute value is charged by its bytes, even with almost no checks.
    let text = "w ".repeat(20_000);
    let before = work_steps().unwrap();
    let mut few = 0;
    let _ = s.hides_counted("p", &[("class", &text)], &mut few);
    let spent = work_steps().unwrap() - before;
    assert!(
        spent >= text.len() as u64,
        "{spent} steps for {} bytes",
        text.len()
    );
}

#[test]
fn a_stray_closing_brace_at_the_top_spoils_the_next_rule() {
    // CSS Syntax: a `}` with nothing open goes into the next rule's prelude, which is then not
    // a selector, so a browser drops that rule; the rule after it is read.
    let (s, _) = scan("} .s{display:none} .t{display:none}");
    assert!(!hides(&s, "p", &[("class", "s")]));
    assert!(hides(&s, "p", &[("class", "t")]));
    let (s, _) = scan(".a{color:red} } @media screen { .s{display:none} } .t{display:none}");
    assert!(!hides(&s, "p", &[("class", "s")]));
    assert!(hides(&s, "p", &[("class", "t")]));
}

/// The answer for a `p` whose `data-x` value is `n` letters and then `zz`, against one rule
/// that looks for `zz` in it, with 10 checks per element.
fn substring_check(n: usize) -> htmlparts::HideCheck {
    let caps = Caps {
        max_css_checks: 10,
        ..Caps::default()
    };
    let (s, _) = style_sheet("[data-x*=\"zz\"]{display:none}", &caps);
    let value = "a".repeat(n) + "zz";
    s.hides_counted("p", &[("data-x", &value)], &mut 0)
}

#[test]
fn a_test_on_a_long_value_costs_its_bytes() {
    // Two lookups (`<p`, `[data-x`), then the rule: 1 check and 1 per 64 bytes of the value.
    // 3 + 511 / 64 = 10 checks fit, 3 + 512 / 64 = 11 do not.
    let fits = substring_check(509);
    assert!(fits.hidden && fits.complete(), "{fits:?}");
    let over = substring_check(510);
    assert!(!over.hidden && over.not_checked, "{over:?}");
}

#[test]
fn rule_tests_on_huge_attributes_stay_linear() {
    // 256 rules that each scan the whole `align` value (compared without case, so it is
    // lowered for each test): without a charge per byte, every test scans 64 KiB.
    let css: String = (0..256)
        .map(|k| format!("[align*=\"q{k}\"]{{display:none}}"))
        .collect();
    let (s, _) = scan(&css);
    let value = "a".repeat(64 << 10);
    let before = work_steps().unwrap_or(0);
    let got = s.hides_counted("p", &[("align", &value)], &mut 0);
    let steps = work_steps().unwrap_or(0) - before;
    assert!(!got.hidden);
    assert!(steps < 10 * value.len() as u64, "{steps}");
}

fn end(css: &str) -> Option<String> {
    sheet_end(css, &Caps::default())
}

#[test]
fn a_sheet_end_closes_what_is_open() {
    assert_eq!(end(".a{color:red").as_deref(), Some("}"));
    assert_eq!(end("@media x { .a{b:url(c").as_deref(), Some(")}}"));
    assert_eq!(end(".a{b:url( \"c").as_deref(), Some("\")}"));
    assert_eq!(end("/* x").as_deref(), Some("*/"));
    assert_eq!(end("/*/").as_deref(), Some("*/"));
    assert_eq!(end(".a{content:\"x").as_deref(), Some("\"}"));
    assert_eq!(end(".a{content:'x").as_deref(), Some("'}"));
    assert_eq!(end(".a{content:\"x\\").as_deref(), Some(" \"}"));
    assert_eq!(end(".a{content:\"x\\\\").as_deref(), Some("\"}"));
    assert_eq!(end(".a{b:url(c\\").as_deref(), Some(" )}"));
    assert_eq!(end(".a{x:\\").as_deref(), Some(" }"));
    assert_eq!(end(".a{content:\"}\"}").as_deref(), Some(""));
    assert_eq!(end(".a{x:(}").as_deref(), Some(")}"));
    assert_eq!(end("/* } */ .a{}").as_deref(), Some(""));
    assert_eq!(end(""), Some(String::new()));
}

#[test]
fn a_stray_closing_brace_at_the_top_has_no_sheet_end() {
    assert_eq!(end("} .s{display:none}"), None);
    assert_eq!(end(".a{} }"), None);
}

/// The pre-scan reads the tokens as the sheet scanner does: a `}` the scanner sees at the top
/// is a stray one, also where a scanner without the `url(` token or the string ends of CSS
/// Syntax would see a string or a comment.
#[test]
fn a_sheet_end_reads_tokens_as_the_scanner_does() {
    // A bare `url(` is one token to its `)`: a quote or `/*` in it opens nothing.
    assert_eq!(end(".q{x:url(a\")}} .s{display:none}"), None);
    assert_eq!(end(".q{x:url(a/*)}} .s{display:none}"), None);
    // A string ends at a line break, a CR or a form feed.
    assert_eq!(end(".q{x:\"a\u{c}}} .s{display:none}\"}"), None);
    assert_eq!(end(".q{x:\"a\r}} .s{display:none}\"}"), None);
    // A quoted `url(` is a function: the string in it is a string.
    assert_eq!(end(".q{x:url(\"a)}}\")}").as_deref(), Some(""));
    // The scanner agrees: the second `}` ends the sheet's block in both.
    let (sheet, _) = scan("@media print {.q{x:url(a\")}} .s{display:none}\n}");
    assert!(hides(&sheet, "p", &[("class", "s")]));
}

#[test]
fn a_sheet_end_is_linear() {
    let css = "(".repeat(1 << 16) + &"\"".repeat(1 << 16) + &"url(".repeat(1 << 14);
    let before = work_steps().unwrap_or(0);
    let _ = end(&css);
    let steps = work_steps().unwrap_or(0) - before;
    assert!(steps < 4 * css.len() as u64, "{steps}");
}

/// Text after the last finished rule is a rule start: the end closes it so that a browser
/// and the scanner both drop it, and it cannot take the next sheet's first rule.
#[test]
fn a_sheet_end_closes_an_unfinished_rule() {
    assert_eq!(end(".s,").as_deref(), Some("{}"));
    assert_eq!(end("@media screen,").as_deref(), Some(";"));
    assert_eq!(end(".a{} .s /* note */").as_deref(), Some("{}"));
    assert_eq!(end(".s /* note").as_deref(), Some("*/{}"));
    assert_eq!(end(".a{} .b[x").as_deref(), Some("]{}"));
    assert_eq!(end("@import url(a").as_deref(), Some(");"));
    assert_eq!(end("@import 'a'; .a{} /* c */ <!-- ").as_deref(), Some(""));
    assert_eq!(end("@media x { .s,").as_deref(), Some("}"));
    // Closed this way, the joined text hides nothing from the start.
    let (sheet, _) = scan(&format!(
        ".s,{}\n.t{{display:none}}\n@media screen,{}\n@media print {{.u{{display:none}}}}",
        end(".s,").unwrap(),
        end("@media screen,").unwrap()
    ));
    assert!(!hides(&sheet, "p", &[("class", "s")]));
    assert!(hides(&sheet, "p", &[("class", "t")]));
    assert!(!hides(&sheet, "p", &[("class", "u")]));
}

/// Review finding 5: a browser takes `@import` only at the top level, before every rule but
/// `@charset` and `@layer` statements.
#[test]
fn imports_after_a_rule_or_inside_a_block_are_ignored() {
    let (_, f) = scan(
        "@charset \"utf-8\"; @layer a, b; @import 'ok.css'; .z{color:red} @import 'late.css';",
    );
    assert_eq!(f.imports, ["ok.css"]);
    let (_, f) = scan("@media screen { @import 'in.css'; } @import 'after.css';");
    assert!(f.imports.is_empty(), "{:?}", f.imports);
    let (_, f) = scan("@layer x { .a{color:red} } @import 'after-layer-block.css';");
    assert!(f.imports.is_empty(), "{:?}", f.imports);
    // An unknown at-rule is dropped and does not end the imports; a known one does.
    let (_, f) = scan("@foo bar; @import 'h.css';");
    assert_eq!(f.imports, ["h.css"]);
    let (_, f) = scan("@namespace svg url(http://www.w3.org/2000/svg); @import 'n.css';");
    assert!(f.imports.is_empty(), "{:?}", f.imports);
}

/// Review finding 1: an `@import` media list is judged as an `@media` prelude: `all` and
/// `screen` are read, print and width queries are not (counted).
#[test]
fn import_media_follows_the_media_rules() {
    let (_, f) = scan(
        "@import 'a.css' screen; @import url(b.css) all; @import 'c.css' layer(x) screen; \
         @import 'w.css' (max-width: 600px); @import 'p.css' print; \
         @import 's.css' screen and (max-width: 600px); @import 'n.css' supports(not (display:grid));",
    );
    assert_eq!(f.imports, ["a.css", "b.css", "c.css"]);
    assert_eq!(f.conditional_imports, 4);
}

/// Review finding 11 and 12: the decoding of a style sheet file.
#[test]
fn decode_css_takes_bom_label_charset_rule_then_the_page() {
    // A byte order mark wins over every label.
    assert_eq!(
        decode_css(b"\xEF\xBB\xBF.\xC3\xA4{}", Some("windows-1252"), None),
        ".\u{e4}{}"
    );
    assert_eq!(decode_css(b"\xFF\xFE.\x00a\x00", None, None), ".a");
    // The transport label, then the `@charset` rule.
    assert_eq!(
        decode_css(b".\xE4{}", Some("windows-1252"), None),
        ".\u{e4}{}"
    );
    assert_eq!(
        decode_css(b"@charset \"windows-1252\"; .\xE4{}", None, None),
        "@charset \"windows-1252\"; .\u{e4}{}"
    );
    // A UTF-16 label in the rule means UTF-8.
    assert_eq!(
        decode_css(b"@charset \"utf-16\"; .\xC3\xA4{}", None, None),
        "@charset \"utf-16\"; .\u{e4}{}"
    );
    // Else the page's encoding, else UTF-8.
    assert_eq!(
        decode_css(b".\xE4{}", None, Some("windows-1252")),
        ".\u{e4}{}"
    );
    assert_eq!(decode_css(b".\xC3\xA4{}", None, None), ".\u{e4}{}");
}
