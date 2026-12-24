// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `data:` URLs by the URL standard's processor: header, size before decoding, forgiving
//! base64 after percent decoding.

use htmlparts::{DataUrl, DataUrlError, data_url, decode_data_url, stored_href};

fn dec(url: &str) -> Result<Vec<u8>, DataUrlError> {
    decode_data_url(url, usize::MAX)
}

#[test]
fn base64_and_percent_data_urls_decode() {
    assert_eq!(dec("data:text/plain;base64,SGVsbG8=").unwrap(), b"Hello");
    assert_eq!(
        dec("data:text/plain,Hello%2C%20World").unwrap(),
        b"Hello, World"
    );
    assert_eq!(dec("data:,a%zzb%").unwrap(), b"a%zzb%");
    assert_eq!(
        dec("data:text/plain,%E2%82%AC\u{e9}").unwrap(),
        "\u{20ac}\u{e9}".as_bytes()
    );
    // Percent decoding comes first, then base64: `%2B` is `+`, `%3D` is `=`.
    assert_eq!(
        dec("data:;base64,%2B%2B%2B%2B").unwrap(),
        [0xfb, 0xef, 0xbe]
    );
    assert_eq!(dec("data:;base64,SGk%3D").unwrap(), b"Hi");
    // Forgiving base64: white space anywhere (also as %0A), padding optional, up to two `=`.
    assert_eq!(dec("data:;base64, SGVs\n bG8 ").unwrap(), b"Hello");
    assert_eq!(dec("data:;base64,SGVs%0AbG8").unwrap(), b"Hello");
    assert_eq!(dec("data:;base64,SGk").unwrap(), b"Hi");
    assert_eq!(dec("data:;base64,SA==").unwrap(), b"H");
    assert_eq!(dec("data:;base64,").unwrap(), b"");
    // The header: `;base64` in any case, spaces before it, a fragment and tabs are not data.
    assert_eq!(dec("data:text/plain; BASE64,SGk=").unwrap(), b"Hi");
    assert_eq!(dec("data:text/plain;base64,SGk=#frag,x").unwrap(), b"Hi");
    assert_eq!(dec("DaTa:text/plain;base64,S\tG\nk=").unwrap(), b"Hi");
    assert_eq!(dec("  data:,Hi \n").unwrap(), b"Hi");
    // Only the first comma ends the header.
    assert_eq!(dec("data:text/plain,a,b").unwrap(), b"a,b");
    // `base64` that is not at the end of the header is a parameter.
    assert_eq!(dec("data:text/plain;base64;x=y,SGk=").unwrap(), b"SGk=");
}

#[test]
fn the_header_is_read_as_the_url_standard_reads_it() {
    let d = |u: &str| data_url(u).unwrap();
    assert_eq!(
        d("data:text/html;charset=windows-1252;name=page.html;base64,AAAA"),
        DataUrl {
            mime: "text/html;charset=windows-1252;name=page.html".into(),
            base64: true,
            decoded_len: 3
        }
    );
    assert_eq!(
        d("data:TEXT/HTML;Charset=UTF-8,x").mime,
        "text/html;charset=UTF-8"
    );
    assert_eq!(d("data:,x").mime, "text/plain;charset=US-ASCII");
    assert_eq!(d("data:;charset=utf-8,x").mime, "text/plain;charset=utf-8");
    // `;base64` leaves an empty type, which does not parse (the standard's own answer).
    assert_eq!(d("data:;base64,AAAA").mime, "text/plain;charset=US-ASCII");
    assert_eq!(d("data:notatype,x").mime, "text/plain;charset=US-ASCII");
    assert_eq!(d("data:a b/c,x").mime, "text/plain;charset=US-ASCII");
    assert_eq!(d("data:text/plain;a=1;a=2;b=,x").mime, "text/plain;a=1");
    assert_eq!(
        d("data:text/plain;a=\"x y\\\"z\";b=\"q\",x").mime,
        "text/plain;a=\"x y\\\"z\";b=q"
    );
    assert_eq!(d("data:text/plain ; a=b ,x").mime, "text/plain;a=b");
    assert!(!d("data:text/plain,x").base64);
    // A header over the cap does not parse as a type.
    let long = format!("data:text/{},x", "a".repeat(5000));
    assert_eq!(data_url(&long).unwrap().mime, "text/plain;charset=US-ASCII");
}

#[test]
fn an_overlong_header_keeps_its_base64_flag() {
    let long = "x".repeat(5000);
    let url = format!("data:text/plain;name={long};base64,QUJD");
    let d = data_url(&url).unwrap();
    assert!(d.base64);
    assert_eq!(d.decoded_len, 3);
    assert_eq!(
        d.mime, "text/plain;charset=US-ASCII",
        "only the type falls back"
    );
    assert_eq!(dec(&url).unwrap(), b"ABC");
    assert_eq!(stored_href(&url), "data:text/plain;3 bytes");
    // The same header without `;base64` is plain text.
    let plain = format!("data:text/plain;name={long},QUJD");
    assert!(!data_url(&plain).unwrap().base64);
    assert_eq!(dec(&plain).unwrap(), b"QUJD");
    // Just over the cap, with spaces and any case, and a payload that is not base64.
    let edge = format!("data:text/{}; BaSe64 ,QUJD", "a".repeat(4090));
    assert!(data_url(&edge).unwrap().base64);
    assert_eq!(dec(&edge).unwrap(), b"ABC");
    let bad = format!("data:text/plain;name={long};base64,QU!D");
    assert_eq!(data_url(&bad), None);
    // `base64` inside a parameter at the end is no flag.
    let param = format!("data:text/plain;name={long};x=base64,QUJD");
    assert!(!data_url(&param).unwrap().base64);
}

#[test]
fn the_flag_of_a_long_header_does_not_depend_on_white_space_around_it() {
    let long = "x".repeat(5000);
    // `;base64` followed by far more spaces than any buffer, and `;` far before `base64`.
    for gap in [0usize, 1, 4095, 4096, 4097, 9000, 100_000] {
        let spaces = " ".repeat(gap);
        let trailing = format!("data:text/plain;name={long};base64{spaces},QUJD");
        assert!(data_url(&trailing).unwrap().base64, "trailing {gap}");
        assert_eq!(dec(&trailing).unwrap(), b"ABC", "trailing {gap}");
        let between = format!("data:text/plain;name={long};{spaces}base64,QUJD");
        assert!(data_url(&between).unwrap().base64, "between {gap}");
        assert_eq!(
            stored_href(&between),
            "data:text/plain;3 bytes",
            "between {gap}"
        );
        // Tabs and line breaks are dropped by the URL parser; a form feed is `%0C` text, so it
        // is not white space of the header.
        let tabs = format!(
            "data:text/plain;name={long};base64{}\t,QUJD",
            "\n\t".repeat(gap)
        );
        assert!(data_url(&tabs).unwrap().base64, "tabs {gap}");
        let ff = format!("data:text/plain;name={long};base64\u{c},QUJD");
        assert!(!data_url(&ff).unwrap().base64);
        // Something else after `base64` makes it a parameter.
        let other = format!("data:text/plain;name={long};base64{spaces}x,QUJD");
        assert!(!data_url(&other).unwrap().base64, "other {gap}");
        let ff_between = format!("data:text/plain;name={long};\u{c}base64,QUJD");
        assert!(!data_url(&ff_between).unwrap().base64);
    }
    // The long and the short header agree on every shape of the end.
    for end in [
        ";base64",
        "; base64",
        ";  BASE64 ",
        ";base64;",
        ";base6",
        ";base644",
        "base64",
        ";x=base64",
        ";base 64",
        ";",
        ";;base64",
        ";b;base64",
        "; ;base64",
        ";base64 ;base64",
        ";bbase64",
    ] {
        let short = data_url(&format!("data:text/plain{end},QUJD")).map(|d| d.base64);
        let longer = data_url(&format!("data:text/plain;name={long}{end},QUJD")).map(|d| d.base64);
        assert_eq!(short, longer, "{end:?}");
    }
}

#[test]
fn quoted_values_are_judged_as_the_standard_judges_them() {
    // A quoted empty value is kept; an unquoted one is skipped.
    assert_eq!(
        data_url("data:text/plain;a=\"\",x").unwrap().mime,
        "text/plain;a=\"\""
    );
    assert_eq!(data_url("data:text/plain;a=,x").unwrap().mime, "text/plain");
    assert_eq!(
        data_url("data:text/plain;a=\"\";b=c,x").unwrap().mime,
        "text/plain;a=\"\";b=c"
    );
    // The header is judged as the serialised URL: a non-ASCII character is `%XX` text, so a
    // quoted value holding one is valid and keeps that text (token characters, so unquoted).
    assert_eq!(
        data_url("data:text/plain;a=\"\u{e9}\",x").unwrap().mime,
        "text/plain;a=%C3%A9"
    );
    assert_eq!(
        data_url("data:text/plain;a=\u{e9},x").unwrap().mime,
        "text/plain;a=%C3%A9"
    );
    // A control byte (other than tab and line breaks) is `%XX` too.
    assert_eq!(
        data_url("data:text/plain;a=\"\u{1}\",x").unwrap().mime,
        "text/plain;a=%01"
    );
}

#[test]
fn a_malformed_payload_keeps_its_type_in_the_stored_form() {
    assert_eq!(
        stored_href("data:image/png;base64,AA!A"),
        "data:image/png;malformed"
    );
    assert_eq!(stored_href("data:;base64,A"), "data:text/plain;malformed");
    assert_eq!(
        stored_href("data:text/html;charset=x;base64,AAAAA"),
        "data:text/html;malformed"
    );
    // No comma or not a data URL: no type to keep.
    assert_eq!(stored_href("data:image/png;base64"), "data:");
    // The payload and the parameters are never in it.
    assert!(!stored_href("data:text/plain;name=SECRET;base64,SEC!RET").contains("SEC"));
}

#[test]
fn data_url_size_is_known_before_decoding() {
    // 100 MiB of base64 text.
    let text = "QUJD".repeat((100 << 20) / 4);
    let url = format!("data:application/octet-stream;base64,{text}");
    drop(text);
    let size = (100usize << 20) / 4 * 3;
    assert_eq!(data_url(&url).unwrap().decoded_len, size);
    assert_eq!(
        decode_data_url(&url, 64 << 20),
        Err(DataUrlError::TooLarge {
            size,
            max: 64 << 20
        })
    );
    assert_eq!(
        decode_data_url(&url, size - 1),
        Err(DataUrlError::TooLarge {
            size,
            max: size - 1
        })
    );
    let out = decode_data_url(&url, size).unwrap();
    assert_eq!(out.len(), size);
    assert_eq!(&out[..6], b"ABCABC");
    assert_eq!(out.capacity(), size, "no more memory than the result");
    assert_eq!(
        stored_href(&url),
        format!("data:application/octet-stream;{size} bytes")
    );
}

#[test]
fn malformed_data_url_is_an_error() {
    for url in [
        "https://h/x",
        "data",
        "data:",
        "data:text/plain;base64",
        "data;text/plain,x",
        "dat:,x",
        "data:;base64,A", // a remainder of one character
        "data:;base64,AAAAA",
        "data:;base64,AA=A",  // `=` inside
        "data:;base64,SGk==", // `=` is dropped only when the count is a multiple of 4
        "data:;base64,A===",  // three `=`
        "data:;base64,AA===",
        "data:;base64,SGk=!",
        "data:;base64,SG-k", // the URL-safe alphabet is not base64 here
        "data:;base64,\u{e9}AAA",
        "data:;base64,%zzAAAA",
        "data:;base64,AAA=A",
    ] {
        assert_eq!(data_url(url), None, "{url:?}");
        assert_eq!(dec(url), Err(DataUrlError::Malformed), "{url:?}");
    }
    // Not an error: `=` that is padding of a multiple of 4, and a payload of white space.
    assert!(data_url("data:;base64,AAA=").is_some());
    assert!(data_url("data:;base64, \t\n").is_some());
    // Over the cap is not Malformed.
    assert_eq!(
        decode_data_url("data:,abc", 2),
        Err(DataUrlError::TooLarge { size: 3, max: 2 })
    );
    assert_eq!(dec("data:,abc").unwrap(), b"abc");
}

/// Every shape the stored form and the decoder must agree on.
#[test]
fn stored_href_and_data_url_agree_on_a_sweep() {
    let heads = [
        "data:",
        "DATA:text/plain;base64,",
        "data:image/png;base64,",
        "data:text/html,",
        "data:;base64,",
        "data:text/x;a=b;base64,",
        " data:,",
        "da\tta:text/plain,",
    ];
    let bodies = [
        "",
        "A",
        "AA",
        "AAA",
        "AAAA",
        "AAA=",
        "AA==",
        "AA===",
        "A=A=",
        "SGVsbG8=",
        "SGVs bG8",
        "SGVs%0AbG8",
        "%2B%2B",
        "%2B%2B%2B%2B",
        "%zz",
        "%",
        "%4",
        "%41",
        "a%20b",
        "\u{e9}",
        "-_",
        "AAAA#frag",
        "AA\nAA",
        "AA\tAA",
        "%0",
        "%%41",
        "%4%31",
    ];
    for h in heads {
        for b in bodies {
            let url = format!("{h}{b}");
            let stored = stored_href(&url);
            match data_url(&url) {
                Some(d) => {
                    let essence = d.mime.split(';').next().unwrap();
                    assert_eq!(
                        stored,
                        format!("data:{essence};{} bytes", d.decoded_len),
                        "{url:?}"
                    );
                    let bytes = dec(&url).unwrap_or_else(|e| panic!("{url:?}: {e:?}"));
                    assert_eq!(bytes.len(), d.decoded_len, "{url:?}");
                    assert_eq!(
                        decode_data_url(&url, d.decoded_len).map(|v| v.len()),
                        Ok(d.decoded_len)
                    );
                }
                None => {
                    assert!(
                        stored == "data:" || stored.ends_with(";malformed"),
                        "{url:?}"
                    );
                    assert_eq!(dec(&url), Err(DataUrlError::Malformed), "{url:?}");
                }
            }
        }
    }
}

#[test]
fn never_panics_on_odd_text() {
    let pieces = [
        "data:",
        ",",
        ";",
        "base64",
        "=",
        "%",
        "%4",
        "A",
        "\u{e9}",
        "\u{1f600}",
        "\t",
        " ",
        "#",
        "/",
        "\"",
        "\\",
        "text/plain",
        "a",
    ];
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m as u64) as usize
    };
    for _ in 0..50_000 {
        let s: String = (0..next(14)).map(|_| pieces[next(pieces.len())]).collect();
        let _ = stored_href(&s);
        if let Some(d) = data_url(&s) {
            assert_eq!(dec(&s).unwrap().len(), d.decoded_len);
        } else {
            let _ = dec(&s);
        }
    }
}
