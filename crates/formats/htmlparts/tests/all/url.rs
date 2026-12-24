// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The resolver (RFC 3986 section 5.4 as a table, the WHATWG quirks) and the stored forms of
//! an address. The work-step assertions run in debug builds only (`work_steps` is `None` in a
//! release build); the gate runs in debug.

use htmlparts::{
    Base, fragment, host, resolve, resolve_checked_with, resolve_with, same_document, scheme,
    stored_href, without_userinfo, work_steps,
};

const BASE: &str = "http://a/b/c/d;p?q";

#[test]
fn rfc_3986_section_5_4_examples() {
    let table = [
        // 5.4.1 normal
        ("g:h", "g:h"),
        ("g", "http://a/b/c/g"),
        ("./g", "http://a/b/c/g"),
        ("g/", "http://a/b/c/g/"),
        ("/g", "http://a/g"),
        ("//g", "http://g"),
        ("?y", "http://a/b/c/d;p?y"),
        ("g?y", "http://a/b/c/g?y"),
        ("#s", "http://a/b/c/d;p?q#s"),
        ("g#s", "http://a/b/c/g#s"),
        ("g?y#s", "http://a/b/c/g?y#s"),
        (";x", "http://a/b/c/;x"),
        ("g;x", "http://a/b/c/g;x"),
        ("g;x?y#s", "http://a/b/c/g;x?y#s"),
        ("", "http://a/b/c/d;p?q"),
        (".", "http://a/b/c/"),
        ("./", "http://a/b/c/"),
        ("..", "http://a/b/"),
        ("../", "http://a/b/"),
        ("../g", "http://a/b/g"),
        ("../..", "http://a/"),
        ("../../", "http://a/"),
        ("../../g", "http://a/g"),
        // 5.4.2 abnormal
        ("../../../g", "http://a/g"),
        ("../../../../g", "http://a/g"),
        ("/./g", "http://a/g"),
        ("/../g", "http://a/g"),
        ("g.", "http://a/b/c/g."),
        (".g", "http://a/b/c/.g"),
        ("g..", "http://a/b/c/g.."),
        ("..g", "http://a/b/c/..g"),
        ("./../g", "http://a/b/g"),
        ("./g/.", "http://a/b/c/g/"),
        ("g/./h", "http://a/b/c/g/h"),
        ("g/../h", "http://a/b/c/h"),
        ("g;x=1/./y", "http://a/b/c/g;x=1/y"),
        ("g;x=1/../y", "http://a/b/c/y"),
        ("g?y/./x", "http://a/b/c/g?y/./x"),
        ("g?y/../x", "http://a/b/c/g?y/../x"),
        ("g#s/./x", "http://a/b/c/g#s/./x"),
        ("g#s/../x", "http://a/b/c/g#s/../x"),
        // RFC 3986 strict keeps `http:g`; a browser (WHATWG) reads a special scheme equal to
        // the base's, without `//`, as relative.
        ("http:g", "http://a/b/c/g"),
    ];
    for (r, want) in table {
        assert_eq!(resolve(Some(BASE), r), want, "reference {r:?}");
    }
}

#[test]
fn browser_quirks_apply() {
    let b = Some("https://Example.COM/dir/page.html?x=1");
    // Backslash is a slash in the path of a special scheme, and ends the authority.
    assert_eq!(resolve(b, "a\\b\\..\\c"), "https://example.com/dir/a/c");
    assert_eq!(
        resolve(b, "\\\\other.example\\p"),
        "https://other.example/p"
    );
    assert_eq!(resolve(None, "https://h\\a\\..\\b"), "https://h/b");
    assert_eq!(
        resolve(None, "file:///C:\\dir\\f.txt"),
        "file:///C:/dir/f.txt"
    );
    // Not in the query, the fragment or a non-special scheme.
    assert_eq!(
        resolve(b, "p?a\\b#c\\d"),
        "https://example.com/dir/p?a\\b#c\\d"
    );
    assert_eq!(resolve(None, "foo://h/a\\b"), "foo://h/a\\b");
    assert_eq!(resolve(Some("foo://h/x/y"), "a\\b"), "foo://h/x/a\\b");
    // Leading and trailing C0 and space go; tab and line breaks inside go.
    assert_eq!(
        resolve(b, "\u{1}\u{2} \t x/y \n\u{1f}"),
        "https://example.com/dir/x/y"
    );
    assert_eq!(resolve(None, "ht\ttp://h/\nx\r"), "http://h/x");
    assert_eq!(resolve(None, "  rel/path  "), "rel/path");
    // The host is lowercased, the rest is not touched.
    assert_eq!(
        resolve(None, "HTTP://User@EXAMPLE.com:80/Path?Q#F"),
        "HTTP://User@example.com:80/Path?Q#F"
    );
    assert_eq!(
        resolve(None, "http://h/%7e/%2E%2e/"),
        "http://h/%7e/%2E%2e/"
    );
    // A base without a scheme is no base; a relative reference stays relative.
    assert_eq!(resolve(Some("not a base"), "a/../b"), "a/../b");
    assert_eq!(resolve(None, "../x"), "../x");
}

#[test]
fn dangerous_references_resolve_as_strings_only() {
    assert_eq!(resolve(None, "file:///etc/passwd"), "file:///etc/passwd");
    assert_eq!(resolve(None, "\\\\server\\share"), "\\\\server\\share");
    assert_eq!(
        resolve(Some("https://h/a"), "javascript:alert(1)"),
        "javascript:alert(1)"
    );
    assert_eq!(
        resolve(Some("https://h/a"), "data:text/html,<b>x</b>"),
        "data:text/html,<b>x</b>"
    );
    // An opaque path is not tidied.
    assert_eq!(resolve(None, "javascript:a/../b"), "javascript:a/../b");
    assert_eq!(resolve(Some("mailto:a@b"), "c@d"), "mailto:c@d");

    // A 1 MiB href: linear work.
    let Some(before) = work_steps() else { return };
    let href = format!("a/{}", "x".repeat((1 << 20) - 2));
    let out = resolve(Some("https://h/p/q"), &href);
    assert_eq!(out.len(), href.len() + "https://h/p/".len());
    let steps = work_steps().unwrap() - before;
    assert!(
        steps < 4 * href.len() as u64,
        "{steps} steps for {} bytes",
        href.len()
    );
}

#[test]
fn dot_segments_cost_linear_work() {
    for unit in ["../", "/./", "./", "a/../", "/.//"] {
        let reference = format!("/x/{}z", unit.repeat(100_000));
        let Some(before) = work_steps() else { return };
        let out = resolve(Some("https://h/x/y/z"), &reference);
        let steps = work_steps().unwrap() - before;
        assert!(steps < 4 * reference.len() as u64, "{unit}: {steps} steps");
        assert!(out.starts_with("https://h/"), "{unit}");
        assert!(out.ends_with('z'), "{unit}");
    }
    // The result of a long run of `../` is the root.
    let reference = format!("{}g", "../".repeat(100_000));
    assert_eq!(resolve(Some(BASE), &reference), "http://a/g");
    assert_eq!(
        resolve(Some(BASE), &format!("{}/g", "/.".repeat(100_000))),
        "http://a/g"
    );
}

#[test]
fn parts_of_an_address() {
    assert_eq!(scheme("HTTPS://h/"), Some("https".into()));
    assert_eq!(scheme("rel/path"), None);
    assert_eq!(scheme("1http://h"), None);
    assert_eq!(scheme("a:b"), Some("a".into()));
    assert_eq!(
        host("http://U:P@Example.COM:8080/x"),
        Some("example.com".into())
    );
    assert_eq!(host("http://[::1]:80/x"), Some("[::1]".into()));
    assert_eq!(host("https:///x"), None);
    assert_eq!(host("mailto:a@b"), None);
    assert_eq!(host("rel"), None);
    assert_eq!(host("https://h\\x"), Some("h".into()));
    assert_eq!(host("foo://h\\x/y"), Some("h\\x".into()));
    assert_eq!(fragment("http://h/p#frag#x"), Some("frag#x"));
    assert_eq!(fragment("http://h/p"), None);
    assert_eq!(fragment("#"), Some(""));
}

#[test]
fn without_userinfo_removes_the_whole_user_and_password() {
    assert_eq!(without_userinfo("https://u:p@h/x"), "https://h/x");
    assert_eq!(
        without_userinfo("https://a@b@h:1/p@q?r@s"),
        "https://h:1/p@q?r@s"
    );
    assert_eq!(without_userinfo("ftp://anon@h"), "ftp://h");
    assert_eq!(without_userinfo("https://h/p@q"), "https://h/p@q");
    assert_eq!(without_userinfo("mailto:a@b"), "mailto:a@b");
    assert_eq!(without_userinfo("rel@x"), "rel@x");
    assert_eq!(without_userinfo("https://u:p@/x"), "https:///x");
    assert_eq!(
        without_userinfo("https://u\\@h/"),
        "https://u\\@h/",
        "a backslash ends the authority"
    );
    assert_eq!(without_userinfo("https://\u{e9}\u{e9}@h/"), "https://h/");
}

#[test]
fn stored_href_keeps_no_script_or_payload() {
    assert_eq!(stored_href("javascript:steal('TOKEN')"), "javascript:");
    assert_eq!(stored_href("  JaVaScRiPt:steal('TOKEN')"), "javascript:");
    assert_eq!(stored_href("java\tscript:steal('TOKEN')"), "javascript:");
    assert_eq!(
        stored_href("data:text/html;base64,PGI+VE9LRU48L2I+"),
        "data:text/html;12 bytes"
    );
    assert_eq!(
        stored_href("data:text/plain,a%20b%zz"),
        "data:text/plain;6 bytes"
    );
    assert_eq!(stored_href("data:,hello"), "data:text/plain;5 bytes");
    assert_eq!(
        stored_href("DATA:IMAGE/PNG;Base64,AAAA"),
        "data:image/png;3 bytes"
    );
    // A type that is not a type may carry payload: it is not kept.
    assert_eq!(stored_href("data:SECRET-TOKEN"), "data:");
    assert_eq!(
        stored_href("data:a b/c;x=SECRET,zz"),
        "data:text/plain;2 bytes"
    );
    let long = format!("data:text/{};base64,AAAA", "x".repeat(200));
    assert_eq!(stored_href(&long), "data:text/plain;3 bytes");
    assert_eq!(stored_href("https://u:p@h/x"), "https://h/x");
    assert_eq!(stored_href("  https://u:p@h/x\n"), "https://h/x");
    assert_eq!(stored_href("/rel/x?a=1#b"), "/rel/x?a=1#b");
    assert_eq!(
        stored_href("mailto:me@example.com"),
        "mailto:me@example.com"
    );
    // A big payload is linear.
    if let Some(before) = work_steps() {
        let big = format!("data:text/plain;base64,{}", "A".repeat(1 << 20));
        assert_eq!(
            stored_href(&big),
            format!("data:text/plain;{} bytes", (1 << 20) * 3 / 4)
        );
        assert!(work_steps().unwrap() - before < 4 * big.len() as u64);
    }
}

#[test]
fn same_document_uses_the_page_address() {
    let page = Some("https://h/dir/page.html?x=1");
    assert!(same_document("#top", page));
    assert!(same_document("#top", None));
    assert!(same_document("", page));
    assert!(same_document("https://h/dir/page.html?x=1#sec", page));
    assert!(same_document("https://h/dir/page.html?x=1", page));
    assert!(!same_document("https://h/dir/page.html?x=2#sec", page));
    assert!(!same_document("https://h/dir/other.html#sec", page));
    assert!(!same_document("https://h/dir/page.html", None));
    assert!(!same_document("page.html#x", page));
    // The page's own address is the resolved base, never the saved-from address.
    let saved_from = Some("https://orig.example/page.html");
    assert!(!same_document("https://h/dir/page.html#x", saved_from));
}

#[test]
fn never_panics_on_odd_text() {
    let pieces = [
        "a",
        ":",
        "/",
        "//",
        "\\",
        "?",
        "#",
        "@",
        "..",
        ".",
        "%",
        "\u{e9}",
        "\u{1f600}",
        " ",
        "\t",
        "http",
        "javascript",
        "data",
        ",",
        ";",
        "[",
        "]",
    ];
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m as u64) as usize
    };
    for _ in 0..20_000 {
        let mut mk = || {
            (0..next(10))
                .map(|_| pieces[next(pieces.len())])
                .collect::<String>()
        };
        let (a, b) = (mk(), mk());
        let _ = resolve(Some(&a), &b);
        let _ = resolve(None, &b);
        let _ = (
            scheme(&a),
            host(&a),
            fragment(&a),
            without_userinfo(&a),
            stored_href(&a),
        );
        let _ = same_document(&a, Some(&b));
    }
}

#[test]
fn data_payload_is_percent_decoded_before_counting_base64() {
    // `%2B%2B` is `++`: two base64 characters, one byte. Undecoded it would count as four.
    assert_eq!(
        stored_href("data:;base64,%2B%2B"),
        "data:text/plain;1 bytes"
    );
    assert_eq!(
        stored_href("data:;base64,%2B%2B%2B%2B"),
        "data:text/plain;3 bytes"
    );
    assert_eq!(
        stored_href("data:;base64,AA%0AAA"),
        "data:text/plain;3 bytes"
    );
    // A payload that is not base64 keeps the type and gives no size.
    assert_eq!(
        stored_href("data:;base64,%zz%2"),
        "data:text/plain;malformed"
    );
}

#[test]
fn script_schemes_are_stored_without_their_text() {
    assert_eq!(stored_href("vbscript:msgbox(\"TOKEN\")"), "vbscript:");
    assert_eq!(stored_href(" VBScript:x"), "vbscript:");
    assert_eq!(stored_href("live\tscript:x"), "livescript:");
    assert_eq!(stored_href("javascript:x"), "javascript:");
}

#[test]
fn a_prepared_base_is_the_address_in_page_links_resolve_to() {
    for raw in [
        BASE,
        "https:h/d/p",
        "https:u:pw@h/d/p",
        "HTTPS://E.org/a/./b/../p?q#f",
        "http:\\\\h\\a\\p",
        "foo://u:pw@h/x/y",
        "mailto:a@b",
        "file:///d/p",
        " https://h/p\t ",
    ] {
        let b = Base::new(raw).expect(raw);
        assert_eq!(
            resolve_with(Some(&b), "#x"),
            format!("{}#x", b.as_str()),
            "{raw}"
        );
        for r in ["y", "../z?q", "//o/p", "https:/w", "?k", ""] {
            assert_eq!(
                resolve_with(Some(&b), r),
                resolve(Some(raw), r),
                "{raw} {r}"
            );
        }
    }
    assert_eq!(
        Base::new("https:u:pw@h/d/p").unwrap().as_str(),
        "https://h/d/p"
    );
    assert_eq!(
        Base::new("HTTPS://E.org/a/./b/../p?q#f").unwrap().as_str(),
        "HTTPS://e.org/a/p?q"
    );
    assert!(Base::new("not a base").is_none());
    assert!(Base::new("/rel").is_none());
}

#[test]
fn resolving_against_a_prepared_base_costs_the_reference() {
    let b = Base::new(&format!("https://h/{}", "a".repeat(100_000))).unwrap();
    for r in ["//o/x", "https://o/x", "https:/u:pw@o/x", "mailto:m@o"] {
        let before = work_steps();
        for _ in 0..100 {
            let _ = resolve_checked_with(Some(&b), r);
        }
        if let (Some(a), Some(z)) = (before, work_steps()) {
            // One pass over the base per reference would be 10 million steps.
            assert!(z - a < 100 * 200, "{r}: {}", z - a);
        }
    }
}

#[test]
fn an_authority_of_dots_is_an_invalid_host() {
    use htmlparts::{Unusable, resolve_checked, stored_written_href};
    // A special scheme without `//` on no base, or a base of another scheme, reads its
    // authority after the slashes, before any dot segment goes: the host is `.` or `..`,
    // which no address can name, and `u:PW@k` is path text.
    let forms = [
        "https:/./u:PW@k/x",
        "https:/../u:PW@k/x",
        "http:\\.\\u:PW@k\\x",
        "https:///./u:PW@k/x",
        "https://../u:PW@k/x",
        "https:/%2e/u:PW@k/x",
        "https:/%2E%2e/u:PW@k/x",
        "https:/.%2e/u:PW@k/x",
    ];
    for base in [None, Some("ftp://e.org/d/p"), Some("foo://e.org/d/p")] {
        for f in forms {
            assert_eq!(
                resolve_checked(base, f),
                Err(Unusable::BadHost),
                "{base:?} {f:?}"
            );
        }
    }
    // A scheme-relative form on a special base reads its authority the same way.
    for f in ["//./u:PW@k/x", "\\\\..\\u:PW@k\\x", "///./u:PW@k/x"] {
        assert_eq!(
            resolve_checked(Some("https://e.org/d/p"), f),
            Err(Unusable::BadHost),
            "{f:?}"
        );
    }
    // On a base of the same scheme the form is a path with login text, as before.
    assert_eq!(
        resolve_checked(Some("https://e.org/d/p"), "https:/./u:PW@k/x"),
        Err(Unusable::LoginInPath)
    );
    // The authority comes before the dot segments: `a` is the host, `u:PW@k` path text.
    assert_eq!(
        resolve_checked(None, "https:/a/../u:PW@k/x").as_deref(),
        Ok("https://a/u:PW@k/x")
    );
    assert_eq!(
        host(&resolve(None, "https:/a/../u:PW@k/x")).as_deref(),
        Some("a")
    );
    assert_eq!(
        stored_written_href(None, "https:/a/../u:PW@k/x"),
        "https:/a/../u:PW@k/x"
    );
    // `file` reads its host its own way: its forms stay as before.
    assert_eq!(resolve(Some("file:///d/p"), "///h/x"), "file:///h/x");
    assert_eq!(resolve(None, "file:/./x"), "file:/x");
    // Dots inside a host name are not a dot host.
    assert_eq!(
        resolve_checked(None, "https:/a.b/./x").as_deref(),
        Ok("https://a.b/x")
    );
}
