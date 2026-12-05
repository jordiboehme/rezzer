// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The overview of a collection level and the not-read pages: counted facts only.

use rezzer_render::{
    ChildRef, LABEL_NOT_FINISHED, LABEL_NOT_READ_THIS_RUN, LABELS, LevelFacts, NotReadLine,
    OVERVIEW_ITEMS, ROW_REMOVED_NOT_MOVED, estimate_tokens, render_level_overview, render_not_read,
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
            },
            unit("notes.txt", 100),
            unit("pump.pdf", 300),
        ],
        children_total: 3,
        pages: 1,
        removed: 0,
        contents_unknown: false,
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
    // The largest list counts the units it leaves out.
    f.units = 30;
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

#[test]
fn a_worst_case_overview_fits_the_part_size() {
    // Names of 120 bytes with characters the escapers expand.
    let name = |i: usize| {
        let base = format!("{i:03}_(x)%[y]");
        let mut n = format!("{base}{}", "a_".repeat(60));
        n.truncate(120);
        n
    };
    let deep = |i: usize| format!("{}/{}/{}", name(i), name(i + 1), name(i + 2));
    let child = |n: String| ChildRef {
        href: format!("{n}.md"),
        name: n.rsplit('/').next().unwrap().to_string(),
        kind: "unit",
        size: 123_456_789_012,
        date: Some("2024-05-06".to_string()),
        losses: 12_345,
    };
    let f = LevelFacts {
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
        newest: Some(child(deep(1))),
        oldest: Some(child(deep(2))),
        children: (0..100).map(|i| child(name(i))).collect(),
        children_total: 1_000_000,
        pages: 10_000,
        removed: 1_000_000,
        contents_unknown: true,
    };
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
