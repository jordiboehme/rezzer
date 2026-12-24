// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The encoding sniff: the order of the evidence, the label rules, and that every decision is
//! named by `EncodingFrom` and the notes.

use encoding_rs::{UTF_8, UTF_16LE, WINDOWS_1252};
use htmlparts::{Caps, EncodingFrom, EncodingNote, Sniffed, charset_param, decode, prescan, sniff};

fn go(bytes: &[u8]) -> Sniffed {
    sniff(bytes, None, false, &Caps::default())
}

#[test]
fn bom_wins_over_everything() {
    let mut b = b"\xEF\xBB\xBF<meta charset=iso-8859-1><p>hi".to_vec();
    let s = sniff(&b, Some("windows-1252"), false, &Caps::default());
    assert_eq!(s.encoding, UTF_8);
    assert_eq!(s.from, EncodingFrom::Bom);
    assert_eq!(s.declared, None);
    assert!(s.notes.is_empty());
    let d = decode(&b, &s);
    assert!(d.text.starts_with("<meta"), "the mark is not in the text");
    assert_eq!(d.replaced, 0);
    b.splice(0..3, [0xFF, 0xFE]);
    let s = go(&b);
    assert_eq!(s.encoding, UTF_16LE);
    assert_eq!(s.from, EncodingFrom::Bom);
    assert_eq!(EncodingFrom::Bom.name(), "bom");
}

#[test]
fn transport_beats_meta() {
    let bytes = b"<meta charset=utf-8><p>caf\xE9";
    let s = sniff(bytes, Some("windows-1252"), false, &Caps::default());
    assert_eq!(s.encoding, WINDOWS_1252);
    assert_eq!(s.from, EncodingFrom::Transport);
    assert_eq!(s.declared.as_deref(), Some("windows-1252"));
    assert_eq!(decode(bytes, &s).text, "<meta charset=utf-8><p>caf\u{e9}");
    // The label is compared in any case and stays as written.
    let s = sniff(bytes, Some(" Windows-1252 "), false, &Caps::default());
    assert_eq!(s.encoding, WINDOWS_1252);
    assert_eq!(s.declared.as_deref(), Some("Windows-1252"));
}

#[test]
fn transport_utf16le_without_bom_is_utf16() {
    let bytes: Vec<u8> = "<p>h\u{e9}</p>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let s = sniff(&bytes, Some("utf-16le"), false, &Caps::default());
    assert_eq!(s.encoding, UTF_16LE);
    assert_eq!(s.from, EncodingFrom::Transport);
    assert_eq!(decode(&bytes, &s).text, "<p>h\u{e9}</p>");
}

#[test]
fn meta_after_1024_bytes_is_ignored() {
    let tag = b"<meta charset=windows-1252>";
    let mut inside = b"<p>".to_vec();
    inside.resize(1024 - tag.len(), b' ');
    inside.extend_from_slice(tag);
    assert_eq!(inside.len(), 1024);
    inside.extend_from_slice(b"caf\xE9");
    let s = go(&inside);
    assert_eq!((s.from, s.encoding), (EncodingFrom::Meta, WINDOWS_1252));

    // One byte later the tag is cut at the 1,024 byte mark: not read, and said so by `from`.
    let mut cut = b"<p>".to_vec();
    cut.resize(1024 - tag.len() + 1, b' ');
    cut.extend_from_slice(tag);
    cut.extend_from_slice(b"caf\xE9");
    let s = go(&cut);
    assert_eq!(s.from, EncodingFrom::Detected);
    assert_eq!(s.declared, None);
    assert_eq!(prescan(&cut), None);
}

#[test]
fn meta_utf16_label_without_bom_means_utf8() {
    for label in ["utf-16le", "UTF-16BE", "utf-16"] {
        let html = format!("<meta charset={label}><p>hi");
        let s = go(html.as_bytes());
        assert_eq!(s.encoding, UTF_8, "{label}");
        assert_eq!(s.from, EncodingFrom::Meta, "{label}");
        assert_eq!(s.declared.as_deref(), Some(label));
    }
    let s = sniff(
        b"<?xml version=\"1.0\" encoding=\"utf-16\"?><a/>",
        None,
        true,
        &Caps::default(),
    );
    assert_eq!((s.encoding, s.from), (UTF_8, EncodingFrom::XmlDeclaration));
}

#[test]
fn meta_x_user_defined_means_windows_1252() {
    let s = go(b"<meta charset=x-user-defined><p>hi");
    assert_eq!(s.encoding, WINDOWS_1252);
    assert_eq!(s.from, EncodingFrom::Meta);
    assert_eq!(s.declared.as_deref(), Some("x-user-defined"));
    // A transport charset is not remapped.
    let s = sniff(b"<p>hi", Some("x-user-defined"), false, &Caps::default());
    assert_eq!(s.encoding, encoding_rs::X_USER_DEFINED);
    assert_eq!(s.from, EncodingFrom::Transport);
}

#[test]
fn unknown_and_replacement_labels_fall_through_with_a_note() {
    let s = go(b"<meta charset=klingon><p>hi");
    assert_eq!(s.encoding, UTF_8);
    assert_eq!(s.from, EncodingFrom::Utf8);
    assert_eq!(s.declared, None);
    assert_eq!(s.notes, [EncodingNote::UnknownLabel("klingon".into())]);
    for label in ["iso-2022-kr", "hz-gb-2312", "replacement"] {
        let s = go(format!("<meta charset={label}>").as_bytes());
        assert_eq!(s.from, EncodingFrom::Utf8, "{label}");
        assert_eq!(s.notes, [EncodingNote::UnknownLabel(label.into())]);
    }
    // A bad transport label falls through to the page's own meta.
    let s = sniff(
        b"<meta charset=windows-1252><p>hi",
        Some("klingon"),
        false,
        &Caps::default(),
    );
    assert_eq!(s.from, EncodingFrom::Meta);
    assert_eq!(s.notes, [EncodingNote::UnknownLabel("klingon".into())]);
    // A later meta is still read, as the standard has it.
    let s = go(b"<meta charset=klingon><meta charset=windows-1252><p>hi");
    assert_eq!(s.from, EncodingFrom::Meta);
    assert_eq!(s.notes.len(), 1);
}

#[test]
fn label_in_a_note_is_cut_at_the_cap_both_ways() {
    let note_of = |n: usize, caps: &Caps| {
        let html = format!("<meta charset={}>", "x".repeat(n));
        sniff(html.as_bytes(), None, false, caps).notes
    };
    let caps = Caps::default();
    assert_eq!(caps.max_label_bytes, 64);
    assert_eq!(
        note_of(65, &caps),
        [EncodingNote::UnknownLabel("x".repeat(64))]
    );
    assert_eq!(
        note_of(64, &caps),
        [EncodingNote::UnknownLabel("x".repeat(64))]
    );
    assert_eq!(
        note_of(63, &caps),
        [EncodingNote::UnknownLabel("x".repeat(63))]
    );
    let small = Caps {
        max_label_bytes: 3,
        ..Caps::default()
    };
    assert_eq!(
        note_of(4, &small),
        [EncodingNote::UnknownLabel("xxx".into())]
    );
    assert_eq!(
        note_of(3, &small),
        [EncodingNote::UnknownLabel("xxx".into())]
    );
    // The cut falls on a character boundary.
    let html = "<meta charset=ab\u{e9}\u{e9}>";
    let n = sniff(
        html.as_bytes(),
        None,
        false,
        &Caps {
            max_label_bytes: 3,
            ..Caps::default()
        },
    )
    .notes;
    assert_eq!(n, [EncodingNote::UnknownLabel("ab".into())]);
    // The label in `DeclaredButUtf8` is cut the same way.
    let html = "<meta charset=iso-8859-1><p>caf\u{e9}";
    let s = sniff(
        html.as_bytes(),
        None,
        false,
        &Caps {
            max_label_bytes: 3,
            ..Caps::default()
        },
    );
    assert_eq!(
        s.notes,
        [EncodingNote::DeclaredButUtf8 {
            declared: "iso".into()
        }]
    );
}

#[test]
fn declared_legacy_on_utf8_bytes_reads_utf8_with_a_note() {
    let html = "<meta charset=iso-8859-1><p>Gr\u{fc}\u{df}e";
    let s = go(html.as_bytes());
    assert_eq!(s.encoding, UTF_8);
    assert_eq!(s.from, EncodingFrom::Utf8);
    assert_eq!(s.declared.as_deref(), Some("iso-8859-1"));
    assert_eq!(
        s.notes,
        [EncodingNote::DeclaredButUtf8 {
            declared: "iso-8859-1".into()
        }]
    );
    assert_eq!(decode(html.as_bytes(), &s).text, html);
    // Pure ASCII: the declaration wins and nothing is said.
    let s = go(b"<meta charset=iso-8859-1><p>plain");
    assert_eq!(s.encoding, WINDOWS_1252);
    assert_eq!(s.from, EncodingFrom::Meta);
    assert!(s.notes.is_empty());
    // A declaration that agrees with the bytes is no note either.
    let s = go("<meta charset=utf-8><p>Gr\u{fc}\u{df}e".as_bytes());
    assert_eq!((s.from, s.notes.len()), (EncodingFrom::Meta, 0));
}

#[test]
fn xml_declaration_counts_only_for_xml() {
    let bytes = b"<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><p>caf\xE9</p>";
    let s = sniff(bytes, None, true, &Caps::default());
    assert_eq!(s.encoding, WINDOWS_1252);
    assert_eq!(s.from, EncodingFrom::XmlDeclaration);
    assert_eq!(s.declared.as_deref(), Some("iso-8859-1"));
    let s = sniff(bytes, None, false, &Caps::default());
    assert_eq!(s.from, EncodingFrom::Detected);
    assert_eq!(s.declared, None);
    // Spec order: the meta (step 3) comes before the XML declaration (step 4).
    let both = b"<?xml version='1.0' encoding='utf-8'?><meta charset=windows-1251>\xE9";
    let s = sniff(both, None, true, &Caps::default());
    assert_eq!(
        (s.from, s.encoding),
        (EncodingFrom::Meta, encoding_rs::WINDOWS_1251)
    );
    // An unknown meta label falls through to the declaration.
    let s = sniff(
        b"<?xml version='1.0' encoding='windows-1252'?><meta charset=klingon>\xE9",
        None,
        true,
        &Caps::default(),
    );
    assert_eq!(s.from, EncodingFrom::XmlDeclaration);
    assert_eq!(s.notes.len(), 1);
    let meta_only = b"<?xml version='1.0'?><meta charset=windows-1252>\xE9";
    assert_eq!(
        sniff(meta_only, None, true, &Caps::default()).from,
        EncodingFrom::Meta
    );
    // Transport still beats the declaration.
    assert_eq!(
        sniff(bytes, Some("utf-8"), true, &Caps::default()).from,
        EncodingFrom::Transport
    );
}

#[test]
fn undecodable_bytes_are_counted() {
    let bytes = b"a\xFFb\xFEc";
    let s = sniff(bytes, Some("utf-8"), false, &Caps::default());
    let d = decode(bytes, &s);
    assert_eq!(d.replaced, 2);
    assert_eq!(d.text, "a\u{FFFD}b\u{FFFD}c");
    assert_eq!(d.chars, 5);
    // A real U+FFFD in the page is not a replacement.
    let ok = "a\u{FFFD}b".as_bytes();
    let d = decode(ok, &go(ok));
    assert_eq!((d.replaced, d.chars), (0, 3));
    // The count holds across the internal pieces of a long input.
    let mut long = b"x".repeat(200_000);
    for i in 0..5 {
        long[1 + i * 40_000] = 0xFF;
    }
    let d = decode(&long, &sniff(&long, Some("utf-8"), false, &Caps::default()));
    assert_eq!(d.replaced, 5);
    assert_eq!(d.chars, 200_000);
}

#[test]
fn no_declaration_reads_utf8_or_detects() {
    let s = go("Gr\u{fc}\u{df}e".as_bytes());
    assert_eq!((s.encoding, s.from), (UTF_8, EncodingFrom::Utf8));
    assert_eq!(s.declared, None);
    let s = go(&[0x93, 0x48, 0x69, 0x94]);
    assert_eq!((s.encoding, s.from), (WINDOWS_1252, EncodingFrom::Detected));
    let names = [
        EncodingFrom::Bom,
        EncodingFrom::Transport,
        EncodingFrom::Meta,
        EncodingFrom::XmlDeclaration,
        EncodingFrom::XmlUtf16,
        EncodingFrom::Utf8,
        EncodingFrom::Detected,
    ]
    .map(|f| f.name());
    assert_eq!(
        names,
        [
            "bom",
            "transport",
            "meta",
            "xml-declaration",
            "xml-utf-16",
            "utf-8",
            "detected"
        ]
    );
}

#[test]
fn prescan_follows_the_standard() {
    let p = |s: &str| prescan(s.as_bytes());
    assert_eq!(p("<meta charset=utf-8>").as_deref(), Some("utf-8"));
    assert_eq!(p("<META CHARSET=\"UTF-8\">").as_deref(), Some("UTF-8"));
    assert_eq!(p("<meta charset = 'latin1' />").as_deref(), Some("latin1"));
    assert_eq!(
        p("<meta http-equiv=Content-Type content=\"text/html; charset=windows-1251\">").as_deref(),
        Some("windows-1251")
    );
    // Attribute order does not matter.
    assert_eq!(
        p("<meta content='text/html;charset=koi8-r' http-equiv='content-type'>").as_deref(),
        Some("koi8-r")
    );
    // `content` needs the pragma; the plain `charset` does not.
    assert_eq!(p("<meta content='text/html; charset=koi8-r'>"), None);
    assert_eq!(
        p("<meta http-equiv=refresh content='0; charset=koi8-r'>"),
        None
    );
    // Comments and other tags are skipped, their attributes do not count.
    assert_eq!(p("<!-- <meta charset=utf-8> -->"), None);
    assert_eq!(
        p("<!-- x --><p title='<meta charset=utf-8>'><meta charset=ascii>").as_deref(),
        Some("ascii")
    );
    assert_eq!(
        p("<? <meta charset=utf-8> ><meta charset=ascii>").as_deref(),
        Some("ascii")
    );
    assert_eq!(p("<metadata charset=utf-8>"), None);
    // The first of two charset attributes counts; a charset in `content` without a value does not.
    assert_eq!(
        p("<meta charset=ascii charset=utf-8>").as_deref(),
        Some("ascii")
    );
    assert_eq!(p("<meta http-equiv=content-type content='charset='>"), None);
    assert_eq!(
        p("<meta http-equiv=content-type content='charset=\"x'>"),
        None
    );
    // A tag the input ends inside of is not read.
    assert_eq!(p("<meta charset=utf-8"), None);
    assert_eq!(p(""), None);
    // An unknown label is skipped for the next meta, as the standard has it.
    assert_eq!(
        p("<meta charset=klingon><meta charset=utf-8>").as_deref(),
        Some("utf-8")
    );
}

#[test]
fn charset_param_reads_the_mime_parameter() {
    assert_eq!(charset_param("text/html; charset=utf-8"), Some("utf-8"));
    assert_eq!(charset_param("text/html;Charset=\"UTF-8\""), Some("UTF-8"));
    assert_eq!(charset_param("text/html; a=b ; charset = x "), Some("x"));
    assert_eq!(charset_param("text/html"), None);
    assert_eq!(charset_param("text/html; charset="), None);
    assert_eq!(charset_param("text/html; charsets=utf-8"), None);
    // The type itself is no parameter, and a quoted `;` does not split.
    assert_eq!(charset_param("charset=utf-8"), None);
    assert_eq!(
        charset_param("text/html; x=\"a;charset=bad\"; charset=ok"),
        Some("ok")
    );
}

#[test]
fn transport_single_byte_legacy_on_utf8_bytes_reads_utf8_with_a_note() {
    let bytes = "<p>Gr\u{fc}\u{df}e".as_bytes();
    let s = sniff(bytes, Some("iso-8859-1"), false, &Caps::default());
    assert_eq!((s.encoding, s.from), (UTF_8, EncodingFrom::Utf8));
    assert_eq!(s.declared.as_deref(), Some("iso-8859-1"));
    assert_eq!(
        s.notes,
        [EncodingNote::DeclaredButUtf8 {
            declared: "iso-8859-1".into()
        }]
    );
    // Pure ASCII: the transport wins, no note.
    let s = sniff(b"<p>plain", Some("iso-8859-1"), false, &Caps::default());
    assert_eq!(
        (s.from, s.encoding),
        (EncodingFrom::Transport, WINDOWS_1252)
    );
    assert!(s.notes.is_empty());
    // The remaps still never touch a transport label.
    let s = sniff(bytes, Some("utf-16le"), false, &Caps::default());
    assert_eq!((s.from, s.encoding), (EncodingFrom::Transport, UTF_16LE));
}

#[test]
fn multi_byte_legacy_and_xml_declarations_are_not_overridden() {
    // `\xE3\x81\x82` is valid UTF-8 (a hiragana) and also valid Shift_JIS and GBK text.
    let bytes = "<p>\u{3042}".as_bytes();
    for label in ["shift_jis", "gbk", "euc-kr", "big5"] {
        let s = sniff(bytes, Some(label), false, &Caps::default());
        assert_eq!(s.from, EncodingFrom::Transport, "{label}");
        assert!(s.notes.is_empty(), "{label}");
        let html = format!("<meta charset={label}><p>\u{3042}");
        let s = go(html.as_bytes());
        assert_eq!(s.from, EncodingFrom::Meta, "{label}");
        assert!(s.notes.is_empty(), "{label}");
    }
    let xml = "<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><p>Gr\u{fc}\u{df}e</p>";
    let s = sniff(xml.as_bytes(), None, true, &Caps::default());
    assert_eq!(s.from, EncodingFrom::XmlDeclaration);
    assert_eq!(s.encoding, WINDOWS_1252);
    assert!(s.notes.is_empty());
}

#[test]
fn xml_utf16_without_a_mark_is_known_by_its_pattern() {
    let le: Vec<u8> = "<?xml version=\"1.0\"?><a>h\u{e9}</a>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let be: Vec<u8> = "<?xml version=\"1.0\"?><a>h\u{e9}</a>"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let s = sniff(&le, None, true, &Caps::default());
    assert_eq!((s.encoding, s.from), (UTF_16LE, EncodingFrom::XmlUtf16));
    assert!(decode(&le, &s).text.ends_with("h\u{e9}</a>"));
    let s = sniff(&be, None, true, &Caps::default());
    assert_eq!(
        (s.encoding, s.from),
        (encoding_rs::UTF_16BE, EncodingFrom::XmlUtf16)
    );
    // Only for XML, and a transport charset still wins.
    assert_ne!(
        sniff(&le, None, false, &Caps::default()).from,
        EncodingFrom::XmlUtf16
    );
    assert_eq!(
        sniff(&le, Some("utf-16le"), true, &Caps::default()).from,
        EncodingFrom::Transport
    );
}

#[test]
fn the_same_unknown_label_is_noted_once() {
    let s = go(b"<meta charset=klingon><meta charset=klingon><meta charset=elvish>");
    assert_eq!(
        s.notes,
        [
            EncodingNote::UnknownLabel("klingon".into()),
            EncodingNote::UnknownLabel("elvish".into())
        ]
    );
    let s = sniff(
        b"<meta charset=klingon>",
        Some("klingon"),
        false,
        &Caps::default(),
    );
    assert_eq!(s.notes.len(), 1);
}

#[test]
fn prescan_does_not_remap_labels() {
    assert_eq!(
        prescan(b"<meta charset=utf-16le>").as_deref(),
        Some("utf-16le")
    );
    assert_eq!(go(b"<meta charset=utf-16le>").encoding, UTF_8);
}
