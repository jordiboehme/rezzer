// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding the MHTML root and the parts a page refers to. Every message is built here.

use mimeparts::{Caps, Message, cid_matches, parse, work_steps};

/// A `multipart/related` with the given extra Content-Type parameters and parts, each
/// `(content type, Content-ID, Content-Location, body)`.
fn related(params: &str, parts: &[(&str, Option<&str>, Option<&str>, &str)]) -> Vec<u8> {
    let mut m = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related;{params} boundary=\"B\"\r\n\r\n"
    )
    .into_bytes();
    for (content_type, id, location, body) in parts {
        m.extend_from_slice(format!("--B\r\nContent-Type: {content_type}\r\n").as_bytes());
        if let Some(id) = id {
            m.extend_from_slice(format!("Content-ID: {id}\r\n").as_bytes());
        }
        if let Some(location) = location {
            m.extend_from_slice(format!("Content-Location: {location}\r\n").as_bytes());
        }
        m.extend_from_slice(format!("\r\n{body}\r\n").as_bytes());
    }
    m.extend_from_slice(b"--B--\r\n");
    m
}

fn read(bytes: &[u8]) -> Message {
    parse(bytes, &Caps::default()).expect("a MIME message")
}

#[test]
fn root_is_the_start_part_else_the_first_html_part() {
    let parts = [
        ("text/css", Some("<css@x>"), None, "p{}"),
        ("text/html", Some("<first@x>"), None, "<p>first</p>"),
        ("text/html", Some("<main@x>"), None, "<p>main</p>"),
    ];
    let first = read(&related("", &parts));
    assert_eq!(first.root_html().map(|p| p.id.as_str()), Some("2"));

    let start = read(&related(" start=\"<main@X>\";", &parts));
    assert_eq!(start.root_html().map(|p| p.id.as_str()), Some("3"));

    // A start that names no part falls back to the first HTML part.
    let missing = read(&related(" start=\"<gone@x>\";", &parts));
    assert_eq!(missing.root_html().map(|p| p.id.as_str()), Some("2"));

    // The type parameter names the root's type.
    let xhtml = [
        ("text/html", None, None, "<p>frame</p>"),
        ("application/xhtml+xml", None, None, "<p>page</p>"),
    ];
    let typed = read(&related(" type=\"application/xhtml+xml\";", &xhtml));
    assert_eq!(typed.root_html().map(|p| p.id.as_str()), Some("2"));

    let none = read(&related("", &[("image/png", None, None, "x")]));
    assert!(none.root_html().is_none());
}

#[test]
fn lookup_by_cid_and_by_location() {
    let message = read(&related(
        "",
        &[
            (
                "text/html",
                Some("<frame-1@mhtml.blink>"),
                Some("https://example.com/"),
                "<p>x</p>",
            ),
            (
                "image/png",
                Some("<a b@x>"),
                Some("https://example.com/a.png"),
                "png",
            ),
            (
                "image/png",
                None,
                Some("https://example.com/a.png"),
                "second",
            ),
        ],
    ));
    let id = |p: Option<&mimeparts::Part>| p.map(|p| p.id.clone());
    assert_eq!(
        id(message.by_content_id("frame-1@mhtml.blink")),
        Some("1".into())
    );
    assert_eq!(
        id(message.by_content_id("<frame-1@MHTML.blink>")),
        Some("1".into())
    );
    assert_eq!(id(message.by_content_id("Frame-1@mhtml.blink")), None);
    // The first part with a location wins.
    assert_eq!(
        id(message.by_location("https://example.com/a.png")),
        Some("2".into())
    );
    assert_eq!(id(message.by_location("https://example.com/A.png")), None);
    // lookup: a cid: address by its Content-ID, anything else by its resolved address.
    assert_eq!(
        id(message.lookup("cid:frame-1@mhtml.blink", "ignored")),
        Some("1".into())
    );
    assert_eq!(
        id(message.lookup("CID:a%20b@x", "ignored")),
        Some("2".into())
    );
    assert_eq!(
        id(message.lookup("a.png", "https://example.com/a.png")),
        Some("2".into())
    );
    assert_eq!(
        id(message.lookup("b.png", "https://example.com/b.png")),
        None
    );
}

#[test]
fn lookup_finds_cut_parts() {
    let m = related(
        "",
        &[
            ("text/html", None, Some("https://example.com/"), "<p>x</p>"),
            (
                "image/png",
                None,
                Some("https://example.com/big.png"),
                "0123456789AB",
            ),
        ],
    );
    let caps = Caps {
        max_part_bytes: 10,
        ..Caps::default()
    };
    let message = parse(&m, &caps).expect("parses");
    let big = message
        .lookup("big.png", "https://example.com/big.png")
        .expect("found");
    assert_eq!(big.bytes(), None);
}

#[test]
fn cid_case_rules() {
    // The scheme and the domain compare without case, the local part with it.
    assert!(cid_matches("cid:foo4*foo1@bar.net", "foo4*foo1@bar.net"));
    assert!(cid_matches("CID:foo4*foo1@BAR.net", "<foo4*foo1@bar.net>"));
    assert!(!cid_matches("cid:Foo4*foo1@bar.net", "foo4*foo1@bar.net"));
    // Percent sequences decode (RFC 2392 section 2), in either hex case.
    assert!(cid_matches("cid:foo4%25foo1@bar.net", "foo4%foo1@bar.net"));
    assert!(cid_matches("cid:a%2fb@x", "a/b@x"));
    // A malformed percent sequence never matches, not even the same text written out.
    assert!(!cid_matches("cid:a%zz@x", "a%zz@x"));
    assert!(!cid_matches("cid:a%2@x", "a%2@x"));
    assert!(!cid_matches("cid:a%", "a%"));
    // Not a cid: address, or an empty one.
    assert!(!cid_matches("mid:a@x", "a@x"));
    assert!(!cid_matches("a@x", "a@x"));
    assert!(!cid_matches("cid:", ""));
    // Without a domain the whole id compares with case.
    assert!(cid_matches("cid:abc", "abc"));
    assert!(!cid_matches("cid:abc", "ABC"));
    // A domain literal keeps its brackets and compares without case.
    assert!(cid_matches("cid:a@[Host]", "a@[host]"));
}

fn many(parts: usize) -> Vec<u8> {
    let mut m = b"Content-Type: multipart/related; boundary=\"B\"\r\n\r\n".to_vec();
    for index in 0..parts {
        m.extend_from_slice(
            format!(
                "--B\r\nContent-Type: image/png\r\nContent-ID: <p{index}@x>\r\n\
Content-Location: https://example.com/{index}.png\r\n\r\nx\r\n"
            )
            .as_bytes(),
        );
    }
    m.extend_from_slice(b"--B--\r\n");
    m
}

/// The steps of work for `lookups` lookups of each kind in a message of `parts` parts.
fn lookup_steps(parts: usize) -> u64 {
    let message = read(&many(parts));
    assert_eq!(message.parts.len(), parts);
    let before = work_steps().expect("debug build");
    for index in 0..parts {
        let cid = format!("cid:p{index}@X");
        assert!(message.lookup(&cid, "").is_some());
        let location = format!("https://example.com/{index}.png");
        assert!(message.lookup("", &location).is_some());
    }
    assert!(message.root_html().is_none());
    work_steps().expect("debug build") - before
}

#[test]
fn lookups_stay_linear() {
    if work_steps().is_none() {
        return;
    }
    let small = lookup_steps(1_000);
    let large = lookup_steps(10_000);
    // Ten times the parts and lookups: about ten times the work, not a hundred.
    assert!(large <= small * 12, "{small} {large}");
}

#[test]
fn a_stale_index_finds_nothing_rather_than_the_wrong_part() {
    let mut message = read(&related(
        "",
        &[
            (
                "text/html",
                Some("<a@x>"),
                Some("https://example.com/a"),
                "a",
            ),
            (
                "text/html",
                Some("<b@x>"),
                Some("https://example.com/b"),
                "b",
            ),
        ],
    ));
    message.parts.swap(0, 1);
    // The index still points at the old positions; a hit that no longer carries the key
    // asked for is no hit.
    for part in [
        message.by_content_id("a@x"),
        message.lookup("cid:b@x", ""),
        message.by_location("https://example.com/a"),
        message.lookup("b", "https://example.com/b"),
    ] {
        assert!(part.is_none());
    }
    message.parts.swap(0, 1);
    assert_eq!(
        message.by_content_id("a@x").map(|p| p.id.as_str()),
        Some("1")
    );
}

#[test]
fn a_location_is_found_in_its_serialised_form_both_ways() {
    let png = "image/png";
    let parts = [
        (
            "text/html",
            None,
            Some("https://example.org/p/"),
            "<p>x</p>",
        ),
        (png, None, Some("https://example.org/p/a%20b.png"), "A"),
        (png, None, Some("https://example.org/p/%C3%BC.png"), "U"),
        (png, None, Some("https://EXAMPLE.org/p/c.png"), "C"),
        (png, None, Some("https://example.org/p/d%2fe.png"), "D"),
        (png, None, Some("https://example.org/p/x y.png"), "X"),
    ];
    let m = read(&related("", &parts));
    let id = |resolved: &str| m.lookup("x", resolved).map(|p| p.id.as_str());
    // The page writes the address as typed; the part holds the serialised form.
    assert_eq!(id("https://example.org/p/a b.png"), Some("2"));
    assert_eq!(id("https://example.org/p/\u{fc}.png"), Some("3"));
    assert_eq!(id("https://example.org/p/%c3%bc.png"), Some("3"));
    assert_eq!(id("HTTPS://example.org/p/c.png"), Some("4"));
    assert_eq!(id("https://example.org/p/d%2Fe.png"), Some("5"));
    // And the other way: the part holds the typed form, the page the serialised one.
    assert_eq!(id("https://example.org/p/x%20y.png"), Some("6"));
    // A different address still misses: an escaped slash is no path step, the path keeps
    // its case, a decoded escape is another address.
    assert_eq!(id("https://example.org/p/d/e.png"), None);
    assert_eq!(id("https://example.org/p/A b.png"), None);
    assert_eq!(id("https://example.org/p/a+b.png"), None);
    assert_eq!(id("https://example.org/q/a b.png"), None);
}

#[test]
fn a_unicode_host_finds_the_part_stored_under_its_punycode_host() {
    let bytes = related(
        "",
        &[
            ("text/html", None, Some("https://example.org/"), "<p>x</p>"),
            (
                "image/png",
                None,
                Some("https://xn--bcher-kva.example/a.png"),
                "PNG",
            ),
            (
                "image/png",
                None,
                Some("https://M\u{fc}nchen.example/b.png"),
                "PNG",
            ),
        ],
    );
    let m = read(&bytes);
    // Unicode written, punycode stored.
    let found = m.lookup("x", "https://b\u{fc}cher.example/a.png").unwrap();
    assert_eq!(
        found.content_location.as_deref(),
        Some("https://xn--bcher-kva.example/a.png")
    );
    // Uppercase Unicode is lowercased first.
    assert!(m.lookup("x", "https://B\u{dc}CHER.example/a.png").is_some());
    // Punycode written, Unicode stored.
    assert!(
        m.lookup("x", "https://xn--mnchen-3ya.example/b.png")
            .is_some()
    );
    // A percent-encoded Unicode host is the same host.
    assert!(m.lookup("x", "https://b%C3%BCcher.example/a.png").is_some());
    // Another host is no match.
    assert!(m.lookup("x", "https://bucher.example/a.png").is_none());
    assert!(m.lookup("x", "https://b\u{fc}cher.example/c.png").is_none());
}

#[test]
fn punycode_follows_rfc_3492() {
    use mimeparts::location_key;
    // RFC 3492 7.1 samples (B) and (L), each label alone, and common names.
    for (host, ascii) in [
        (
            "\u{4ed6}\u{4eec}\u{4e3a}\u{4ec0}\u{4e48}\u{4e0d}\u{8bf4}\u{4e2d}\u{6587}",
            "xn--ihqwcrb4cv8a8dqg056pqjye",
        ),
        (
            "3\u{5e74}b\u{7d44}\u{91d1}\u{516b}\u{5148}\u{751f}",
            "xn--3b-ww4c5e180e575a65lsy2b",
        ),
        ("b\u{fc}cher", "xn--bcher-kva"),
        ("m\u{fc}nchen", "xn--mnchen-3ya"),
        ("\u{fc}", "xn--tda"),
    ] {
        assert_eq!(
            location_key(&format!("https://{host}.example/")),
            format!("https://{ascii}.example/"),
            "{host}"
        );
    }
    // An ASCII host and a port stay as they are.
    assert_eq!(
        location_key("https://Example.org:8080/a"),
        "https://example.org:8080/a"
    );
    assert_eq!(
        location_key("https://b\u{fc}cher.example:8080/a"),
        "https://xn--bcher-kva.example:8080/a"
    );
}

#[test]
fn a_host_label_is_converted_up_to_63_characters() {
    use mimeparts::location_key;
    // RFC 1035 2.3.4: a label holds at most 63 octets; a longer one is no host label and is
    // compared as written (a miss, never a wrong part).
    let at = "\u{fc}".repeat(mimeparts::MAX_HOST_LABEL_CHARS);
    assert!(location_key(&format!("https://{at}.example/")).starts_with("https://xn--"));
    let over = "\u{fc}".repeat(mimeparts::MAX_HOST_LABEL_CHARS + 1);
    assert!(!location_key(&format!("https://{over}.example/")).contains("xn--"));
    assert_eq!(mimeparts::MAX_HOST_LABEL_CHARS, 63);
}

#[test]
fn host_conversion_work_is_linear_in_the_labels() {
    let steps = |labels: usize| {
        let host = vec!["\u{4ed6}\u{4eec}\u{4e3a}b\u{fc}cher"; labels].join(".");
        let before = mimeparts::work_steps().unwrap_or(0);
        let key = mimeparts::location_key(&format!("https://{host}/a"));
        assert!(key.contains("xn--"));
        mimeparts::work_steps().unwrap_or(0) - before
    };
    let (small, large) = (steps(1_000), steps(2_000));
    if mimeparts::work_steps().is_some() {
        assert!(large <= small * 9 / 4, "{small} -> {large}");
        assert!(large >= small * 7 / 4, "{small} -> {large}");
    }
}
