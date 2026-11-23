// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::ffi::OsString;

use rezzer_collection::{
    RESERVED_AT_OUTPUT_ROOT, RESERVED_IN_LEVEL, Sibling, SiblingKind, crystalline_slug, level_name,
    plan_names,
};

fn siblings(names: &[&str], kind: fn() -> SiblingKind) -> Vec<Sibling> {
    names
        .iter()
        .map(|n| Sibling {
            name: OsString::from(n),
            kind: kind(),
        })
        .collect()
}

fn units(names: &[&str]) -> Vec<Sibling> {
    siblings(names, || SiblingKind::Unit)
}

fn levels(names: &[&str]) -> Vec<Sibling> {
    siblings(names, || SiblingKind::Level)
}

/// The number of trailing "-<8 hex>" groups in `leaf`.
fn count_hash_suffixes(leaf: &str) -> usize {
    let mut rest = leaf;
    let mut count = 0;
    while rest.len() > 9 {
        let (head, tail) = rest.split_at(rest.len() - 9);
        if tail.starts_with('-') && tail[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
            count += 1;
            rest = head;
        } else {
            break;
        }
    }
    count
}

#[test]
fn slug_matches_crystalline_examples() {
    assert_eq!(crystalline_slug("_overview"), "overview");
    assert_eq!(crystalline_slug("Report.pdf"), "report-pdf");
    assert_eq!(crystalline_slug("a b.pdf"), "a-b-pdf");
    assert_eq!(crystalline_slug("a_b.pdf"), "a-b-pdf");
    assert_eq!(crystalline_slug("Übersicht"), "bersicht");
    assert_eq!(crystalline_slug("a  __ b"), "a-b");
    assert_eq!(crystalline_slug("-x-"), "x");
    assert_eq!(crystalline_slug("日本語"), "");
}

#[test]
fn slug_collisions_hash_every_member() {
    let out = plan_names(
        &units(&["Report.pdf", "report.pdf", "other.txt"]),
        RESERVED_IN_LEVEL,
    );
    assert_ne!(out[0], out[1]);
    assert!(out[0].starts_with("Report.pdf-") && out[1].starts_with("report.pdf-"));
    assert_eq!(out[2], "other.txt");
}

#[test]
fn nfc_and_nfd_forms_collide_and_get_hashed() {
    let both = units(&["Mu\u{308}ller.txt", "M\u{fc}ller.txt"]);
    let out = plan_names(&both, RESERVED_IN_LEVEL);
    assert_ne!(out[0], out[1]);
    let swapped = plan_names(&[both[1].clone(), both[0].clone()], RESERVED_IN_LEVEL);
    assert_eq!(swapped[0], out[1]);
    assert_eq!(swapped[1], out[0]);
}

#[test]
fn walk_order_does_not_change_names() {
    let names = [
        "Report.pdf",
        "report.pdf",
        "a b.txt",
        "a_b.txt",
        "other.txt",
    ];
    let base = units(&names);
    let want = plan_names(&base, RESERVED_IN_LEVEL);
    let mut idx = [0usize, 1, 2, 3, 4];
    let mut seen = 0;
    // Heap's algorithm over the five indexes.
    fn check(idx: &mut [usize], k: usize, base: &[Sibling], want: &[String], seen: &mut usize) {
        if k == 1 {
            let order: Vec<Sibling> = idx.iter().map(|&i| base[i].clone()).collect();
            let got = plan_names(&order, RESERVED_IN_LEVEL);
            for (pos, &i) in idx.iter().enumerate() {
                assert_eq!(got[pos], want[i]);
            }
            *seen += 1;
            return;
        }
        for i in 0..k {
            check(idx, k - 1, base, want, seen);
            if k.is_multiple_of(2) {
                idx.swap(i, k - 1);
            } else {
                idx.swap(0, k - 1);
            }
        }
    }
    check(&mut idx, 5, &base, &want, &mut seen);
    assert_eq!(seen, 120);
}

#[test]
fn a_file_named_overview_never_takes_the_overview_permalink() {
    let out = plan_names(&units(&["overview", "Not Read"]), RESERVED_IN_LEVEL);
    assert!(out[0].starts_with("overview-") && out[1].starts_with("Not Read-"));
}

#[test]
fn not_read_with_digits_is_reserved_too() {
    let out = plan_names(
        &units(&["not-read-2", "not-read-x", "not-read"]),
        RESERVED_IN_LEVEL,
    );
    assert!(out[0].starts_with("not-read-2-") && out[2].starts_with("not-read-"));
    assert_ne!(out[2], "not-read");
    assert_eq!(out[1], "not-read-x");
}

#[test]
fn an_empty_slug_name_gets_exactly_one_hash() {
    let out = plan_names(&units(&["日本語", "a.txt"]), RESERVED_IN_LEVEL);
    assert_eq!(count_hash_suffixes(&out[0]), 1);
    assert_eq!(out[1], "a.txt");
}

#[test]
fn a_run_folder_named_mail_is_hashed() {
    let out = plan_names(
        &levels(&["mail", "Attachment", "projects"]),
        RESERVED_AT_OUTPUT_ROOT,
    );
    assert!(out[0].starts_with("mail-") && out[1].starts_with("Attachment-"));
    assert_eq!(out[2], "projects");
}

#[test]
fn a_level_ending_in_md_or_assets_is_hashed() {
    assert!(level_name("x.md").starts_with("x.md-"));
    assert!(level_name("report.pdf.assets").starts_with("report.pdf.assets-"));
    assert_eq!(level_name("specs"), "specs");
    assert_eq!(count_hash_suffixes(&level_name(".md")), 1);
}

#[cfg(unix)]
#[test]
fn non_utf8_names_get_a_hash_of_their_bytes_whatever_the_order() {
    use std::os::unix::ffi::OsStringExt;
    let a = Sibling {
        name: OsString::from_vec(b"a\xff.txt".to_vec()),
        kind: SiblingKind::Unit,
    };
    let b = Sibling {
        name: OsString::from_vec(b"a\xfe.txt".to_vec()),
        kind: SiblingKind::Unit,
    };
    let ab = plan_names(&[a.clone(), b.clone()], RESERVED_IN_LEVEL);
    let ba = plan_names(&[b, a], RESERVED_IN_LEVEL);
    assert_ne!(ab[0], ab[1]);
    assert_eq!(ab[0], ba[1]);
    assert_eq!(ab[1], ba[0]);
    assert!(ab[0].contains('-'));
}
