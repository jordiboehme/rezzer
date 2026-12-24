// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::ffi::OsString;

use rezzer_collection::{
    RESERVED_AT_OUTPUT_ROOT, RESERVED_IN_LEVEL, Sibling, SiblingKind, crystalline_slug, level_name,
    plan_names,
};

fn plan(siblings: &[Sibling], reserved: &[&str]) -> Vec<String> {
    plan_names(siblings, reserved).expect("names settle")
}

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

/// Crystalline's own `slugify` pairs (its tests/it/address.rs), for one segment, without `.md`.
/// Rezzer folds a literal `-` run too, so `a--b` is coarser here: over-hash, never a miss.
#[test]
fn slug_pins_crystalline_own_pairs() {
    for (input, want) in [
        ("  Weird__Name!! ", "weird-name"),
        ("trailing--", "trailing"),
        ("--leading--", "leading"),
        ("Sluggy-Path", "sluggy-path"),
        ("Phobos Orbit", "phobos-orbit"),
        ("a--b", "a-b"),
    ] {
        assert_eq!(crystalline_slug(input), want, "{input}");
    }
}

#[test]
fn a_level_on_a_units_parts_folder_slug_is_hashed() {
    // `notes.parts/intro.md` and `notes parts/intro.md` share the permalink `notes-parts/intro`.
    let sibs = vec![
        Sibling {
            name: "notes".into(),
            kind: SiblingKind::Unit,
        },
        Sibling {
            name: "notes parts".into(),
            kind: SiblingKind::Level,
        },
        Sibling {
            name: "plain".into(),
            kind: SiblingKind::Level,
        },
    ];
    let out = plan(&sibs, RESERVED_IN_LEVEL);
    assert!(out[1].starts_with("notes parts-"), "{}", out[1]);
    assert_eq!(out[2], "plain");
    // The unit is hashed with it, whatever the order.
    assert!(out[0].starts_with("notes-"));
    let rev: Vec<Sibling> = sibs.iter().rev().cloned().collect();
    let back = plan(&rev, RESERVED_IN_LEVEL);
    assert_eq!(back[0], out[2]);
    assert_eq!(back[1], out[1]);
    assert_eq!(back[2], out[0]);
}

#[test]
fn nfd_stored_names_that_share_a_permalink_are_hashed() {
    // NFD `Cafe\u{301}.txt` slugs to `cafe-txt` in Crystalline, as `Cafe.txt` does.
    let out = plan(
        &units(&["Cafe\u{301}.txt", "Cafe.txt", "x.txt"]),
        RESERVED_IN_LEVEL,
    );
    assert!(out[0].starts_with("Caf") && out[0] != "Caf\u{e9}.txt");
    assert_ne!(count_hash_suffixes(&out[0]), 0);
    assert_ne!(count_hash_suffixes(&out[1]), 0);
    assert_eq!(out[2], "x.txt");
    // `w` with an acute: NFC slugs to `overvie`, NFD to the reserved `overview`.
    let out = plan(&units(&["Overvie\u{1e83}"]), RESERVED_IN_LEVEL);
    assert_ne!(count_hash_suffixes(&out[0]), 0);
}

#[test]
fn slug_collisions_hash_every_member() {
    let out = plan(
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
    let out = plan(&both, RESERVED_IN_LEVEL);
    assert_ne!(out[0], out[1]);
    let swapped = plan(&[both[1].clone(), both[0].clone()], RESERVED_IN_LEVEL);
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
    let want = plan(&base, RESERVED_IN_LEVEL);
    let mut idx = [0usize, 1, 2, 3, 4];
    let mut seen = 0;
    // Heap's algorithm over the five indexes.
    fn check(idx: &mut [usize], k: usize, base: &[Sibling], want: &[String], seen: &mut usize) {
        if k == 1 {
            let order: Vec<Sibling> = idx.iter().map(|&i| base[i].clone()).collect();
            let got = plan(&order, RESERVED_IN_LEVEL);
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
    let out = plan(&units(&["overview", "Not Read"]), RESERVED_IN_LEVEL);
    assert!(out[0].starts_with("overview-") && out[1].starts_with("Not Read-"));
}

#[test]
fn not_read_with_digits_is_reserved_too() {
    let out = plan(
        &units(&["not-read-2", "not-read-x", "not-read"]),
        RESERVED_IN_LEVEL,
    );
    assert!(out[0].starts_with("not-read-2-") && out[2].starts_with("not-read-"));
    assert_ne!(out[2], "not-read");
    assert_eq!(out[1], "not-read-x");
}

#[test]
fn an_empty_slug_name_gets_exactly_one_hash() {
    let out = plan(&units(&["日本語", "a.txt"]), RESERVED_IN_LEVEL);
    assert_eq!(count_hash_suffixes(&out[0]), 1);
    assert_eq!(out[1], "a.txt");
}

#[test]
fn a_run_folder_named_mail_is_hashed() {
    let out = plan(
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
    let ab = plan(&[a.clone(), b.clone()], RESERVED_IN_LEVEL);
    let ba = plan(&[b, a], RESERVED_IN_LEVEL);
    assert_ne!(ab[0], ab[1]);
    assert_eq!(ab[0], ba[1]);
    assert_eq!(ab[1], ba[0]);
    assert!(ab[0].contains('-'));
}

#[test]
fn a_planned_leaf_never_exceeds_the_main_name_bound() {
    let long = "a".repeat(300);
    let same_200 = "b".repeat(200);
    let same_200_upper = "B".repeat(200);
    let out = plan(
        &units(&[&long, &same_200, &same_200_upper]),
        RESERVED_IN_LEVEL,
    );
    for leaf in &out {
        assert!(leaf.len() <= rezzer_render::MAIN_NAME_MAX, "{}", leaf.len());
        assert_eq!(count_hash_suffixes(leaf), 1);
    }
    assert_ne!(out[1], out[2]);
}

#[cfg(unix)]
#[test]
fn a_long_non_utf8_name_holds_one_hash_within_the_bound() {
    use std::os::unix::ffi::OsStringExt;
    let mut raw = vec![b'a'; 250];
    raw.push(0xff);
    let sib = Sibling {
        name: OsString::from_vec(raw),
        kind: SiblingKind::Unit,
    };
    let out = plan(&[sib], RESERVED_IN_LEVEL);
    assert!(out[0].len() <= rezzer_render::MAIN_NAME_MAX);
    assert_eq!(count_hash_suffixes(&out[0]), 1);
}

#[test]
fn assets_and_reflections_are_reserved_at_the_output_root_in_any_case() {
    let out = plan(
        &levels(&["assets", "ASSETS", "reflections", "Reflections", "other"]),
        RESERVED_AT_OUTPUT_ROOT,
    );
    // Four names, four distinct hashed leaves (the case pairs share a slug too).
    for leaf in &out[..4] {
        assert_eq!(count_hash_suffixes(leaf), 1, "{leaf}");
    }
    let mut seen: Vec<&String> = out[..4].iter().collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 4);
    assert_eq!(out[4], "other");
}

#[test]
fn a_hash_that_makes_a_reserved_slug_is_replaced() {
    // `+not read#` slugs to the reserved `not-read`; its first hash, `-30204365`, makes the slug
    // `not-read-30204365`, which is reserved too (`not-read-<digits>`), so the settle loop re-hashes.
    let out = plan(&units(&["+not read#"]), RESERVED_IN_LEVEL);
    assert_eq!(count_hash_suffixes(&out[0]), 1);
    assert!(out[0].starts_with("+not read#-"));
    assert_ne!(out[0], "+not read#-30204365");
    let slug = crystalline_slug(&out[0]);
    let tail = slug.strip_prefix("not-read-").unwrap_or("x");
    assert!(!tail.bytes().all(|b| b.is_ascii_digit()), "{slug}");
}

#[test]
fn a_folder_named_threads_gets_the_name_hash() {
    // A run writes its thread overviews into `_threads/`: a folder or file of the source with
    // that slug never takes the name.
    for siblings in [levels(&["threads", "_threads"]), units(&["Threads"])] {
        for leaf in plan(&siblings, RESERVED_IN_LEVEL) {
            assert_ne!(crystalline_slug(&leaf), "threads", "{leaf}");
            assert_eq!(count_hash_suffixes(&leaf), 1, "{leaf}");
        }
    }
    let other = plan(&levels(&["threads-old"]), RESERVED_IN_LEVEL);
    assert_eq!(other, ["threads-old"]);
}
