// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The mail envelope, parsed from the raw header values. Every message is built here in
//! RFC example style; the expected instants were computed with Python's `calendar.timegm`,
//! not with the code under test.

use mimeparts::{
    Caps, Envelope, MailDate, Mailbox, Message, Part, PartRole, Problem, parse, parse_date,
    parse_ids, parse_mailboxes,
};

fn envelope(headers: &str) -> Envelope {
    let mut bytes = headers.replace('\n', "\r\n").into_bytes();
    bytes.extend_from_slice(b"\r\nThis is a message just to say hello.\r\n");
    parse(&bytes, &Caps::default())
        .expect("a mail message")
        .envelope
}

fn mailbox(name: Option<&str>, address: Option<&str>, group: Option<&str>) -> Mailbox {
    Mailbox {
        name: name.map(str::to_string),
        address: address.map(str::to_string),
        group: group.map(str::to_string),
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_string()).collect()
}

fn date(rfc3339: &str, utc_seconds: i64, written: &str) -> MailDate {
    MailDate {
        rfc3339: Some(rfc3339.to_string()),
        utc_seconds: Some(utc_seconds),
        written: written.to_string(),
    }
}

#[test]
fn envelope_of_rfc5322_a2_thread() {
    // RFC 5322 Appendix A.2, the three messages of the thread.
    let first = envelope(
        "From: John Doe <jdoe@machine.example>
To: Mary Smith <mary@example.net>
Subject: Saying Hello
Date: Fri, 21 Nov 1997 09:55:06 -0600
Message-ID: <1234@local.machine.example>
",
    );
    assert_eq!(
        first.message_id.as_deref(),
        Some("1234@local.machine.example")
    );
    assert!(first.in_reply_to.is_empty());
    assert!(first.references.is_empty());
    assert_eq!(first.subject.as_deref(), Some("Saying Hello"));
    assert_eq!(
        first.from,
        vec![mailbox(
            Some("John Doe"),
            Some("jdoe@machine.example"),
            None
        )]
    );
    assert_eq!(
        first.to,
        vec![mailbox(Some("Mary Smith"), Some("mary@example.net"), None)]
    );
    assert_eq!(
        first.date,
        Some(date(
            "1997-11-21T09:55:06-06:00",
            880_127_706,
            "Fri, 21 Nov 1997 09:55:06 -0600"
        ))
    );
    assert!(first.cc.is_empty() && first.bcc.is_empty() && first.sender.is_empty());
    assert_eq!(first.delivered, None);
    assert_eq!(first.gmail_labels, None);

    let second = envelope(
        "From: Mary Smith <mary@example.net>
To: John Doe <jdoe@machine.example>
Reply-To: \"Mary Smith: Personal Account\" <smith@home.example>
Subject: Re: Saying Hello
Date: Fri, 21 Nov 1997 10:01:10 -0600
Message-ID: <3456@example.net>
In-Reply-To: <1234@local.machine.example>
References: <1234@local.machine.example>
",
    );
    assert_eq!(second.message_id.as_deref(), Some("3456@example.net"));
    assert_eq!(second.in_reply_to, ids(&["1234@local.machine.example"]));
    assert_eq!(second.references, ids(&["1234@local.machine.example"]));
    assert_eq!(
        second.reply_to,
        vec![mailbox(
            Some("Mary Smith: Personal Account"),
            Some("smith@home.example"),
            None
        )]
    );
    assert_eq!(
        second.date.and_then(|d| d.rfc3339),
        Some("1997-11-21T10:01:10-06:00".to_string())
    );

    let third = envelope(
        "To: \"Mary Smith: Personal Account\" <smith@home.example>
From: John Doe <jdoe@machine.example>
Subject: Re: Saying Hello
Date: Fri, 21 Nov 1997 11:00:00 -0600
Message-ID: <abcd.1234@local.machine.test>
In-Reply-To: <3456@example.net>
References: <1234@local.machine.example> <3456@example.net>
",
    );
    assert_eq!(
        third.message_id.as_deref(),
        Some("abcd.1234@local.machine.test")
    );
    assert_eq!(third.in_reply_to, ids(&["3456@example.net"]));
    assert_eq!(
        third.references,
        ids(&["1234@local.machine.example", "3456@example.net"])
    );
    assert_eq!(
        third.to,
        vec![mailbox(
            Some("Mary Smith: Personal Account"),
            Some("smith@home.example"),
            None
        )]
    );
    assert_eq!(
        third.date,
        Some(date(
            "1997-11-21T11:00:00-06:00",
            880_131_600,
            "Fri, 21 Nov 1997 11:00:00 -0600"
        ))
    );
}

#[test]
fn encoded_words_decode_in_names_and_subject() {
    // RFC 2047 section 8 style encoded words, ISO-8859-1.
    let env = envelope(
        "From: =?ISO-8859-1?Q?Andr=E9?= Pirard <PIRARD@vm1.ulg.example>
To: =?ISO-8859-1?B?S2VpdGggTW9vcmU=?= <moore@cs.utk.example>
Cc: =?ISO-8859-1?Q?Olle_J=E4rnefors?= <ojarnef@admin.kth.example>
Subject: =?ISO-8859-1?Q?Caf=E9_und_K=E4se?=
Date: Mon, 1 Jan 2024 10:00:00 +0200
",
    );
    assert_eq!(env.subject.as_deref(), Some("Café und Käse"));
    assert_eq!(
        env.from,
        vec![mailbox(
            Some("André Pirard"),
            Some("PIRARD@vm1.ulg.example"),
            None
        )]
    );
    assert_eq!(
        env.to,
        vec![mailbox(
            Some("Keith Moore"),
            Some("moore@cs.utk.example"),
            None
        )]
    );
    assert_eq!(
        env.cc,
        vec![mailbox(
            Some("Olle Järnefors"),
            Some("ojarnef@admin.kth.example"),
            None
        )]
    );
}

#[test]
fn encoded_comma_does_not_split_the_list() {
    // `=2C` is a comma once decoded: the list is split before any name is decoded.
    let (list, cut) = parse_mailboxes(
        "=?ISO-8859-1?Q?Smith=2C_J=F6rg?= <js@example.com>, b@example.net",
        usize::MAX,
    );
    assert_eq!(cut, 0);
    assert_eq!(
        list,
        vec![
            mailbox(Some("Smith, Jörg"), Some("js@example.com"), None),
            mailbox(None, Some("b@example.net"), None),
        ]
    );
}

#[test]
fn address_lists_with_groups_and_comments() {
    // RFC 5322 A.1.2 and A.1.3.
    let env = envelope(
        "From: Pete(A nice \\) chap) <pete(his account)@silly.test(his host)>
To: A Group:Ed Jones <c@a.test>,joe@where.test,John <jdoe@one.test>;
Cc: Undisclosed recipients:;
Bcc: \"Doe, Jane\" <jane@example.com>, \"Joe Q. Public\" <john.q.public@example.com>
Sender: Michael Jones <mjones@machine.example>
Date: Thu, 13 Feb 1969 23:32:54 -0330
",
    );
    assert_eq!(
        env.from,
        vec![mailbox(Some("Pete"), Some("pete@silly.test"), None)]
    );
    assert_eq!(
        env.to,
        vec![
            mailbox(Some("Ed Jones"), Some("c@a.test"), Some("A Group")),
            mailbox(None, Some("joe@where.test"), Some("A Group")),
            mailbox(Some("John"), Some("jdoe@one.test"), Some("A Group")),
        ]
    );
    // An empty group is one entry with the group name only, so it is not lost.
    assert_eq!(
        env.cc,
        vec![mailbox(None, None, Some("Undisclosed recipients"))]
    );
    assert_eq!(
        env.bcc,
        vec![
            mailbox(Some("Doe, Jane"), Some("jane@example.com"), None),
            mailbox(
                Some("Joe Q. Public"),
                Some("john.q.public@example.com"),
                None
            ),
        ]
    );
    assert_eq!(
        env.sender,
        vec![mailbox(
            Some("Michael Jones"),
            Some("mjones@machine.example"),
            None
        )]
    );
    assert_eq!(
        env.date,
        Some(date(
            "1969-02-13T23:32:54-03:30",
            -27_723_426,
            "Thu, 13 Feb 1969 23:32:54 -0330"
        ))
    );
}

#[test]
fn address_forms_and_honest_gaps() {
    // The obsolete route is dropped, a domain literal and a quoted local part are kept,
    // the members of two groups name their own group.
    let (list, cut) = parse_mailboxes(
        "<@route.example,@two.example:a@example.com>, \"j q\"@example.com, \
         x@[192.0.2.1], One: a@example.org;, Two: b@example.org, c@example.org;",
        usize::MAX,
    );
    assert_eq!(cut, 0);
    assert_eq!(
        list,
        vec![
            mailbox(None, Some("a@example.com"), None),
            mailbox(None, Some("\"j q\"@example.com"), None),
            mailbox(None, Some("x@[192.0.2.1]"), None),
            mailbox(None, Some("a@example.org"), Some("One")),
            mailbox(None, Some("b@example.org"), Some("Two")),
            mailbox(None, Some("c@example.org"), Some("Two")),
        ]
    );
    // A comment after a bare address is not taken as a name: a comment carries no meaning
    // by RFC 5322, and a guessed name is worse than none.
    let (list, _) = parse_mailboxes("jdoe@example.org (John Doe)", usize::MAX);
    assert_eq!(list, vec![mailbox(None, Some("jdoe@example.org"), None)]);
    // Items that are not addresses keep their text in `name` with no address.
    let (list, _) = parse_mailboxes("<Saved by Blink>, just words, a@b@example.com", usize::MAX);
    assert_eq!(
        list,
        vec![
            mailbox(Some("<Saved by Blink>"), None, None),
            mailbox(Some("just words"), None, None),
            mailbox(Some("a@b@example.com"), None, None),
        ]
    );
    // Unbalanced quotes, comments and brackets end the list without a panic, and what was
    // read stays as written.
    for raw in [
        "\"open <a@example.com>",
        "(open a@example.com",
        "<a@example.com",
        "x@[",
    ] {
        let (list, _) = parse_mailboxes(raw, usize::MAX);
        assert_eq!(list.len(), 1, "{raw}");
        assert_eq!(list[0].address, None, "{raw}");
        assert_eq!(list[0].name.as_deref(), Some(raw), "{raw}");
    }
    // Empty items are skipped (RFC 5322 4.4 obsolete list form).
    let (list, _) = parse_mailboxes(" , a@example.com, ,", usize::MAX);
    assert_eq!(list, vec![mailbox(None, Some("a@example.com"), None)]);
    let (list, cut) = parse_mailboxes("", usize::MAX);
    assert!(list.is_empty());
    assert_eq!(cut, 0);
}

#[test]
fn lists_are_cut_at_max_with_a_count() {
    let (list, cut) = parse_mailboxes(
        "a@example.com, G: b@example.com, c@example.com;, d@example.com",
        2,
    );
    assert_eq!(
        list,
        vec![
            mailbox(None, Some("a@example.com"), None),
            mailbox(None, Some("b@example.com"), Some("G")),
        ]
    );
    assert_eq!(cut, 2);
    let (list, cut) = parse_ids("<a@example.com> <b@example.com> <c@example.com>", 1);
    assert_eq!(list, ids(&["a@example.com"]));
    assert_eq!(cut, 2);
    let (list, cut) = parse_ids("<a@example.com> <b@example.com>", 2);
    assert_eq!(list.len(), 2);
    assert_eq!(cut, 0);
}

#[test]
fn unparsable_date_keeps_the_written_text() {
    for written in [
        "next Tuesday",
        "Mon, 32 Jan 2024 10:00:00 +0000",
        "Thu, 29 Feb 2023 10:00:00 +0000",
        "Mon, 1 Jan 2024 24:00:00 +0000",
        "Mon, 1 Jan 2024 10:00:00 +0060",
        "Mon, 1 Jan 2024 10:00:00 CEST",
        "Mon, 1 Jan 2024 10:00:00 A",
        "Mon, 1 Jan 2024 10:00:00",
        "Mon, 1 Foo 2024 10:00:00 +0000",
        "Mon, 1 Jan 2024 10:00:00 +0000 garbage",
        "Xyz, 1 Jan 2024 10:00:00 +0000",
        "",
    ] {
        assert_eq!(
            parse_date(written),
            MailDate {
                rfc3339: None,
                utc_seconds: None,
                written: written.to_string(),
            },
            "{written}"
        );
    }
    let env = envelope("From: a@example.com\nDate: sometime soon\n");
    assert_eq!(
        env.date,
        Some(MailDate {
            rfc3339: None,
            utc_seconds: None,
            written: "sometime soon".to_string(),
        })
    );
}

#[test]
fn dates_become_instants() {
    let cases: [(&str, &str, i64); 9] = [
        (
            "Mon, 1 Jan 2024 10:00:00 +0200",
            "2024-01-01T10:00:00+02:00",
            1_704_096_000,
        ),
        // Obsolete: a two-digit year (under 50 is 20xx, else 19xx) and a zone name.
        (
            "21 Nov 97 09:55:06 EST",
            "1997-11-21T09:55:06-05:00",
            880_124_106,
        ),
        (
            "Sun, 13 Jun 49 12:00:00 PDT",
            "2049-06-13T12:00:00-07:00",
            2_507_223_600,
        ),
        // RFC 5322 A.6.3: comments and folding white space everywhere, no seconds.
        (
            "Thu,\r\n     13\r\n       Feb\r\n         1969\r\n     23:32\r\n              -0330 (Newfoundland Time)",
            "1969-02-13T23:32:00-03:30",
            -27_723_480,
        ),
        // A leap day, an offset with minutes.
        (
            "Tue, 29 Feb 2000 23:59:59 -0130",
            "2000-02-29T23:59:59-01:30",
            951_874_199,
        ),
        // `-0000`, `UT`, `GMT` and `Z` (RFC 5322 4.3: military zones are `-0000`).
        (
            "1 Jul 2003 12:00:00 -0000",
            "2003-07-01T12:00:00-00:00",
            1_057_060_800,
        ),
        (
            "1 Jul 2003 12:00:00 UT",
            "2003-07-01T12:00:00+00:00",
            1_057_060_800,
        ),
        (
            "1 jul 2003 12:00:00 gmt",
            "2003-07-01T12:00:00+00:00",
            1_057_060_800,
        ),
        (
            "Thu, 1 Jan 1970 00:00:00 +0100 (CET)",
            "1970-01-01T00:00:00+01:00",
            -3_600,
        ),
    ];
    for (written, rfc3339, seconds) in cases {
        assert_eq!(
            parse_date(written),
            date(rfc3339, seconds, written),
            "{written}"
        );
    }
    // A three-digit year is 1900 plus it.
    assert_eq!(
        parse_date("1 Jul 103 12:00:00 Z").rfc3339.as_deref(),
        Some("2003-07-01T12:00:00-00:00")
    );
}

#[test]
fn delivered_is_the_topmost_received() {
    let env = envelope(
        "Received: from mx.example.net (mx.example.net [192.0.2.7])
\tby mail.example.com with ESMTPS id 123;
\tWed, 2 Dec 2026 08:30:00 +0000
Received: from relay.example.net by mx.example.net; Wed, 2 Dec 2026 08:29:58 +0000
Received: from client.example.org by relay.example.net; Wed, 2 Dec 2026 08:29:50 +0000
X-Gmail-Labels: Inbox,Important,\"Work; Projects\"
From: a@example.org
Date: Wed, 2 Dec 2026 09:29:40 +0100
",
    );
    assert_eq!(
        env.delivered,
        Some(date(
            "2026-12-02T08:30:00+00:00",
            1_796_200_200,
            "Wed, 2 Dec 2026 08:30:00 +0000"
        ))
    );
    assert_eq!(
        env.gmail_labels.as_deref(),
        Some("Inbox,Important,\"Work; Projects\"")
    );
    // A Received field without a date gives no delivery date; one whose date does not parse
    // keeps the text after the last ';'.
    let env = envelope("Received: from a.example by b.example\nFrom: a@example.org\n");
    assert_eq!(env.delivered, None);
    let env = envelope("Received: from a.example; by b.example; not a date\nFrom: a@example.org\n");
    assert_eq!(
        env.delivered,
        Some(MailDate {
            rfc3339: None,
            utc_seconds: None,
            written: "not a date".to_string(),
        })
    );
}

#[test]
fn ids_unfold_and_split() {
    let env = envelope(
        "From: a@example.org
Message-ID:
  <first.id@example.com>  (the id, folded)
References: <1234@local.machine.example> (the first)
  <3456@example.net>
   (second) <abcd.1234@local.machine.test>
In-Reply-To: \"an old phrase\" <abcd.1234@local.machine.test>
",
    );
    assert_eq!(env.message_id.as_deref(), Some("first.id@example.com"));
    assert_eq!(
        env.references,
        ids(&[
            "1234@local.machine.example",
            "3456@example.net",
            "abcd.1234@local.machine.test"
        ])
    );
    assert_eq!(env.in_reply_to, ids(&["abcd.1234@local.machine.test"]));
    // An id without angle brackets is not guessed; brackets inside a comment or a quoted
    // string are not ids; an unclosed bracket ends the list.
    assert_eq!(parse_ids("bare.id@example.com", usize::MAX), (vec![], 0));
    assert_eq!(
        parse_ids(
            "(<no@example.com>) \"<no@example.net>\" <yes@example.org>",
            usize::MAX
        ),
        (ids(&["yes@example.org"]), 0)
    );
    assert_eq!(
        parse_ids("<a@example.com> <unclosed@example.com", usize::MAX),
        (ids(&["a@example.com"]), 0)
    );
    // White space and comments inside the brackets are dropped (obsolete id-left).
    assert_eq!(
        parse_ids("<a.b (c) @example.com>", usize::MAX),
        (ids(&["a.b@example.com"]), 0)
    );
}

#[test]
fn mhtml_from_is_not_an_address() {
    let env = envelope("From: <Saved by Blink>\nSubject: A page\n");
    assert_eq!(
        env.from,
        vec![mailbox(Some("<Saved by Blink>"), None, None)]
    );
    assert_eq!(env.subject.as_deref(), Some("A page"));
}

#[test]
fn hostile_fields_are_read_in_one_pass() {
    // Each shape is 1 MiB; a parse that rescans from every bracket, quote or comment would
    // not finish in a test run. Nested comments are counted, not recursed into.
    let size = 1 << 20;
    let open_comments = "(".repeat(size);
    let (list, cut) = parse_mailboxes(&open_comments, usize::MAX);
    assert_eq!((list.len(), cut), (1, 0));
    assert_eq!(list[0].address, None);
    let nested = format!(
        "{}{} a@example.com",
        "(".repeat(size / 2),
        ")".repeat(size / 2)
    );
    assert_eq!(
        parse_mailboxes(&nested, usize::MAX).0,
        vec![mailbox(None, Some("a@example.com"), None)]
    );
    assert_eq!(parse_ids(&"<".repeat(size), usize::MAX), (vec![], 0));
    assert_eq!(parse_ids(&"\"".repeat(size + 1), usize::MAX), (vec![], 0));
    let many = "<a@example.com>".repeat(size / 16);
    let (list, cut) = parse_ids(&many, 10);
    assert_eq!((list.len(), cut), (10, (size / 16 - 10) as u64));
    let groups = "G:;".repeat(size / 3);
    let (list, cut) = parse_mailboxes(&groups, 5);
    assert_eq!((list.len(), cut), (5, (size / 3 - 5) as u64));
    assert_eq!(parse_date(&"(".repeat(size)).rfc3339, None);
}

// Fix round 1.

#[test]
fn bare_message_id_is_kept() {
    // Plan decision 2: without brackets the trimmed value is the id (comments dropped).
    let env = envelope("From: a@example.org\nMessage-ID: abc@example.net (a comment)\n");
    assert_eq!(env.message_id.as_deref(), Some("abc@example.net"));
    // `<>` first is no Message-ID, even with an id after it.
    let env = envelope("From: a@example.org\nMessage-ID: <> <x@example.net>\n");
    assert_eq!(env.message_id, None);
    let env = envelope("From: a@example.org\nMessage-ID: (only a comment)\n");
    assert_eq!(env.message_id, None);
    // A bracket opened inside a bracket is never one merged id.
    let env = envelope("From: a@example.org\nMessage-ID: <a@example.com <b@example.net>\n");
    assert_eq!(env.message_id, None);
    // In-Reply-To and References still skip unbracketed text.
    let env = envelope("From: a@example.org\nIn-Reply-To: abc@example.net\n");
    assert!(env.in_reply_to.is_empty());
}

#[test]
fn nested_bracket_is_not_a_merged_id() {
    assert_eq!(
        parse_ids("<a@example.com <b@example.net>", usize::MAX),
        (ids(&["b@example.net"]), 0)
    );
}

#[test]
fn words_without_dots_are_not_joined_into_an_address() {
    for raw in [
        "John a@b.example",
        "John Doe john@example.com",
        "user@example.com Smith",
        "foo bar@x.example",
        "pete(comment)x@example.com",
    ] {
        assert_eq!(
            parse_mailboxes(raw, usize::MAX).0,
            vec![mailbox(Some(raw), None, None)],
            "{raw}"
        );
    }
    // CFWS around dots is the obsolete local part and domain: kept, joined.
    assert_eq!(
        parse_mailboxes("a . b@x . example", usize::MAX).0,
        vec![mailbox(None, Some("a.b@x.example"), None)]
    );
}

#[test]
fn text_after_an_angle_addr_is_kept_as_unread() {
    for raw in [
        "<a@example.com> \"x\"",
        "<a@example.com> [x]",
        "<a@example.com> x",
    ] {
        assert_eq!(
            parse_mailboxes(raw, usize::MAX).0,
            vec![mailbox(Some(raw), None, None)],
            "{raw}"
        );
    }
}

/// A field that gives no entry (only a comment, as in RFC 2049 Appendix A, or only words that
/// are no address) keeps its text as one unread item, so the field is never lost. Empty items
/// and an empty group stay nothing.
#[test]
fn field_with_no_entry_keeps_its_text() {
    assert_eq!(
        parse_mailboxes("(mailbox in US-ASCII)", usize::MAX),
        (vec![mailbox(Some("(mailbox in US-ASCII)"), None, None)], 0)
    );
    assert_eq!(
        parse_mailboxes("  (a) (b)  ", usize::MAX),
        (vec![mailbox(Some("(a) (b)"), None, None)], 0)
    );
    // The cap still holds.
    assert_eq!(parse_mailboxes("(only a comment)", 0), (vec![], 1));
    // Empty items and white space hold nothing.
    assert_eq!(parse_mailboxes(" , ,", usize::MAX), (vec![], 0));
    assert_eq!(parse_mailboxes("  ", usize::MAX), (vec![], 0));
}

#[test]
fn group_without_a_name_has_no_group() {
    assert_eq!(
        parse_mailboxes(": a@example.com;", usize::MAX).0,
        vec![mailbox(None, Some("a@example.com"), None)]
    );
    // An empty group without a name holds nothing to keep.
    assert_eq!(parse_mailboxes(" (c) :;", usize::MAX), (vec![], 0));
}

#[test]
fn received_is_split_outside_comments() {
    let env = envelope(
        "Received: from a.example (b; c) by d.example; Wed, 2 Dec 2026 08:30:00 +0000 (UTC; x)\n\
         From: a@example.org\n",
    );
    assert_eq!(
        env.delivered,
        Some(date(
            "2026-12-02T08:30:00+00:00",
            1_796_200_200,
            "Wed, 2 Dec 2026 08:30:00 +0000 (UTC; x)"
        ))
    );
    let env = envelope("Received: from a (b; c) by d\nFrom: a@example.org\n");
    assert_eq!(env.delivered, None);
}

#[test]
fn leap_second_only_at_the_end_of_a_day_and_utc_zone() {
    assert_eq!(
        parse_date("Mon, 1 Jan 2024 10:00:60 +0200").utc_seconds,
        None
    );
    // 2016-12-31T23:59:60Z, the last leap second; the instant counts it as the next second.
    assert_eq!(
        parse_date("Sat, 31 Dec 2016 23:59:60 +0000"),
        date(
            "2016-12-31T23:59:60+00:00",
            1_483_228_800,
            "Sat, 31 Dec 2016 23:59:60 +0000"
        )
    );
    assert_eq!(
        parse_date("Mon, 1 Jan 2024 10:00:00 UTC"),
        date(
            "2024-01-01T10:00:00+00:00",
            1_704_103_200,
            "Mon, 1 Jan 2024 10:00:00 UTC"
        )
    );
}

/// Parses a message written with `\n` line ends, sent with CRLF as on the wire.
fn message(text: &str, caps: &Caps) -> Message {
    parse(text.replace('\n', "\r\n").as_bytes(), caps).expect("a mail message")
}

fn part<'m>(message: &'m Message, id: &str) -> &'m Part {
    message
        .parts
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no part {id}"))
}

fn roles(message: &Message) -> Vec<(&str, PartRole)> {
    message
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.role))
        .collect()
}

#[test]
fn part_roles_follow_rfc8621() {
    let mixed = message(
        r#"From: a@example.com
Subject: Roles
MIME-Version: 1.0
Content-Type: multipart/mixed; boundary="mixed"

--mixed
Content-Type: multipart/alternative; boundary="alt"

--alt
Content-Type: text/plain; charset=utf-8

Hello.
--alt
Content-Type: text/html; charset=utf-8

<p>Hello.</p>
--alt--
--mixed
Content-Type: application/pdf; name="report.pdf"
Content-Disposition: ATTACHMENT; filename="report.pdf"
Content-Transfer-Encoding: base64

JVBERi0=
--mixed--
"#,
        &Caps::default(),
    );
    assert_eq!(
        roles(&mixed),
        vec![
            ("1.1", PartRole::TextBody),
            ("1.2", PartRole::HtmlBody),
            ("2", PartRole::Attachment),
        ]
    );
    let pdf = part(&mixed, "2");
    assert_eq!(pdf.disposition.as_deref(), Some("attachment"));
    assert_eq!(pdf.filename.as_deref(), Some("report.pdf"));
    let names: Vec<&str> = pdf.headers.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Content-Type",
            "Content-Disposition",
            "Content-Transfer-Encoding"
        ]
    );
    assert_eq!(pdf.headers[2].1, "base64");
    let text = part(&mixed, "1.1");
    assert_eq!(text.disposition, None);
    assert_eq!(text.filename, None);
    assert_eq!(
        text.headers,
        vec![(
            "Content-Type".to_string(),
            "text/plain; charset=utf-8".to_string()
        )]
    );

    // A lone HTML body is the HTML body; no text part is made up for it.
    let lone = message(
        "From: a@example.com
Content-Type: text/html; charset=utf-8

<p>Only HTML.</p>
",
        &Caps::default(),
    );
    assert_eq!(roles(&lone), vec![("1", PartRole::HtmlBody)]);

    // An alternative with only a text version: the text part stands in for the missing HTML
    // one; it is listed once, as itself.
    let text_only = message(
        r#"From: a@example.com
Content-Type: multipart/alternative; boundary="alt"

--alt
Content-Type: text/plain

Only text.
--alt--
"#,
        &Caps::default(),
    );
    assert_eq!(roles(&text_only), vec![("1", PartRole::Copied)]);
}

#[test]
fn rfc2231_filename_is_joined_and_decoded() {
    let mail = message(
        r#"From: a@example.com
Content-Type: multipart/mixed; boundary="b"

--b
Content-Type: application/pdf
Content-Disposition: attachment;
 filename*0*=utf-8''Pr%C3%BCfbericht%20;
 filename*1*=M%C3%A4rz.pdf

x
--b
Content-Type: application/pdf; name="=?utf-8?Q?Gr=C3=BC=C3=9Fe.pdf?="

y
--b
Content-Type: application/pdf; name="fallback.pdf"
Content-Disposition: attachment; filename="chosen.pdf"

z
--b--
"#,
        &Caps::default(),
    );
    assert_eq!(
        part(&mail, "1").filename.as_deref(),
        Some("Prüfbericht März.pdf")
    );
    // No Content-Disposition: the Content-Type `name`, encoded word decoded.
    assert_eq!(part(&mail, "2").filename.as_deref(), Some("Grüße.pdf"));
    assert_eq!(part(&mail, "2").disposition, None);
    // The Content-Disposition `filename` wins over the Content-Type `name`.
    assert_eq!(part(&mail, "3").filename.as_deref(), Some("chosen.pdf"));
}

#[test]
fn nested_message_parts_name_their_message() {
    let mail = message(
        r#"From: a@example.com
Subject: Fwd: Inner
Content-Type: multipart/mixed; boundary="outer"

--outer
Content-Type: text/plain

See below.
--outer
Content-Type: message/rfc822

From: b@example.net
Subject: Inner
Content-Type: multipart/alternative; boundary="inner"

--inner
Content-Type: text/plain

Inner text.
--inner
Content-Type: text/html

<p>Inner text.</p>
--inner--
--outer
Content-Type: message/rfc822

From: c@example.net
Subject: Single

Single part.
--outer--
"#,
        &Caps::default(),
    );
    let in_message: Vec<(&str, Option<&str>)> = mail
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.in_message.as_deref()))
        .collect();
    assert_eq!(
        in_message,
        vec![
            ("1", None),
            ("2", None),
            ("2.1", Some("2")),
            ("2.2", Some("2")),
            ("3", None),
            ("3.1", Some("3")),
        ]
    );
    // Roles are relative to each part's own message: the forwarded mail is an attachment of
    // the outer one, its parts are the bodies of the inner one.
    assert_eq!(
        roles(&mail),
        vec![
            ("1", PartRole::TextBody),
            ("2", PartRole::Attachment),
            ("2.1", PartRole::TextBody),
            ("2.2", PartRole::HtmlBody),
            ("3", PartRole::Attachment),
            ("3.1", PartRole::TextBody),
        ]
    );
    // The nested envelope is read by parsing the part's bytes again.
    let inner = parse(
        part(&mail, "2").bytes().expect("the nested message"),
        &Caps::default(),
    )
    .expect("a mail message");
    assert_eq!(inner.envelope.subject.as_deref(), Some("Inner"));
    assert_eq!(
        part(&mail, "3.1").headers.first().map(|(n, _)| n.as_str()),
        Some("From")
    );
}

#[test]
fn iso_2022_jp_name_decodes() {
    // "日本語" in ISO-2022-JP is 1b2442467c4b5c386c1b2842 (Python's iso2022_jp codec);
    // base64 GyRCRnxLXDhsGyhC.
    let mail = message(
        r#"From: a@example.com
Subject: =?ISO-2022-JP?B?GyRCRnxLXDhsGyhC?=
Content-Type: multipart/mixed; boundary="b"

--b
Content-Type: application/pdf; name="=?ISO-2022-JP?B?GyRCRnxLXDhsGyhC?="

x
--b
Content-Type: application/pdf
Content-Disposition: attachment; filename*=iso-2022-jp''%1B%24BF%7CK%5C8l%1B%28B

y
--b--
"#,
        &Caps::default(),
    );
    assert_eq!(mail.envelope.subject.as_deref(), Some("日本語"));
    assert_eq!(part(&mail, "1").filename.as_deref(), Some("日本語"));
    assert_eq!(part(&mail, "2").filename.as_deref(), Some("日本語"));
}

/// A message whose References field has `count` ids.
fn references(count: usize) -> String {
    let list: Vec<String> = (0..count).map(|i| format!("<{i}@example.com>")).collect();
    format!(
        "From: a@example.com\nReferences: {}\nSubject: Ids\n\nBody.\n",
        list.join("\n ")
    )
}

#[test]
fn list_cap_default_is_1000() {
    let caps = Caps::default();
    assert_eq!(caps.max_list_items, 1_000);
    let over = message(&references(1_001), &caps);
    assert_eq!(over.envelope.references.len(), 1_000);
    assert_eq!(over.envelope.references[999], "999@example.com");
    assert_eq!(
        over.problems,
        vec![Problem::ListCut {
            field: "References".to_string(),
            more: 1
        }]
    );
    let at = message(&references(1_000), &caps);
    assert_eq!(at.envelope.references.len(), 1_000);
    assert_eq!(at.problems, vec![]);
}

#[test]
fn list_cap_moves_both_ways() {
    let caps = Caps {
        max_list_items: 3,
        ..Caps::default()
    };
    let four = message(&references(4), &caps);
    assert_eq!(
        four.envelope.references,
        ids(&["0@example.com", "1@example.com", "2@example.com"])
    );
    assert_eq!(
        four.problems,
        vec![Problem::ListCut {
            field: "References".to_string(),
            more: 1
        }]
    );
    let three = message(&references(3), &caps);
    assert_eq!(three.envelope.references.len(), 3);
    assert_eq!(three.problems, vec![]);

    // Address fields are cut by the same cap, each named by its field.
    let addresses = message(
        "From: a@example.com
To: b@example.com, c@example.com, d@example.com, e@example.com, f@example.com
Cc: g@example.com, h@example.com, i@example.com

Body.
",
        &caps,
    );
    assert_eq!(addresses.envelope.to.len(), 3);
    assert_eq!(addresses.envelope.cc.len(), 3);
    assert_eq!(
        addresses.problems,
        vec![Problem::ListCut {
            field: "To".to_string(),
            more: 2
        }]
    );
}

fn unknown(part: &str, field: &str, label: &str) -> Problem {
    Problem::UnknownCharset {
        part: part.to_string(),
        field: field.to_string(),
        label: label.to_string(),
    }
}

#[test]
fn unknown_charsets_are_named() {
    let mail = message(
        r#"From: =?x-bogus?Q?J=F6rg?= <j@example.com>
To: a@example.net
Subject: =?unknown-8bit?Q?Gr=FC=DFe?=
Content-Type: multipart/mixed; boundary="b"

--b
Content-Type: application/pdf
Content-Disposition: attachment; filename*=x-bogus''%E9t%E9.pdf

x
--b
Content-Type: application/pdf; name="=?x-made-up?Q?=C3=A9t=C3=A9.pdf?="

y
--b
Content-Type: application/pdf; name="=?iso-8859-1?Q?=E9t=E9.pdf?="

z
--b--
"#,
        &Caps::default(),
    );
    // The text is read with replacement characters (or as UTF-8) and marked, never guessed.
    assert_eq!(
        mail.envelope.subject.as_deref(),
        Some("Gr\u{FFFD}\u{FFFD}e")
    );
    assert_eq!(mail.envelope.from[0].name.as_deref(), Some("J\u{FFFD}rg"));
    assert_eq!(
        part(&mail, "1").filename.as_deref(),
        Some("\u{FFFD}t\u{FFFD}.pdf")
    );
    // An unknown label over bytes that happen to be UTF-8: the text looks right, but it is
    // not known to be, so it is marked too.
    assert_eq!(part(&mail, "2").filename.as_deref(), Some("été.pdf"));
    // A known label decodes and raises nothing.
    assert_eq!(part(&mail, "3").filename.as_deref(), Some("été.pdf"));
    assert_eq!(
        mail.problems,
        vec![
            unknown("0", "From", "x-bogus"),
            unknown("0", "Subject", "unknown-8bit"),
            unknown("1", "Content-Disposition", "x-bogus"),
            unknown("2", "Content-Type", "x-made-up"),
        ]
    );
}

#[test]
fn replacement_charsets_keep_the_raw_text() {
    // WHATWG maps ISO-2022-KR and HZ-GB-2312 to the replacement encoding: decoded, the whole
    // word would become one U+FFFD. The text as written is kept instead, and marked.
    let mail = message(
        r#"From: =?iso-2022-kr?Q?Kim?= <k@example.com>
Subject: =?iso-2022-kr?Q?Hello?= there
Content-Type: multipart/mixed; boundary="b"

--b
Content-Type: application/pdf; name="=?iso-2022-kr?Q?abc.pdf?="

x
--b
Content-Type: application/pdf
Content-Disposition: attachment; filename*0*=hz-gb-2312''abc; filename*1*=.pdf

y
--b--
"#,
        &Caps::default(),
    );
    assert_eq!(
        mail.envelope.subject.as_deref(),
        Some("=?iso-2022-kr?Q?Hello?= there")
    );
    assert_eq!(
        mail.header("Subject"),
        Some("=?iso-2022-kr?Q?Hello?= there")
    );
    assert_eq!(
        mail.envelope.from[0].name.as_deref(),
        Some("=?iso-2022-kr?Q?Kim?=")
    );
    let one = part(&mail, "1");
    assert_eq!(one.filename.as_deref(), Some("=?iso-2022-kr?Q?abc.pdf?="));
    assert_eq!(
        one.params,
        vec![("name".to_string(), "=?iso-2022-kr?Q?abc.pdf?=".to_string())]
    );
    assert_eq!(
        part(&mail, "2").filename.as_deref(),
        Some("hz-gb-2312''abc.pdf")
    );
    assert_eq!(
        mail.problems,
        vec![
            unknown("0", "From", "iso-2022-kr"),
            unknown("0", "Subject", "iso-2022-kr"),
            unknown("1", "Content-Type", "iso-2022-kr"),
            unknown("2", "Content-Disposition", "hz-gb-2312"),
        ]
    );
}

#[test]
fn part_role_shapes_are_pinned() {
    let mail = message(
        r#"From: a@example.com
Content-Type: multipart/mixed; boundary="mixed"

--mixed

No Content-Type: plain text.
--mixed
Content-Type: text/plain; name="notes.txt"
Content-Disposition: attachment; filename="notes.txt"

Notes.
--mixed
Content-Type: image/jpeg
Content-Disposition: inline; filename="photo.jpg"

jpeg
--mixed
Content-Type: image/jpeg
Content-ID: <pic@example.com>

jpeg
--mixed
Content-Type: application/octet-stream
Content-Disposition: attachment; filename="../../x"

x
--mixed
Content-Type: multipart/related; boundary="rel"

--rel
Content-Type: text/html

<img src="cid:a@example.com"><img src="cid:b@example.com">
--rel
Content-Type: image/png
Content-ID: <a@example.com>

png
--rel
Content-Type: image/png
Content-ID: <b@example.com>
Content-Disposition: inline; filename="b.png"

png
--rel--
--mixed--
"#,
        &Caps::default(),
    );
    assert_eq!(
        roles(&mail),
        vec![
            ("1", PartRole::TextBody),
            ("2", PartRole::Attachment),
            ("3", PartRole::MediaBody),
            ("4", PartRole::MediaBody),
            ("5", PartRole::Attachment),
            ("6.1", PartRole::HtmlBody),
            // RFC 8621 section 4.1.4: only the first part of a related is in the body; the
            // pictures its HTML refers to by `cid:` are attachments, whatever their
            // disposition.
            ("6.2", PartRole::Attachment),
            ("6.3", PartRole::Attachment),
        ]
    );
    let bare = part(&mail, "1");
    assert_eq!(bare.media_type, "text/plain");
    assert!(bare.headers.is_empty());
    assert_eq!(part(&mail, "2").filename.as_deref(), Some("notes.txt"));
    assert_eq!(part(&mail, "3").filename.as_deref(), Some("photo.jpg"));
    assert_eq!(part(&mail, "3").disposition.as_deref(), Some("inline"));
    assert_eq!(part(&mail, "4").filename, None);
    assert_eq!(
        part(&mail, "4").content_id.as_deref(),
        Some("pic@example.com")
    );
    // A file name is text: a path in it is kept as written, never used as a path here.
    assert_eq!(part(&mail, "5").filename.as_deref(), Some("../../x"));
}

#[test]
fn forwarded_message_with_its_own_attachments() {
    let mail = message(
        r#"From: a@example.com
Content-Type: multipart/mixed; boundary="outer"

--outer
Content-Type: text/plain

See the forward.
--outer
Content-Type: message/rfc822

From: b@example.net
Subject: Inner
Content-Type: multipart/mixed; boundary="inner"

--inner
Content-Type: text/plain

Inner text.
--inner
Content-Type: application/pdf; name="inner.pdf"
Content-Disposition: attachment; filename="inner.pdf"

pdf
--inner
Content-Type: message/rfc822

From: c@example.net
Subject: Deepest

Deepest text.
--inner--
--outer--
"#,
        &Caps::default(),
    );
    let shape: Vec<(&str, PartRole, Option<&str>)> = mail
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.role, p.in_message.as_deref()))
        .collect();
    assert_eq!(
        shape,
        vec![
            ("1", PartRole::TextBody, None),
            ("2", PartRole::Attachment, None),
            ("2.1", PartRole::TextBody, Some("2")),
            ("2.2", PartRole::Attachment, Some("2")),
            ("2.3", PartRole::Attachment, Some("2")),
            ("2.3.1", PartRole::TextBody, Some("2.3")),
        ]
    );
    assert_eq!(part(&mail, "2.2").filename.as_deref(), Some("inner.pdf"));
}

#[test]
fn parts_name_the_multipart_they_are_in() {
    let mail = message(
        r#"From: a@example.com
Content-Type: multipart/mixed; boundary="outer"

--outer
Content-Type: text/plain

See below.
--outer
Content-Type: multipart/encrypted; boundary="enc"; protocol="application/x-other"

--enc
Content-Type: application/x-other

control
--enc
Content-Type: application/octet-stream

cipher
--enc--
--outer
Content-Type: message/rfc822

From: c@example.net
Subject: Single

Single part.
--outer--
"#,
        &Caps::default(),
    );
    let parents: Vec<(&str, Option<&str>)> = mail
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.multipart.as_deref()))
        .collect();
    assert_eq!(
        parents,
        vec![
            ("1", Some("multipart/mixed")),
            ("2.1", Some("multipart/encrypted")),
            ("2.2", Some("multipart/encrypted")),
            ("3", Some("multipart/mixed")),
            ("3.1", None),
        ]
    );
    let single = message("From: a@example.com\n\nText.\n", &Caps::default());
    assert_eq!(single.parts[0].multipart, None);
}

#[test]
fn text_outside_the_parts_is_named() {
    let mail = |preamble: &str, inner_epilogue: &str, epilogue: &str| {
        message(
            &format!(
                "From: a@example.com
Content-Type: multipart/mixed; boundary=\"outer\"

{preamble}--outer
Content-Type: text/plain

Text.
--outer
Content-Type: message/rfc822

From: c@example.net
Content-Type: multipart/mixed; boundary=\"inner\"

--inner
Content-Type: text/plain

Inner.
--inner--
{inner_epilogue}
--outer--
{epilogue}"
            ),
            &Caps::default(),
        )
    };
    let outside = |m: &Message| -> Vec<Problem> {
        m.problems
            .iter()
            .filter(|p| {
                matches!(
                    p,
                    Problem::TextOutside { .. } | Problem::PreambleNote { .. }
                )
            })
            .cloned()
            .collect()
    };
    // Blank or whitespace only: nothing.
    assert_eq!(outside(&mail("", "", "")), vec![]);
    assert_eq!(outside(&mail(" \n\t\n", "  \n", "\n \n")), vec![]);
    // The usual note for readers without MIME (RFC 2046 section 5.1.1) is named too, so no
    // text goes without a word, but as a note: it is no damage.
    assert_eq!(
        outside(&mail(
            "This is a multi-part message in MIME format.\n",
            "",
            ""
        )),
        vec![Problem::PreambleNote {
            part: None,
            standard: true
        }]
    );
    // The same note with other white space and case, and without the hyphen: standard. A
    // note with one more word, or another sentence: not standard.
    for (note, standard) in [
        ("  this is a MULTI-PART message\n in MIME   format.\n", true),
        ("This is a multipart message in MIME format.\n", true),
        (
            "This is a multi-part message in MIME format. Thanks.\n",
            false,
        ),
        ("Please read this with a newer program.\n", false),
    ] {
        assert_eq!(
            outside(&mail(note, "", "")),
            vec![Problem::PreambleNote {
                part: None,
                standard
            }],
            "{note:?}"
        );
    }
    // A preamble that looks like damaged structure: a delimiter-like line, or a header field
    // at its start.
    for preamble in [
        "Note.\n--outr\nContent-Type: text/plain\n\nlost\n",
        "\nContent-Type: text/plain\n\nlost\n",
    ] {
        assert_eq!(
            outside(&mail(preamble, "", "")),
            vec![Problem::TextOutside {
                part: None,
                place: "preamble"
            }],
            "{preamble:?}"
        );
    }
    // A note with a header-like line later in it: a note, named once.
    assert_eq!(
        outside(&mail(
            "Read this with a MIME reader.\nNote: thanks\n",
            "",
            ""
        )),
        vec![Problem::PreambleNote {
            part: None,
            standard: false
        }]
    );
    // Text before the first delimiter and after the close delimiters.
    let named = outside(&mail(
        "--garbled\n",
        "--outX\nContent-Type: text/plain\n\nlost part\n",
        "trailing words\n",
    ));
    assert_eq!(
        named,
        vec![
            Problem::TextOutside {
                part: None,
                place: "preamble"
            },
            Problem::TextOutside {
                part: Some("2".into()),
                place: "epilogue"
            },
            Problem::TextOutside {
                part: None,
                place: "epilogue"
            },
        ]
    );
}

#[test]
fn a_part_whose_header_block_was_cut_says_so() {
    let caps = Caps {
        max_header_bytes: 200,
        ..Caps::default()
    };
    let mail = message(
        &format!(
            "From: a@example.com
Content-Type: multipart/mixed; boundary=\"b\"

--b
Content-Type: text/plain

Text.
--b
X-Pad: {}
Content-Type: application/octet-stream

data
--b--
",
            "p".repeat(300)
        ),
        &caps,
    );
    let cut: Vec<(&str, bool)> = mail
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.header_cut))
        .collect();
    assert_eq!(cut, vec![("1", false), ("2", true)]);
}
