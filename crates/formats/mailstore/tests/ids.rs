// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use mailstore::{
    ContentKeyInput, KEY_HEX, MailKey, attachment_key, content_key, id_key, is_key_safe,
    normalize_id, raw_content_key, thread_key,
};

fn key_of(raw: &str) -> MailKey {
    id_key(&normalize_id(raw).expect("an id"))
}

#[test]
fn normalized_forms_share_a_key() {
    let a = key_of("<A@Example.COM>");
    assert_eq!(a, key_of(" <A@example.com> (comment)"));
    assert_eq!(a, key_of("<A@example.com>"));
    assert_eq!(a, key_of("<A@\r\n\texample.com>"));
    assert_eq!(a, key_of("<A@example.com>\r\n (folded comment)"));
}

#[test]
fn local_part_case_is_kept() {
    assert_ne!(key_of("<a@x>"), key_of("<A@x>"));
    assert_eq!(normalize_id("<Ab@X.Org>").as_deref(), Some("Ab@x.org"));
}

#[test]
fn domain_is_unicode_lowercased_and_nfc() {
    // "E" with a combining acute (NFD) against the precomposed lowercase letter.
    assert_eq!(
        normalize_id("<a@E\u{301}x.org>"),
        normalize_id("<a@\u{e9}x.org>")
    );
    assert_eq!(
        normalize_id("<a@\u{c9}x.org>").as_deref(),
        Some("a@\u{e9}x.org")
    );
}

#[test]
fn split_is_at_the_last_at_sign() {
    assert_eq!(
        normalize_id("<\"A@B\"@Host.COM>").as_deref(),
        Some("\"A@B\"@host.com")
    );
}

#[test]
fn quoted_strings_keep_their_space_and_brackets() {
    assert_eq!(
        normalize_id("<\"a b>(c)\"@X>").as_deref(),
        Some("\"a b>(c)\"@x")
    );
}

#[test]
fn comments_nest_and_escape() {
    assert_eq!(
        normalize_id("<a@x> (one (two \\) still) three)").as_deref(),
        Some("a@x")
    );
}

#[test]
fn empty_and_bracket_only_ids_are_none() {
    assert_eq!(normalize_id(""), None);
    assert_eq!(normalize_id("<>"), None);
    assert_eq!(normalize_id("  "), None);
    assert_eq!(normalize_id("(only a comment)"), None);
    assert_eq!(normalize_id("< >"), None);
}

#[test]
fn an_unclosed_bracket_is_read_as_if_closed() {
    assert_eq!(normalize_id("<abc@x").as_deref(), Some("abc@x"));
    assert_eq!(normalize_id("<abc@x"), normalize_id("<abc@x>"));
}

#[test]
fn a_bare_id_is_the_trimmed_value() {
    assert_eq!(normalize_id("abc@x").as_deref(), Some("abc@x"));
    assert_eq!(normalize_id("  abc@X (c) ").as_deref(), Some("abc@x"));
}

#[test]
fn whitespace_inside_a_bracket_is_removed() {
    // Decision 2: "remove whitespace outside quoted strings".
    assert_eq!(normalize_id("<a b@x>").as_deref(), Some("ab@x"));
}

#[test]
fn text_around_the_first_bracket_pair_is_dropped() {
    assert_eq!(normalize_id("Name <a@x> <b@y>").as_deref(), Some("a@x"));
}

#[test]
fn content_and_id_keys_never_meet() {
    let id = id_key("a@x");
    let c = content_key(&ContentKeyInput {
        date: "",
        from: "",
        to: "",
        subject: "",
        first_part: b"",
    });
    assert_ne!(id, c);
    // The same bytes in the id and in the content key's first field still differ.
    let c2 = content_key(&ContentKeyInput {
        date: "a@x",
        from: "",
        to: "",
        subject: "",
        first_part: b"",
    });
    assert_ne!(id, c2);
}

#[test]
fn content_key_depends_on_every_field_and_ignores_folding() {
    let base = ContentKeyInput {
        date: "Mon, 1 Jan 2024 10:00:00 +0000",
        from: "a@x",
        to: "b@y",
        subject: "Hello world",
        first_part: b"body",
    };
    let k = content_key(&base);
    let folded = ContentKeyInput {
        subject: "Hello\r\n world",
        ..ContentKeyInput { ..base }
    };
    assert_eq!(k, content_key(&folded));
    for changed in [
        ContentKeyInput { date: "x", ..base },
        ContentKeyInput { from: "x", ..base },
        ContentKeyInput { to: "x", ..base },
        ContentKeyInput {
            subject: "x",
            ..base
        },
        ContentKeyInput {
            first_part: b"x",
            ..base
        },
    ] {
        assert_ne!(k, content_key(&changed));
    }
    // A field boundary is not movable: "a" + "bc" is not "ab" + "c".
    let one = ContentKeyInput {
        from: "a",
        to: "bc",
        ..base
    };
    let two = ContentKeyInput {
        from: "ab",
        to: "c",
        ..base
    };
    assert_ne!(content_key(&one), content_key(&two));
}

fn refs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn thread_key_rule() {
    let own = id_key("own@x");
    // The first References id.
    assert_eq!(
        thread_key(&refs(&["<R1@X>", "<r2@x>"]), &refs(&["<irt@x>"]), &own),
        key_of("<R1@x>")
    );
    // Else the first In-Reply-To.
    assert_eq!(
        thread_key(&[], &refs(&["<irt@x>", "<other@x>"]), &own),
        key_of("<irt@x>")
    );
    // Else the mail's own key.
    assert_eq!(thread_key(&[], &[], &own), own);
    // An unparsable References entry is skipped.
    assert_eq!(
        thread_key(&refs(&["<>", "  ", "<r2@x>"]), &refs(&["<irt@x>"]), &own),
        key_of("<r2@x>")
    );
    // All entries unparsable: fall through to In-Reply-To, then own.
    assert_eq!(
        thread_key(&refs(&["<>"]), &refs(&["<irt@x>"]), &own),
        key_of("<irt@x>")
    );
    assert_eq!(thread_key(&refs(&["<>"]), &refs(&[""]), &own), own);
}

#[test]
fn keys_are_24_lowercase_hex() {
    assert_eq!(KEY_HEX, 24);
    let k = key_of("<a@x>");
    assert_eq!(k.as_str().len(), 24);
    assert!(is_key_safe(k.as_str()));
    assert!(is_key_safe("0123456789abcdef01234567"));
    for bad in [
        "012345678901234567890/12",
        "01234567890123456789#123",
        "0123456789012345678|0123",
        "01234567890123456789]123",
        "0123456789ABCDEF01234567",
        "0123456789abcdef0123456",
        "0123456789abcdef012345678",
        "",
        "0123456789abcdef0123456\u{e9}",
    ] {
        assert!(!is_key_safe(bad), "{bad}");
    }
}

#[test]
fn attachment_key_is_the_hash_prefix() {
    let hex = "ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
    assert_eq!(attachment_key(hex), "abcdef0123456789abcdef01");
    assert!(is_key_safe(&attachment_key(hex)));
}

#[test]
fn id_key_is_a_fixed_value() {
    // SHA-256 of b"rezzer-mail-id\0a@x", first 24 hex digits; pins the hash input.
    assert_eq!(id_key("a@x").as_str(), "e85c386b58729a83c0e823bf");
}

#[test]
fn parentheses_inside_brackets_are_text() {
    assert_ne!(key_of("<a(b@x>"), key_of("<a(c@y>"));
    assert_ne!(key_of("<foo(bar)@x>"), key_of("<foo(baz)@x>"));
    assert_eq!(normalize_id("<foo(bar)@X>").as_deref(), Some("foo(bar)@x"));
    // Comments outside the brackets are still dropped, before and after.
    assert_eq!(normalize_id("(c1) <a@x> (c2)").as_deref(), Some("a@x"));
}

#[test]
fn an_at_sign_inside_a_quoted_local_part_is_not_the_split() {
    assert_ne!(key_of("<\"a@B\">"), key_of("<\"a@b\">"));
    assert_eq!(normalize_id("<\"a@B\"@X>").as_deref(), Some("\"a@B\"@x"));
}

#[test]
fn content_key_fields_cannot_move_a_boundary() {
    let base = ContentKeyInput {
        date: "d",
        from: "a\0b",
        to: "c",
        subject: "s",
        first_part: b"p",
    };
    let moved = ContentKeyInput {
        from: "a",
        to: "b\0c",
        ..ContentKeyInput { ..base }
    };
    assert_ne!(content_key(&base), content_key(&moved));
    let into_part = ContentKeyInput {
        subject: "",
        first_part: b"s\0p",
        ..ContentKeyInput { ..base }
    };
    assert_ne!(content_key(&base), content_key(&into_part));
}

#[test]
fn an_empty_local_part_or_domain_is_none() {
    for raw in ["<@>", "<a@>", "<@x>", "@", "a@", "@x"] {
        assert_eq!(normalize_id(raw), None, "{raw}");
    }
}

#[test]
fn attachment_key_lowercases_a_full_hash() {
    let hex = "0123456789ABCDEF".repeat(4);
    assert_eq!(attachment_key(&hex), "0123456789abcdef01234567");
}

#[test]
#[should_panic]
#[cfg(debug_assertions)]
fn attachment_key_refuses_a_short_input_in_debug() {
    let _ = attachment_key("abc");
}

#[test]
fn leading_brackets_are_dropped() {
    assert_eq!(key_of("<<a@x>"), key_of("<a@x>"));
    assert_eq!(normalize_id("<<a@x").as_deref(), Some("a@x"));
}

#[test]
fn raw_content_key_never_meets_the_other_keys() {
    let input = ContentKeyInput {
        date: "Mon, 1 Jan 2024 10:00:00 +0000",
        from: "a@x",
        to: "b@y",
        subject: "Hello",
        first_part: b"From: a@x\r\n\r\nbody",
    };
    let raw = raw_content_key(&input);
    assert_ne!(
        raw,
        content_key(&input),
        "the same input as decoded bytes differs"
    );
    assert_ne!(raw, id_key("a@x"));
    assert_eq!(raw.as_str().len(), KEY_HEX);
    assert!(is_key_safe(raw.as_str()));
    assert_eq!(raw, raw_content_key(&input), "the same input, the same key");
    let other = ContentKeyInput {
        first_part: b"From: a@x\r\n\r\nbody2",
        ..ContentKeyInput { ..input }
    };
    assert_ne!(raw, raw_content_key(&other));
}
