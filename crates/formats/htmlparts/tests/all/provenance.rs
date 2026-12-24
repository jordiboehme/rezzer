// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The save records a page carries in its first bytes: where the bytes are looked for, which
//! addresses count, and that nothing panics.

use htmlparts::{Provenance, SingleFile, provenance};

/// `pad` bytes of spaces, then `tail`.
fn at(pad: usize, tail: &str) -> Vec<u8> {
    let mut b = vec![b' '; pad];
    b.extend_from_slice(tail.as_bytes());
    b
}

fn saved(tail: &str) -> Option<String> {
    provenance(tail.as_bytes()).saved_from
}

#[test]
fn saved_from_comment_counts_only_in_the_first_2048_bytes() {
    let c = "<!-- saved from url=(0022)https://example.com/a?b=1#c -->";
    assert_eq!(
        provenance(&at(2047, c)).saved_from.as_deref(),
        Some("https://example.com/a?b=1#c")
    );
    assert_eq!(provenance(&at(2048, c)).saved_from, None);
    assert_eq!(provenance(&at(2049, c)).saved_from, None);
    assert_eq!(
        provenance(&at(0, c)).saved_from.as_deref(),
        Some("https://example.com/a?b=1#c"),
        "query and fragment stay as written"
    );
    // The counts of Microsoft's form are digits in parentheses; the number is not checked.
    assert_eq!(
        saved("<!-- saved from url=(7)http://h/x -->").as_deref(),
        Some("http://h/x")
    );
    assert_eq!(saved("<!-- saved from url=(x)http://h/x -->"), None);
    assert_eq!(saved("<!-- saved from url=http://h/x -->"), None);
}

#[test]
fn only_http_and_https_count_and_userinfo_goes() {
    for url in [
        "about:internet",
        "file:///etc/passwd",
        "ftp://h/x",
        "javascript:alert(1)",
        "data:text/html,x",
        "//h/x",
        "https://",
        "https:///x",
        "https://u:p@/x",
    ] {
        assert_eq!(
            saved(&format!("<!-- saved from url=(0001){url} -->")),
            None,
            "{url}"
        );
    }
    assert_eq!(
        saved("<!-- saved from url=(0001)https://u:p@h/x -->").as_deref(),
        Some("https://h/x")
    );
    assert_eq!(
        saved("<!-- saved from url=(0001)HTTP://user@h:8080?q=a@b -->").as_deref(),
        Some("HTTP://h:8080?q=a@b"),
        "the userinfo ends at the last @ of the authority only"
    );
    assert_eq!(
        saved("<!-- saved from url=(0001)https://a@b@h/p@q -->").as_deref(),
        Some("https://h/p@q")
    );
    // Only the first saved-from comment counts, even when it holds nothing usable.
    assert_eq!(
        saved(
            "<!-- saved from url=(0014)about:internet --><!-- saved from url=(0001)https://h/ -->"
        ),
        None
    );
    // A comment that is not a saved-from record is skipped.
    assert_eq!(
        saved("<!-- note --><!-- saved from url=(0001)https://h/ -->").as_deref(),
        Some("https://h/")
    );
}

#[test]
fn an_address_over_the_cap_is_dropped_not_cut() {
    let url = |n: usize| format!("https://h/{}", "a".repeat(n - "https://h/".len()));
    let ok = url(2048);
    assert_eq!(
        saved(&format!("<!-- saved from url=(0001){ok} -->")).as_deref(),
        Some(ok.as_str())
    );
    let long = url(2049);
    assert_eq!(
        saved(&format!("<!-- saved from url=(0001){long} -->")),
        None
    );
}

#[test]
fn bad_bytes_in_an_address_give_none() {
    let mut b = b"<!-- saved from url=(0001)https://h/\xFF -->".to_vec();
    assert_eq!(provenance(&b).saved_from, None);
    b = b"<!-- saved from url=(0001)https://h/\x01x -->".to_vec();
    assert_eq!(provenance(&b).saved_from, None);
    // The address ends at white space.
    assert_eq!(
        saved("<!-- saved from url=(0001)https://h/x y -->").as_deref(),
        Some("https://h/x")
    );
}

const BANNER: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<!--\n Page saved with SingleFile \n url: https://u:p@example.com/page?id=7 \n saved date: Mon Nov 23 2026 10:00:00 GMT+0100 (Central European Standard Time)\n-->\n<head>";

#[test]
fn singlefile_banner_gives_url_and_date() {
    let p = provenance(BANNER.as_bytes());
    assert_eq!(
        p.singlefile,
        Some(SingleFile {
            url: Some("https://example.com/page?id=7".into()),
            date: Some("Mon Nov 23 2026 10:00:00 GMT+0100 (Central European Standard Time)".into()),
        })
    );
    assert_eq!(p.saved_from, None);
    // CRLF lines and a banner with only a date.
    let p = provenance(
        b"<html><!--\r\n Page saved with SingleFile \r\n saved date: Tue Jan 1 2030\r\n-->"
            .as_slice(),
    );
    assert_eq!(
        p.singlefile,
        Some(SingleFile {
            url: None,
            date: Some("Tue Jan 1 2030".into())
        })
    );
    // A url that is not http or https is dropped, the banner stays.
    let p = provenance(b"<!-- Page saved with SingleFile\n url: file:///x\n-->".as_slice());
    assert_eq!(
        p.singlefile,
        Some(SingleFile {
            url: None,
            date: None
        })
    );
}

#[test]
fn singlefile_banner_counts_within_4_kib_only() {
    let banner = "<!--\n Page saved with SingleFile \n url: https://h/\n-->";
    assert!(
        provenance(&at(4096 - banner.len(), banner))
            .singlefile
            .is_some()
    );
    assert!(
        provenance(&at(4097 - banner.len(), banner))
            .singlefile
            .is_none()
    );
    // The saved-from comment has the shorter window while the banner may start later.
    let both = format!("{}{BANNER}", " ".repeat(3000));
    let p = provenance(both.as_bytes());
    assert!(p.singlefile.is_some());
}

#[test]
fn a_date_over_the_cap_or_with_control_bytes_is_dropped() {
    let date = |n: usize| {
        format!(
            "<!--\n Page saved with SingleFile\n saved date: {}\n-->",
            "d".repeat(n)
        )
    };
    assert_eq!(
        provenance(date(128).as_bytes()).singlefile.unwrap().date,
        Some("d".repeat(128))
    );
    assert_eq!(
        provenance(date(129).as_bytes()).singlefile.unwrap().date,
        None
    );
    let p = provenance(b"<!--\n Page saved with SingleFile\n saved date: a\x01b\n-->".as_slice());
    assert_eq!(p.singlefile.unwrap().date, None);
}

#[test]
fn utf16_input_says_nothing() {
    let text = format!("<!-- saved from url=(0001)https://h/ -->{BANNER}");
    let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut le_bom = vec![0xFF, 0xFE];
    le_bom.extend_from_slice(&le);
    let mut be_bom = vec![0xFE, 0xFF];
    be_bom.extend_from_slice(&be);
    for (name, bytes) in [
        ("le", le),
        ("be", be),
        ("le bom", le_bom),
        ("be bom", be_bom),
    ] {
        assert_eq!(provenance(&bytes), Provenance::default(), "{name}");
    }
    // The same text as bytes does read.
    assert!(provenance(text.as_bytes()).saved_from.is_some());
}

const ALPHABET: &[u8] = b"<!-->- saved from url=(0)https://@ \n\r:SingleFile\xFF";

#[test]
fn never_panics_on_cut_or_odd_input() {
    let text = format!("<!-- saved from url=(0001)https://u@h/x -->{BANNER}");
    let b = text.as_bytes();
    for n in 0..b.len() {
        let _ = provenance(&b[..n]);
    }
    let mut x = 0x2545_F491_4F6C_DD1D_u64;
    for _ in 0..2000 {
        let mut v = Vec::new();
        for _ in 0..(x % 300) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push(ALPHABET[(x % ALPHABET.len() as u64) as usize]);
        }
        let _ = provenance(&v);
    }
    assert_eq!(provenance(b""), Provenance::default());
}

#[test]
fn multi_byte_text_at_any_offset_of_an_address_does_not_panic() {
    // The reviewer's shapes: a character straddling byte 7 and byte 8 of the address.
    assert_eq!(saved("<!-- saved from url=(0014)abcdefg\u{e9}x -->"), None);
    assert_eq!(saved("<!-- saved from url=(0014)abcdef\u{e9}x -->"), None);
    let p = provenance("<!--\n Page saved with SingleFile\n url: abcdefg\u{e9}x\n-->".as_bytes());
    assert_eq!(p.singlefile.unwrap().url, None);
    // A character of 2, 3 and 4 bytes at every offset 0..12 of the address, in both records.
    for ch in ["\u{e9}", "\u{65e5}", "\u{1f600}"] {
        for at in 0..12 {
            let base = "https://host.example/path";
            let mut url = String::new();
            for (i, c) in base.chars().enumerate() {
                if i == at {
                    url.push_str(ch);
                }
                url.push(c);
            }
            let a = saved(&format!("<!-- saved from url=(0001){url} -->"));
            let b = provenance(
                format!("<!--\n Page saved with SingleFile\n url: {url}\n-->").as_bytes(),
            )
            .singlefile
            .unwrap()
            .url;
            assert_eq!(a, b, "{ch:?} at {at}");
            // Inside the scheme the address is no http address; later it is kept whole.
            assert_eq!(a.is_some(), at >= 8, "{ch:?} at {at}");
            if let Some(a) = a {
                assert_eq!(a, url);
            }
        }
    }
}

#[test]
fn abrupt_comments_end_at_once() {
    let rec = "<!-- saved from url=(0014)http://a/ -->";
    for open in ["<!-->", "<!--->"] {
        assert_eq!(
            saved(&format!("{open}{rec}")).as_deref(),
            Some("http://a/"),
            "{open}"
        );
    }
    // `--!>` ends a comment too.
    assert_eq!(
        saved(&format!("<!-- x --!>{rec}")).as_deref(),
        Some("http://a/")
    );
    assert_eq!(
        saved("<!-- saved from url=(0014)http://a/ --!>").as_deref(),
        Some("http://a/")
    );
    let p = provenance(b"<!--><!--\n Page saved with SingleFile\n url: https://h/\n-->".as_slice());
    assert!(p.singlefile.is_some());
    // An unfinished comment ends the scan.
    assert_eq!(saved("<!-- saved from url=(0014)http://a/"), None);
}

#[test]
fn a_backslash_in_the_authority_drops_the_address() {
    assert_eq!(
        saved("<!-- saved from url=(0001)http://evil.example\\@good.example/ -->"),
        None
    );
    assert_eq!(saved("<!-- saved from url=(0001)https://h\\x -->"), None);
    // After the authority a backslash is only data.
    assert_eq!(
        saved("<!-- saved from url=(0001)https://h/a\\b -->").as_deref(),
        Some("https://h/a\\b")
    );
    assert_eq!(
        saved("<!-- saved from url=(0001)https://h?q=a\\b -->").as_deref(),
        Some("https://h?q=a\\b")
    );
}

#[test]
fn mutated_save_records_never_panic_and_keep_their_shape() {
    let shapes: [&str; 4] = [
        "<!-- saved from url=(0022)https://u:p@example.com/a?b=1#c -->",
        BANNER,
        "<!--><!-- saved from url=(0014)http://a/ --!><!--->",
        "<!--\n Page saved with SingleFile \n url: http://h:80/x\n saved date: Mon Nov 23 2026\n-->",
    ];
    let inserts: [&[u8]; 9] = [
        "\u{e9}".as_bytes(),
        "\u{65e5}".as_bytes(),
        "\u{1f600}".as_bytes(),
        "\u{2028}".as_bytes(),
        b"\xC3",
        b"\xE6\x97",
        b"\xF0\x9F\x98",
        b"\xFF",
        b"\\",
    ];
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m as u64) as usize
    };
    for _ in 0..100_000 {
        let mut b = shapes[next(shapes.len())].as_bytes().to_vec();
        for _ in 0..=next(3) {
            let at = next(b.len() + 1);
            let ins = inserts[next(inserts.len())];
            b.splice(at..at, ins.iter().copied());
        }
        let p = provenance(&b);
        let urls = p
            .saved_from
            .iter()
            .chain(p.singlefile.iter().filter_map(|f| f.url.as_ref()));
        for u in urls {
            let l = u.to_ascii_lowercase();
            assert!(
                l.starts_with("http://") || l.starts_with("https://"),
                "{u:?}"
            );
            assert!(
                !u.contains(|c: char| c.is_ascii_whitespace())
                    && !u.chars().any(|c| c.is_ascii_control())
            );
            assert!(u.len() <= 2048);
        }
    }
}
