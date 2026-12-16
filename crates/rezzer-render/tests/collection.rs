// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The overview of a collection level and the not-read pages: counted facts only.

use rezzer_render::{
    ChildRef, LABEL_NOT_FINISHED, LABEL_NOT_READ_THIS_RUN, LABELS, LIST_CAP, LevelFacts, MailChild,
    MailLevelFacts, NotReadLine, OVERVIEW_ITEMS, ROW_REMOVED_NOT_MOVED, ThreadFacts, ThreadMail,
    estimate_tokens, render_level_overview, render_not_read, render_thread_overview,
};

const AT: &str = "2026-01-01T00:00:00Z";

fn unit(name: &str, size: u64) -> ChildRef {
    ChildRef {
        name: name.to_string(),
        href: format!("{name}.md"),
        kind: "unit",
        size,
        date: Some("2024-05-06".to_string()),
        losses: 1,
        mail: None,
    }
}

fn facts() -> LevelFacts {
    LevelFacts {
        address: "src/specs".to_string(),
        title: "specs".to_string(),
        resource: "src/specs".to_string(),
        units: 3,
        levels: 1,
        total_size: 600,
        losses: 2,
        not_read: 2,
        not_read_href: Some("../_not-read.md".to_string()),
        by_format: vec![("pdf".to_string(), 2), ("text".to_string(), 1)],
        first_date: Some("2020-01-02".to_string()),
        last_date: Some("2024-05-06".to_string()),
        largest: vec![
            unit("pump.pdf", 300),
            unit("deep/valve.pdf", 200),
            unit("notes.txt", 100),
        ],
        largest_total: 3,
        newest: Some(unit("pump.pdf", 300)),
        oldest: Some(unit("deep/valve.pdf", 200)),
        children: vec![
            ChildRef {
                name: "deep".to_string(),
                href: "deep/_overview.md".to_string(),
                kind: "level",
                size: 200,
                date: Some("2020-01-02".to_string()),
                losses: 0,
                mail: None,
            },
            unit("notes.txt", 100),
            unit("pump.pdf", 300),
        ],
        children_total: 3,
        pages: 1,
        removed: 0,
        contents_unknown: false,
        mail: None,
    }
}

/// The keys of the leading frontmatter block, in order.
fn keys(md: &str) -> Vec<String> {
    let body = md.strip_prefix("---\n").expect("frontmatter");
    let end = body.find("\n---\n").expect("closing line");
    body[..end]
        .lines()
        .filter_map(|l| l.split_once(':').map(|(k, _)| k.to_string()))
        .collect()
}

fn assert_key_order(md: &str, want: &[&str]) {
    let got = keys(md);
    let positions: Vec<usize> = want
        .iter()
        .map(|k| {
            got.iter()
                .position(|g| g == k)
                .unwrap_or_else(|| panic!("no key {k} in {got:?}"))
        })
        .collect();
    assert!(
        positions.windows(2).all(|w| w[0] < w[1]),
        "{got:?} against {want:?}"
    );
    // The listed keys come first, in this order.
    assert_eq!(&got[..want.len()], want, "{got:?}");
}

/// The body after the frontmatter.
fn body(md: &str) -> &str {
    let rest = md.strip_prefix("---\n").unwrap();
    let end = rest.find("\n---\n").unwrap();
    &rest[end + 5..]
}

/// Whether `line` is `template` with each `{n}`/`{m}` a number and `{address}` some text.
fn matches_template(line: &str, template: &str) -> bool {
    fn go(line: &str, t: &str) -> bool {
        if t.is_empty() {
            return line.is_empty();
        }
        for hole in ["{n}", "{m}"] {
            if let Some(rest) = t.strip_prefix(hole) {
                let digits = line.chars().take_while(char::is_ascii_digit).count();
                return digits > 0 && go(&line[digits..], rest);
            }
        }
        if let Some(rest) = t
            .strip_prefix("{address}")
            .or_else(|| t.strip_prefix("{command}"))
        {
            return (1..=line.len())
                .filter(|&i| line.is_char_boundary(i))
                .any(|i| go(&line[i..], rest));
        }
        let c = t.chars().next().unwrap();
        line.starts_with(c) && go(&line[c.len_utf8()..], &t[c.len_utf8()..])
    }
    go(line, template)
}

#[test]
fn overview_frontmatter_is_okf_then_rezzer_keys() {
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    assert!(
        md.starts_with("---\ntype: source\ntitle: \"Overview of specs\"\ndescription: "),
        "{md}"
    );
    assert_key_order(
        &md,
        &[
            "type",
            "title",
            "description",
            "resource",
            "tags",
            "generated",
            "status",
            "address",
            "units",
            "levels",
            "losses",
            "not_read",
        ],
    );
    assert!(!md.contains("permalink:"));
    assert!(!md.contains("recorded_at:"));
    assert!(!md.contains("verified:"));
    assert!(md.contains("\ngenerated: { by: rezzer/0.2.0, at: 2026-01-01T00:00:00Z }\n"));
    assert!(md.contains("\naddress: \"src/specs\"\n"));
}

#[test]
fn values_from_files_are_quoted_and_escaped() {
    let mut f = facts();
    f.title = "a\"b\nc".to_string();
    f.address = "src/x\"y".to_string();
    f.resource = "src/x\"y".to_string();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("title: \"Overview of a\\\"b\\nc\"\n"), "{md}");
    assert!(md.contains("address: \"src/x\\\"y\"\n"), "{md}");
    assert!(md.contains("resource: \"src/x\\\"y\"\n"), "{md}");
    // The title in the body stays on one line.
    assert!(body(&md).contains("\n# Overview of a\"b c\n"), "{md}");
}

#[test]
fn lists_are_capped_at_20_with_a_count() {
    let formats = |n: usize| -> Vec<(String, u64)> {
        (0..n)
            .map(|i| (format!("f{i:02}"), 100 - i as u64))
            .collect()
    };
    let rows = |md: &str| md.lines().filter(|l| l.starts_with("| f")).count();
    let mut f = facts();
    f.by_format = formats(25);
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert_eq!(rows(&md), 20, "{md}");
    assert!(md.lines().any(|l| l == "and 5 more"), "{md}");
    f.by_format = formats(20);
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert_eq!(rows(&md), 20);
    assert!(!md.lines().any(|l| l.starts_with("and ")), "{md}");
    // The largest list counts the units it leaves out (each mail once: `largest_total`).
    f.units = 30;
    f.largest_total = 30;
    f.largest = (0..20)
        .map(|i| unit(&format!("u{i:02}"), 1000 - i))
        .collect();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.lines().any(|l| l == "and 10 more"), "{md}");
}

#[test]
fn every_count_links_to_where_it_is_checked() {
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    let b = body(&md);
    assert!(b.contains("| Not read | [2](../_not-read.md) |"), "{b}");
    assert!(b.contains("[deep](deep/_overview.md)"), "{b}");
    assert!(b.contains("[notes.txt](notes.txt.md)"), "{b}");
    assert!(b.contains("[pump.pdf](pump.pdf.md)"), "{b}");
    // Every link is relative.
    for (i, _) in b.match_indices("](") {
        let rest = &b[i + 2..];
        assert!(
            !rest.starts_with('/') && !rest.starts_with("rezzer:"),
            "{rest}"
        );
    }
    // No not-read count: no link.
    let mut f = facts();
    f.not_read = 0;
    f.not_read_href = None;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(!md.contains("_not-read.md"), "{md}");
    assert!(md.contains("| Not read | 0 |"), "{md}");
}

#[test]
fn overview_is_not_prose() {
    let mut f = facts();
    f.by_format = (0..25).map(|i| (format!("f{i}"), 1)).collect();
    f.children_total = 250;
    f.pages = 3;
    f.units = 40;
    f.largest = (0..20).map(|i| unit(&format!("u{i}"), 50)).collect();
    for finished in [true, false] {
        let md = render_level_overview(&f, finished, AT, "0.2.0");
        check_not_prose(body(&md));
    }
    let mut empty = facts();
    empty.by_format.clear();
    empty.largest.clear();
    empty.children.clear();
    empty.children_total = 0;
    empty.pages = 0;
    empty.newest = None;
    empty.oldest = None;
    empty.first_date = None;
    empty.last_date = None;
    empty.not_read = 0;
    empty.not_read_href = None;
    check_not_prose(body(&render_level_overview(&empty, true, AT, "0.2.0")));
}

fn check_not_prose(b: &str) {
    for line in b.lines() {
        let structural = line.is_empty()
            || line.starts_with('#')
            || (line.starts_with("| ") && line.ends_with(" |"))
            || (line.starts_with('[') && line.ends_with(')') && line.contains("]("));
        let labelled = LABELS.iter().any(|t| matches_template(line, t));
        assert!(structural || labelled, "prose line: {line:?}\n{b}");
    }
}

#[test]
fn the_contents_show_the_first_50_children_and_name_the_list_command() {
    // Q15: the overview shows OVERVIEW_ITEMS children (50, see the worst-case test), the rest
    // is one `rezzer list` away.
    assert_eq!(OVERVIEW_ITEMS, 50);
    let rows = |md: &str| md.lines().filter(|l| l.starts_with("| [c")).count();
    let mut f = facts();
    f.children = (0..100).map(|i| unit(&format!("c{i:03}"), 1)).collect();
    f.children_total = 101;
    f.pages = 2;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert_eq!(rows(&md), 50, "{md}");
    assert!(
        md.lines()
            .any(|l| l == "and 51 more; `rezzer list <DIR> src/specs`"),
        "{md}"
    );
    assert!(md.contains("\npages: 2\n"), "{md}");
    f.children.truncate(50);
    f.children_total = 50;
    f.pages = 1;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert_eq!(rows(&md), 50, "{md}");
    assert!(!md.contains("rezzer list"), "{md}");
}

#[test]
fn an_unfinished_overview_starts_with_its_label() {
    let md = render_level_overview(&facts(), false, AT, "0.2.0");
    let first = body(&md).lines().find(|l| !l.is_empty()).unwrap();
    assert_eq!(first, LABEL_NOT_FINISHED);
    assert!(md.contains("\nrun_finished: false\n"), "{md}");
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    assert!(!md.contains(LABEL_NOT_FINISHED));
    assert!(md.contains("\nrun_finished: true\n"), "{md}");
}

/// Names of 120 bytes with characters the escapers expand.
fn worst_name(i: usize) -> String {
    let base = format!("{i:03}_(x)%[y]");
    let mut n = format!("{base}{}", "a_".repeat(60));
    n.truncate(120);
    n
}

/// The overview at its largest: every count long, every list full, names of 120 bytes.
fn worst_case() -> LevelFacts {
    let name = worst_name;
    let deep = |i: usize| format!("{}/{}/{}", name(i), name(i + 1), name(i + 2));
    let child = |n: String| ChildRef {
        href: format!("{n}.md"),
        name: n.rsplit('/').next().unwrap().to_string(),
        kind: "unit",
        size: 123_456_789_012,
        date: Some("2024-05-06".to_string()),
        losses: 12_345,
        mail: None,
    };
    LevelFacts {
        address: format!("src/{}", name(999)),
        title: name(999),
        resource: format!("src/{}", name(999)),
        units: 1_000_000,
        levels: 100_000,
        total_size: 123_456_789_012_345,
        losses: 1_000_000,
        not_read: 1_000_000,
        not_read_href: Some("../_not-read.md".to_string()),
        by_format: (0..25)
            .map(|i| (format!("format_{i}"), 1_000_000))
            .collect(),
        first_date: Some("2000-01-01".to_string()),
        last_date: Some("2026-01-01".to_string()),
        largest: (0..20).map(|i| child(deep(i))).collect(),
        largest_total: 1_000_000,
        newest: Some(child(deep(1))),
        oldest: Some(child(deep(2))),
        children: (0..100).map(|i| child(name(i))).collect(),
        children_total: 1_000_000,
        pages: 10_000,
        removed: 1_000_000,
        contents_unknown: true,
        mail: None,
    }
}

#[test]
fn a_worst_case_overview_fits_the_part_size() {
    let f = worst_case();
    assert!(f.children.iter().all(|c| c.name.len() == 120));
    assert!(f.largest.iter().all(|c| c.href.len() > 360));
    let md = render_level_overview(&f, false, AT, "0.2.0");
    let tokens = estimate_tokens(&md);
    assert!(tokens < 10_000, "{tokens}");
    // The other way: with the first page of 100 children (spec section 6) the same overview
    // passes the budget, which is why OVERVIEW_ITEMS is 50 (Q15).
    let mut none = f.clone();
    none.children.clear();
    let row = (tokens - estimate_tokens(&render_level_overview(&none, false, AT, "0.2.0")))
        / OVERVIEW_ITEMS;
    assert!(
        tokens + row * (100 - OVERVIEW_ITEMS) >= 10_000,
        "{tokens} {row}"
    );
}

fn line(i: usize) -> NotReadLine {
    NotReadLine {
        address: format!("src/sub{i}"),
        source: format!("src/sub{i}/.hidden{i}"),
        what: "file".to_string(),
        why: "hidden, not read; use --include-hidden".to_string(),
    }
}

#[test]
fn a_not_read_page_has_its_own_frontmatter_and_links_the_next() {
    let lines: Vec<NotReadLine> = (0..3).map(line).collect();
    let md = render_not_read(&lines, 1, 2, "src", AT, "0.2.0");
    assert!(
        md.starts_with("---\ntype: source\ntitle: \"Not read in src\"\n"),
        "{md}"
    );
    assert_key_order(
        &md,
        &[
            "type",
            "title",
            "description",
            "resource",
            "tags",
            "generated",
            "status",
            "page",
            "pages",
            "entries",
        ],
    );
    assert!(md.contains("[Next page](_not-read-2.md)"), "{md}");
    assert!(!md.contains("Previous page"), "{md}");
    for l in &lines {
        assert!(
            md.contains(&format!("| src/sub{}", &l.address[7..])),
            "{md}"
        );
    }
    check_not_prose(body(&md));
    let md = render_not_read(&lines, 2, 2, "src", AT, "0.2.0");
    assert!(
        md.contains("title: \"Not read in src, page 2 of 2\"\n"),
        "{md}"
    );
    assert!(md.contains("[Previous page](_not-read.md)"), "{md}");
    assert!(!md.contains("Next page"), "{md}");
    check_not_prose(body(&md));
}

#[test]
fn not_read_cells_are_escaped() {
    let l = NotReadLine {
        address: "src/a|b".to_string(),
        source: "src/a|b\nx".to_string(),
        what: "file".to_string(),
        why: "bad | pipe".to_string(),
    };
    let md = render_not_read(&[l], 1, 1, "s\"rc", AT, "0.2.0");
    let row = md.lines().find(|l| l.contains("pipe")).unwrap();
    assert_eq!(row.matches(" | ").count(), 3, "{row}");
    assert!(md.contains("title: \"Not read in s\\\"rc\"\n"), "{md}");
}

#[test]
fn the_list_command_is_a_code_span_that_copies_exactly() {
    let mut f = facts();
    f.address = "src/a`b\\c_d".to_string();
    f.children_total = 101;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(
        md.lines()
            .any(|l| l == "and 98 more; ``rezzer list <DIR> src/a`b\\c_d``"),
        "{md}"
    );
    // A backtick at the end: spaces keep it off the fence.
    f.address = "src/x``".to_string();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(
        md.lines()
            .any(|l| l == "and 98 more; ``` rezzer list <DIR> src/x`` ```"),
        "{md}"
    );
    check_not_prose(body(&md));
}

#[test]
fn removed_units_not_moved_yet_are_counted_and_linked() {
    let mut f = facts();
    f.removed = 2;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(
        md.contains(&format!(
            "| {ROW_REMOVED_NOT_MOVED} | [2](../_not-read.md) |"
        )),
        "{md}"
    );
    assert!(md.contains("\nremoved_not_moved: 2\n"), "{md}");
    f.removed = 0;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(
        md.contains(&format!("| {ROW_REMOVED_NOT_MOVED} | 0 |")),
        "{md}"
    );
}

#[test]
fn the_losses_count_stays_plain() {
    // Losses are inside units that were read: each unit's file and the children list name
    // them, the not-read page does not, so the count links nowhere.
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    assert!(md.contains("| Losses | 2 |"), "{md}");
    assert!(md.contains("| Not read | [2](../_not-read.md) |"), "{md}");
}

#[test]
fn an_overview_of_an_unread_folder_says_its_counts_are_old() {
    let mut f = facts();
    f.contents_unknown = true;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    let lines: Vec<&str> = body(&md).lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines[0], LABEL_NOT_READ_THIS_RUN);
    assert!(md.contains("\ncontents_read: false\n"), "{md}");
    check_not_prose(body(&md));
    // With an unfinished run both labels stand, the unfinished one first.
    let md = render_level_overview(&f, false, AT, "0.2.0");
    let lines: Vec<&str> = body(&md).lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines[..2], [LABEL_NOT_FINISHED, LABEL_NOT_READ_THIS_RUN]);
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    assert!(!md.contains(LABEL_NOT_READ_THIS_RUN));
    assert!(md.contains("\ncontents_read: true\n"), "{md}");
}

/// The mail facts of a mailbox: invented addresses only.
fn mail_facts() -> MailLevelFacts {
    MailLevelFacts {
        run: "src".to_string(),
        mails: 30,
        threads: 12,
        copies: 4,
        first_date: Some("2023-12-31T23:30:00-02:00".to_string()),
        last_date: Some("2024-01-02T08:00:00+01:00".to_string()),
        top_senders: (0..LIST_CAP)
            .map(|i| (format!("s{i:02}@example.org"), 30 - i as u64))
            .collect(),
        senders: 25,
        top_recipients: vec![
            ("bert@example.org".to_string(), 7),
            ("carl@example.net".to_string(), 2),
        ],
        recipients: 2,
        attachments_by_type: vec![
            ("application/pdf".to_string(), 3),
            ("image/png".to_string(), 1),
        ],
        attachments: 4,
    }
}

fn mailbox() -> LevelFacts {
    let mut f = facts();
    f.address = "src/INBOX".to_string();
    f.title = "INBOX".to_string();
    f.mail = Some(mail_facts());
    f
}

/// The rows of the table after the heading `## <section>`.
fn section_rows<'a>(md: &'a str, section: &str) -> Vec<&'a str> {
    let head = format!("\n## {section}\n");
    let Some(at) = md.find(&head) else {
        return Vec::new();
    };
    md[at + head.len()..]
        .lines()
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with('|'))
        .skip(2)
        .collect()
}

#[test]
fn mailbox_overview_counts() {
    let md = render_level_overview(&mailbox(), true, AT, "0.2.0");
    assert_eq!(
        section_rows(&md, "Mail"),
        [
            "| Mails | 30 |",
            "| Threads | 12 |",
            "| Copies | 4 |",
            "| Attachments | 4 |",
            "| Senders | 25 |",
            "| Recipients | 2 |",
        ],
        "{md}"
    );
    assert_eq!(
        section_rows(&md, "Mail time range"),
        ["| 2023-12-31T23:30:00-02:00 | 2024-01-02T08:00:00+01:00 |"],
        "{md}"
    );
    let senders = section_rows(&md, "Top senders");
    assert_eq!(senders.len(), LIST_CAP, "{md}");
    assert_eq!(senders[0], "| s00@example.org | 30 |");
    // 25 senders, 20 shown.
    let after = &md[md.find("\n## Top senders\n").unwrap()..];
    let after = &after[..after.find("\n## Top recipients\n").unwrap()];
    assert!(after.lines().any(|l| l == "and 5 more"), "{md}");
    assert_eq!(
        section_rows(&md, "Top recipients"),
        ["| bert@example.org | 7 |", "| carl@example.net | 2 |"],
        "{md}"
    );
    assert_eq!(
        section_rows(&md, "Attachment types"),
        ["| application/pdf | 3 |", "| image/png | 1 |"],
        "{md}"
    );
    for key in ["mails: 30", "threads: 12", "copies: 4", "attachments: 4"] {
        assert!(md.contains(&format!("\n{key}\n")), "{key}: {md}");
    }
    // A mailbox with no mail facts to list says so.
    let mut f = mailbox();
    let m = f.mail.as_mut().unwrap();
    (m.first_date, m.last_date) = (None, None);
    m.top_senders.clear();
    m.senders = 0;
    m.attachments_by_type.clear();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    for section in ["Mail time range", "Top senders", "Attachment types"] {
        let head = format!("\n## {section}\n\nNone.\n");
        assert!(md.contains(&head), "{section}: {md}");
    }
}

#[test]
fn overview_links_mails_by_wikilink() {
    let mut f = mailbox();
    let mail = |key: &str, subject: Option<&str>| ChildRef {
        name: format!("{key}.eml"),
        href: format!("../../mail/{key}.md"),
        kind: "unit",
        size: 10,
        date: Some("2024-01-02".to_string()),
        losses: 0,
        mail: Some(MailChild {
            key: key.to_string(),
            subject: subject.map(str::to_string),
        }),
    };
    f.children = vec![
        mail("k1", Some("The plan")),
        mail("k2", None),
        // Brackets, a bar and a line break would end the link or the cell: escaped, and the
        // link stays a plain wikilink without a bar, so the table row keeps its cells.
        mail("k3", Some("Re: [x] a|b ]] c\nd")),
        mail("k4", Some("  ")),
        // Mail is untrusted: HTML and Markdown in a subject are escaped as in any cell.
        mail("k5", Some("<img src=x> *c* $d$ `e` _f_ & (g)")),
    ];
    let md = render_level_overview(&f, true, AT, "0.2.0");
    let rows = section_rows(&md, "Contents");
    assert_eq!(
        rows,
        [
            "| [[mail/k1]] The plan | unit | 10 | 2024-01-02 | 0 |",
            "| [[mail/k2]] | unit | 10 | 2024-01-02 | 0 |",
            "| [[mail/k3]] Re: \\[x\\] a\\|b \\]\\] c d | unit | 10 | 2024-01-02 | 0 |",
            "| [[mail/k4]] | unit | 10 | 2024-01-02 | 0 |",
            "| [[mail/k5]] \\<img src=x> \\*c\\* \\$d\\$ \\`e\\` \\_f\\_ \\& \\(g\\) | unit | 10 | \
             2024-01-02 | 0 |",
        ],
        "{md}"
    );
    // Every row has the five cells of the head: no bar is left unescaped.
    for row in &rows {
        let cells = row.replace("\\|", "").matches('|').count();
        assert_eq!(cells, 6, "{row}");
    }
    // The other lists keep their relative links.
    assert!(md.contains("[pump.pdf](pump.pdf.md)"), "{md}");
}

#[test]
fn mail_overview_says_which_run_it_counts() {
    let md = render_level_overview(&mailbox(), true, AT, "0.2.0");
    let b = body(&md);
    let heading = b.find("\n# Overview of INBOX\n").unwrap();
    assert!(
        b[heading..].contains("\n# Overview of INBOX\n\nCounted in run src.\n"),
        "{md}"
    );
    assert!(md.contains("\nrun: \"src\"\n"), "{md}");
    // A run name from the source is escaped.
    let mut f = mailbox();
    f.mail.as_mut().unwrap().run = "a*b".to_string();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("\nCounted in run a\\*b.\n"), "{md}");
    // A folder without mail names no run.
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    assert!(!md.contains("Counted in run"), "{md}");
    assert!(!md.contains("\nrun: "), "{md}");
}

#[test]
fn folder_overview_without_mail_is_unchanged() {
    // The snapshot was taken from the renderer before mail facts were added.
    let md = render_level_overview(&facts(), true, AT, "0.2.0");
    insta::assert_snapshot!("folder_overview", md);
}

#[test]
fn attachment_types_are_capped_at_20_with_a_count() {
    let mut f = mailbox();
    f.mail.as_mut().unwrap().attachments_by_type = (0..25)
        .map(|i| (format!("application/x-{i:02}"), 30 - i as u64))
        .collect();
    let md = render_level_overview(&f, true, AT, "0.2.0");
    let rows = section_rows(&md, "Attachment types");
    assert_eq!(rows.len(), LIST_CAP, "{md}");
    assert_eq!(rows[0], "| application/x-00 | 30 |");
    let after = &md[md.find("\n## Attachment types\n").unwrap()..];
    let after = &after[..after.find("\n## Formats\n").unwrap()];
    assert!(after.lines().any(|l| l == "and 5 more"), "{md}");
}

#[test]
fn a_mail_overview_is_not_prose() {
    for finished in [true, false] {
        check_not_prose(body(&render_level_overview(
            &mailbox(),
            finished,
            AT,
            "0.2.0",
        )));
    }
    let mut f = mailbox();
    let m = f.mail.as_mut().unwrap();
    m.top_senders.clear();
    m.top_recipients.clear();
    m.attachments_by_type.clear();
    (m.first_date, m.last_date) = (None, None);
    check_not_prose(body(&render_level_overview(&f, true, AT, "0.2.0")));
}

#[test]
fn a_worst_case_mail_overview_fits_the_part_size() {
    // Every list full with long values, and the first OVERVIEW_ITEMS children mails with
    // subjects of 120 bytes.
    let address = |i: usize| {
        let mut a = format!("{i:03}{}", "x_".repeat(60));
        a.truncate(110);
        format!("{a}@example.org")
    };
    let mut f = worst_case();
    f.mail = Some(MailLevelFacts {
        run: worst_name(998),
        mails: 1_000_000,
        threads: 1_000_000,
        copies: 1_000_000,
        first_date: Some("2000-01-01T00:00:00+00:00".to_string()),
        last_date: Some("2026-01-01T00:00:00+00:00".to_string()),
        top_senders: (0..LIST_CAP).map(|i| (address(i), 1_000_000)).collect(),
        senders: 1_000_000,
        top_recipients: (0..LIST_CAP)
            .map(|i| (address(i + 50), 1_000_000))
            .collect(),
        recipients: 1_000_000,
        attachments_by_type: (0..25)
            .map(|i| (format!("application/x-type-{i:02}"), 1_000_000))
            .collect(),
        attachments: 1_000_000,
    });
    for (i, c) in f.children.iter_mut().enumerate() {
        c.mail = Some(MailChild {
            key: format!("{i:024}"),
            subject: Some(worst_name(i)),
        });
    }
    let md = render_level_overview(&f, false, AT, "0.2.0");
    let tokens = estimate_tokens(&md);
    assert!(tokens < 10_000, "{tokens}");
}

fn thread_mail(
    key: &str,
    date: &str,
    from: &str,
    subject: &str,
    replies_to: Option<&str>,
) -> ThreadMail {
    ThreadMail {
        key: key.to_string(),
        date: Some(date.to_string()),
        from: Some(from.to_string()),
        subject: Some(subject.to_string()),
        replies_to: replies_to.map(str::to_string),
    }
}

/// The thread of RFC 5322 appendix A.2: a mail, a reply to it and a reply to the reply.
fn rfc5322_a2() -> ThreadFacts {
    ThreadFacts {
        key: "0123456789abcdef01234567".to_string(),
        run: "src".to_string(),
        mails: vec![
            thread_mail(
                "aaaaaaaaaaaaaaaaaaaaaaaa",
                "1997-11-21T09:55:06-06:00",
                "jdoe@machine.example",
                "Saying Hello",
                None,
            ),
            thread_mail(
                "bbbbbbbbbbbbbbbbbbbbbbbb",
                "1997-11-21T10:01:10-06:00",
                "mary@example.net",
                "Re: Saying Hello",
                Some("aaaaaaaaaaaaaaaaaaaaaaaa"),
            ),
            thread_mail(
                "cccccccccccccccccccccccc",
                "1997-11-21T11:00:00-06:00",
                "jdoe@machine.example",
                "Re: Saying Hello",
                Some("bbbbbbbbbbbbbbbbbbbbbbbb"),
            ),
        ],
        more: 0,
        participants: vec![
            "jdoe@machine.example".to_string(),
            "mary@example.net".to_string(),
        ],
        more_participants: 0,
        first_date: Some("1997-11-21T09:55:06-06:00".to_string()),
        last_date: Some("1997-11-21T11:00:00-06:00".to_string()),
    }
}

/// The lines of the Mermaid fence of `md`.
fn mermaid(md: &str) -> Vec<&str> {
    let start = md.find("```mermaid\n").unwrap_or_else(|| panic!("{md}"));
    let rest = &md[start + "```mermaid\n".len()..];
    rest[..rest.find("```").unwrap()].lines().collect()
}

#[test]
fn thread_overview_for_rfc5322_a2() {
    let md = render_thread_overview(&rfc5322_a2(), true, AT, "0.2.0");
    assert!(md.starts_with("---\ntype: source\n"), "{md}");
    assert!(md.contains("\nrun: \"src\"\n"), "{md}");
    assert!(
        md.contains("\nthread: \"0123456789abcdef01234567\"\n"),
        "{md}"
    );
    assert!(md.contains("\nmails: 3\n"), "{md}");
    assert!(md.contains("\nparticipants: 2\n"), "{md}");
    assert!(md.contains("\nCounted in run src.\n"), "{md}");
    assert!(
        md.lines().any(|l| l
            == "All mails of this thread: frontmatter `mail_thread: 0123456789abcdef01234567`"),
        "{md}"
    );
    assert_eq!(
        mermaid(&md),
        [
            "flowchart BT",
            "  m0[\"Saying Hello | jdoe@machine.example\"]",
            "  m1[\"Re: Saying Hello | mary@example.net\"]",
            "  m1 -->|in-reply-to| m0",
            "  m2[\"Re: Saying Hello | jdoe@machine.example\"]",
            "  m2 -->|in-reply-to| m1",
        ]
    );
    // The mails in date order, each linked by wikilink without a bar (a bar splits a row).
    let rows: Vec<&str> = md
        .lines()
        .filter(|l| l.starts_with("| 1997-") && l.contains("[["))
        .collect();
    assert_eq!(
        rows,
        [
            "| 1997-11-21T09:55:06-06:00 | [[mail/aaaaaaaaaaaaaaaaaaaaaaaa]] Saying Hello | jdoe@machine.example |  |",
            "| 1997-11-21T10:01:10-06:00 | [[mail/bbbbbbbbbbbbbbbbbbbbbbbb]] Re: Saying Hello | mary@example.net | [[mail/aaaaaaaaaaaaaaaaaaaaaaaa]] |",
            "| 1997-11-21T11:00:00-06:00 | [[mail/cccccccccccccccccccccccc]] Re: Saying Hello | jdoe@machine.example | [[mail/bbbbbbbbbbbbbbbbbbbbbbbb]] |",
        ],
        "{md}"
    );
    // Nothing but counted facts outside the graph.
    check_thread_not_prose(&md);
}

/// Every body line of a thread overview outside its Mermaid fence is structural or a label.
fn check_thread_not_prose(md: &str) {
    let b = body(md);
    let start = b.find("```mermaid\n").unwrap();
    let end = start + b[start..].find("\n```\n").unwrap() + 5;
    check_not_prose(&format!("{}{}", &b[..start], &b[end..]));
}

#[test]
fn one_mail_thread_gets_an_overview() {
    let mut f = rfc5322_a2();
    f.mails.truncate(1);
    f.participants.truncate(1);
    f.last_date = f.first_date.clone();
    let md = render_thread_overview(&f, true, AT, "0.2.0");
    assert_eq!(
        mermaid(&md),
        [
            "flowchart BT",
            "  m0[\"Saying Hello | jdoe@machine.example\"]"
        ]
    );
    assert!(md.contains("\nmails: 1\n"), "{md}");
    check_thread_not_prose(&md);
    // A mail without subject, sender or date still has a node, labelled by its key.
    f.mails[0] = ThreadMail {
        key: "aaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
        date: None,
        from: None,
        subject: None,
        replies_to: None,
    };
    (f.first_date, f.last_date) = (None, None);
    f.participants.clear();
    let md = render_thread_overview(&f, false, AT, "0.2.0");
    assert_eq!(first_body_line(&md), LABEL_NOT_FINISHED, "{md}");
    assert_eq!(
        mermaid(&md),
        ["flowchart BT", "  m0[\"aaaaaaaaaaaaaaaaaaaaaaaa | \"]"]
    );
    check_thread_not_prose(&md);
}

fn first_body_line(md: &str) -> &str {
    body(md).lines().find(|l| !l.is_empty()).unwrap_or_default()
}

#[test]
fn reply_edges_only_between_shown_mails() {
    let mut f = rfc5322_a2();
    // A reply to a mail not shown, and a mail that names itself: no edge.
    f.mails[1].replies_to = Some("dddddddddddddddddddddddd".to_string());
    f.mails[2].replies_to = Some("cccccccccccccccccccccccc".to_string());
    let md = render_thread_overview(&f, true, AT, "0.2.0");
    assert!(!mermaid(&md).iter().any(|l| l.contains("-->")), "{md}");
}

#[test]
fn mermaid_labels_are_escaped() {
    let mut f = rfc5322_a2();
    f.mails[0].subject =
        Some("Re: \"50% off\" <b>#1</b> `x` $$a$$\nnext\u{2028}line\u{2029}end".to_string());
    f.mails[0].from = Some("a\"]-->x@example.org".to_string());
    let md = render_thread_overview(&f, true, AT, "0.2.0");
    let graph = mermaid(&md);
    assert_eq!(
        graph[1],
        "  m0[\"Re: #quot;50#37; off#quot; #lt;b#gt;#35;1#lt;/b#gt; #96;x#96; #36;#36;a#36;#36; next line end | a#quot;]--#gt;x@example.org\"]",
        "{md}"
    );
    // The fence holds no line that could end it or start another node.
    assert_eq!(graph.len(), 6, "{md}");
    // In the table the subject is escaped as any text from a file.
    assert!(
        body(&md).contains("]] Re: \"50% off\" \\<b>#1\\</b> "),
        "{md}"
    );
    check_thread_not_prose(&md);
}

#[test]
fn thread_lists_are_capped_with_a_count() {
    let mut f = rfc5322_a2();
    f.mails = (0..LIST_CAP)
        .map(|i| {
            thread_mail(
                &format!("{i:024}"),
                "2024-01-01T00:00:00+00:00",
                "a@example.org",
                "S",
                None,
            )
        })
        .collect();
    f.more = 7;
    f.participants = (0..LIST_CAP)
        .map(|i| format!("p{i:02}@example.org"))
        .collect();
    f.more_participants = 3;
    let md = render_thread_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("\nmails: 27\n"), "{md}");
    assert!(md.contains("\nparticipants: 23\n"), "{md}");
    assert!(md.lines().any(|l| l == "and 7 more"), "{md}");
    assert!(md.lines().any(|l| l == "and 3 more"), "{md}");
    check_thread_not_prose(&md);
}

#[test]
fn thread_overview_stays_under_the_part_size() {
    // Review Focus 5: a thread of 5,000 mails with 120-byte subjects and 300 participants. The
    // facts hold the first LIST_CAP of each, as the collection gives them.
    let long = |i: usize| {
        let mut s = format!("{i:05} {}", "Re: ".repeat(40));
        s.truncate(120);
        s
    };
    let address = |i: usize| {
        let mut a = format!("{i:03}{}", "x_".repeat(60));
        a.truncate(110);
        format!("{a}@example.org")
    };
    let f = ThreadFacts {
        key: "f".repeat(24),
        run: long(99_999),
        mails: (0..LIST_CAP)
            .map(|i| ThreadMail {
                key: format!("{i:024}"),
                date: Some("2026-01-01T00:00:00+00:00".to_string()),
                from: Some(address(i)),
                subject: Some(long(i)),
                replies_to: (i > 0).then(|| format!("{:024}", i - 1)),
            })
            .collect(),
        more: 5_000 - LIST_CAP as u64,
        participants: (0..LIST_CAP).map(address).collect(),
        more_participants: 300 - LIST_CAP as u64,
        first_date: Some("2000-01-01T00:00:00+00:00".to_string()),
        last_date: Some("2026-01-01T00:00:00+00:00".to_string()),
    };
    let md = render_thread_overview(&f, false, AT, "0.2.0");
    let tokens = estimate_tokens(&md);
    assert!(tokens < rezzer_limits::DEFAULT_PART_SIZE, "{tokens}");
}

/// Final wave C (Task 21a leftovers): Largest and Newest and oldest link a mail by its
/// wikilink, as the contents do, never by a relative path to `mail/`.
#[test]
fn largest_and_newest_link_mails_by_wikilink() {
    let mut f = mailbox();
    let mail = |key: &str, size: u64| ChildRef {
        name: format!("{key}.eml"),
        href: format!("../../mail/{key}.md"),
        kind: "unit",
        size,
        date: Some("2024-01-02T10:00:00+01:00".to_string()),
        losses: 0,
        mail: Some(MailChild {
            key: key.to_string(),
            subject: Some("The plan".to_string()),
        }),
    };
    f.largest = vec![mail("k1", 30), unit("notes.txt", 20)];
    f.largest_total = 2;
    f.newest = Some(mail("k1", 30));
    f.oldest = Some(unit("notes.txt", 20));
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(!md.contains("../../mail/"), "{md}");
    assert!(md.contains("| [[mail/k1]] The plan | 30 |"), "{md}");
    assert!(md.contains("| [notes.txt](notes.txt.md) | 20 |"), "{md}");
    assert!(
        md.contains("| Newest | [[mail/k1]] The plan | 2024-01-02T10:00:00+01:00 |"),
        "{md}"
    );
}

/// Final wave C (Task 21a leftovers): a level with mail whose units have no date of their own
/// shows no general time range and no newest and oldest beside the mail time range; a level
/// without mail still says "None." there, and a level with mail and dated files shows them.
#[test]
fn an_empty_time_range_is_left_out_only_beside_mail() {
    let mut f = mailbox();
    f.first_date = None;
    f.last_date = None;
    f.newest = None;
    f.oldest = None;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("\n## Mail time range\n"), "{md}");
    assert!(!md.contains("\n## Time range\n"), "{md}");
    assert!(!md.contains("\n## Newest and oldest\n"), "{md}");
    f.mail = None;
    let md = render_level_overview(&f, true, AT, "0.2.0");
    assert!(md.contains("\n## Time range\n\nNone.\n"), "{md}");
    assert!(md.contains("\n## Newest and oldest\n\nNone.\n"), "{md}");
    let md = render_level_overview(&mailbox(), true, AT, "0.2.0");
    assert!(md.contains("\n## Time range\n\n| First date |"), "{md}");
    assert!(md.contains("\n## Newest and oldest\n\n| Which |"), "{md}");
}

/// Whole-branch review I-2: a subject or an address of 120 characters stays whole in a thread
/// overview; one of 121 is cut to 120 with `...`, in the title, the rows, the participants and
/// the reply graph.
#[test]
fn thread_overview_cuts_subjects_and_addresses_past_120_characters() {
    for (n, cut) in [(120, false), (121, true)] {
        let subject = "s".repeat(n);
        let address = format!("{}@example.org", "a".repeat(n - "@example.org".len()));
        let mut f = rfc5322_a2();
        f.mails[0].subject = Some(subject.clone());
        f.mails[0].from = Some(address.clone());
        f.participants[0].clone_from(&address);
        let md = render_thread_overview(&f, true, AT, "0.2.0");
        let kept_subject = if cut {
            format!("{}...", "s".repeat(117))
        } else {
            subject.clone()
        };
        let title = format!("title: \"Thread {kept_subject}\"\n");
        assert!(md.contains(&title), "{n}: {md}");
        assert_eq!(md.contains(&subject), !cut, "{n}: {md}");
        assert_eq!(md.contains(&address), !cut, "{n}: {md}");
        let graph = mermaid(&md).join("\n");
        assert!(graph.contains(&kept_subject), "{n}: {graph}");
        let longest = md.lines().map(|l| l.chars().count()).max().unwrap();
        assert!(longest < 400, "{n}: {longest}");
    }
}
