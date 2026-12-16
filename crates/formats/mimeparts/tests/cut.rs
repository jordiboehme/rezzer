// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Why a part has no bytes ([`Part::cut`]), and the parts of a multipart that was not
//! opened, which a lookup finds as that multipart. Every message is built here.

use mimeparts::{Caps, Cut, Problem, parse};

/// A related multipart: a root page, then `rest` as written (parts with their delimiters).
fn related(rest: &str) -> Vec<u8> {
    format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"B\"\r\n\r\n\
         --B\r\nContent-Type: text/html\r\n\r\n<p>x</p>\r\n{rest}--B--\r\n"
    )
    .into_bytes()
}

#[test]
fn a_whole_part_has_no_cut() {
    let m = parse(&related(""), &Caps::default()).unwrap();
    assert_eq!(m.parts[0].cut, None);
}

#[test]
fn a_part_over_the_size_cap_is_too_large() {
    let m =
        related("--B\r\nContent-Type: image/png\r\nContent-ID: <big@x>\r\n\r\n0123456789AB\r\n");
    let caps = Caps {
        max_part_bytes: 10,
        ..Caps::default()
    };
    let m = parse(&m, &caps).unwrap();
    let big = m.lookup("cid:big@x", "cid:big@x").unwrap();
    assert_eq!((big.cut, big.decoded_len), (Some(Cut::TooLarge), 12));
    // At the cap it is whole.
    let caps = Caps {
        max_part_bytes: 12,
        ..Caps::default()
    };
    let m = parse(
        &related("--B\r\nContent-Type: image/png\r\n\r\n0123456789AB\r\n"),
        &caps,
    )
    .unwrap();
    assert_eq!(m.parts[1].cut, None);
}

#[test]
fn an_unknown_transfer_encoding_is_undecodable() {
    let m = related(
        "--B\r\nContent-Type: image/png\r\nContent-ID: <u@x>\r\n\
         Content-Transfer-Encoding: x-weird\r\n\r\nabc\r\n",
    );
    let m = parse(&m, &Caps::default()).unwrap();
    let part = m.lookup("cid:u@x", "cid:u@x").unwrap();
    assert_eq!((part.bytes(), part.cut), (None, Some(Cut::Undecodable)));
}

#[test]
fn a_part_with_a_header_block_over_the_cap_is_header_over() {
    // A `Content-*` field lies past the cut: the transfer encoding is not known, so the
    // body is not given.
    let m = related(&format!(
        "--B\r\nContent-Type: image/png\r\nContent-ID: <h@x>\r\nX-Pad: {}\r\n\
         Content-Transfer-Encoding: base64\r\n\r\nabc\r\n",
        "p".repeat(300)
    ));
    let caps = Caps {
        max_header_bytes: 200,
        ..Caps::default()
    };
    let m = parse(&m, &caps).unwrap();
    let part = m.lookup("cid:h@x", "cid:h@x").unwrap();
    assert_eq!((part.bytes(), part.cut), (None, Some(Cut::HeaderOver)));
    // Every `Content-*` field was read before the cut: the body is read and has no cut.
    let m = related(&format!(
        "--B\r\nContent-Type: image/png\r\nContent-ID: <h@x>\r\nX-Pad: {}\r\n\r\nabc\r\n",
        "p".repeat(300)
    ));
    let m = parse(&m, &caps).unwrap();
    let part = m.lookup("cid:h@x", "cid:h@x").unwrap();
    assert_eq!((part.bytes(), part.cut), (Some(&b"abc"[..]), None));
}

/// A picture nested in `levels` multiparts below the top one.
fn nested(levels: usize) -> Vec<u8> {
    let mut rest = String::from("--B\r\n");
    for l in 1..=levels {
        rest.push_str(&format!(
            "Content-Type: multipart/related; boundary=\"b{l}\"\r\n\r\n--b{l}\r\n"
        ));
    }
    rest.push_str(
        "Content-Type: image/png\r\nContent-ID: <deep@x>\r\n\
         Content-Location: https://example.org/deep.png\r\n\r\nPNG\r\n",
    );
    for l in (1..=levels).rev() {
        rest.push_str(&format!("--b{l}--\r\n"));
    }
    related(&rest)
}

#[test]
fn a_part_nested_too_deep_is_found_by_its_id_and_its_address() {
    // Four containers (the top multipart and three inside it): read.
    let m = parse(&nested(3), &Caps::default()).unwrap();
    let deep = m.lookup("cid:deep@x", "cid:deep@x").unwrap();
    assert_eq!((deep.bytes(), deep.cut), (Some(&b"PNG"[..]), None));
    // One more: the multipart holding it is not opened; a lookup finds that multipart and
    // says why, by Content-ID and by Content-Location alike.
    let m = parse(&nested(4), &Caps::default()).unwrap();
    assert!(
        m.problems
            .iter()
            .any(|p| matches!(p, Problem::DepthCut { .. })),
        "{:?}",
        m.problems
    );
    let by_id = m
        .lookup("cid:deep@x", "cid:deep@x")
        .expect("found by its id");
    assert_eq!((by_id.bytes(), by_id.cut), (None, Some(Cut::TooDeep)));
    let by_address = m
        .lookup("deep.png", "https://example.org/deep.png")
        .expect("found by its address");
    assert_eq!(by_address.id, by_id.id);
    // A name that is not in it is still missing.
    assert!(m.lookup("cid:other@x", "cid:other@x").is_none());
}

/// Sibling multiparts whose boundaries never come, past a filler (as in tests/mime.rs): the
/// boundary search budget is spent and the later multiparts are not opened.
#[test]
fn a_multipart_past_the_search_budget_is_not_opened() {
    let mut m = b"Content-Type: multipart/mixed; boundary=O\n\nx--O\n".to_vec();
    for i in 0..4_000 {
        m.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=Z{i}\n\nContent-ID: <z{i}@x>\nx--O\n")
                .as_bytes(),
        );
    }
    for _ in 0..(1 << 20) / 78 {
        m.extend_from_slice(&[b'a'; 77]);
        m.push(b'\n');
    }
    let caps = Caps {
        min_search_bytes: 0,
        ..Caps::default()
    };
    let m = parse(&m, &caps).unwrap();
    let cut: Vec<_> = m
        .problems
        .iter()
        .filter_map(|p| match p {
            Problem::SearchCut { part, .. } => Some(part.clone()),
            _ => None,
        })
        .collect();
    assert!(!cut.is_empty(), "{:?}", m.problems);
    for id in &cut {
        let part = m.parts.iter().find(|p| &p.id == id).unwrap();
        assert_eq!(part.cut, Some(Cut::NotOpened), "{id}");
    }
}

/// One multipart nested 5 deep (so not opened) holding `n` image parts, each with a
/// Content-ID `<i{k}@x>`; `body` is the text of each part's body.
fn deep_with(n: usize, body: &str) -> Vec<u8> {
    let mut rest = String::from("--B\r\n");
    for l in 1..=4 {
        rest.push_str(&format!(
            "Content-Type: multipart/related; boundary=\"b{l}\"\r\n\r\n--b{l}\r\n"
        ));
    }
    for k in 0..n {
        if k > 0 {
            rest.push_str("--b4\r\n");
        }
        rest.push_str(&format!(
            "Content-Type: image/png\r\nContent-ID: <i{k}@x>\r\n\r\n{body}\r\n"
        ));
    }
    for l in (1..=4).rev() {
        rest.push_str(&format!("--b{l}--\r\n"));
    }
    related(&rest)
}

#[test]
fn the_names_inside_unopened_multiparts_are_capped_at_max_parts() {
    // The cap also bounds the parts mail-parser reads (six here), so it stays above them.
    let caps = Caps {
        max_parts: 8,
        ..Caps::default()
    };
    // At the cap every name is indexed.
    let read = parse(&deep_with(8, "PNG"), &caps).unwrap();
    assert_eq!(read.inner_names(), 8);
    assert!(read.lookup("cid:i7@x", "cid:i7@x").is_some());
    assert!(
        !read
            .problems
            .iter()
            .any(|p| matches!(p, Problem::InnerNamesCut { .. })),
        "{:?}",
        read.problems
    );
    // One name past it is not indexed, and the cut is named.
    let read = parse(&deep_with(9, "PNG"), &caps).unwrap();
    assert_eq!(read.inner_names(), 8);
    assert!(read.lookup("cid:i7@x", "cid:i7@x").is_some());
    assert!(read.lookup("cid:i8@x", "cid:i8@x").is_none());
    assert!(
        read.problems
            .contains(&Problem::InnerNamesCut { kept: 8, more: 1 }),
        "{:?}",
        read.problems
    );
}

#[test]
fn a_body_line_that_looks_like_a_header_is_not_indexed() {
    let m = deep_with(
        1,
        "Content-ID: <ghost@x>\r\nContent-Location: https://example.org/ghost.png",
    );
    let read = parse(&m, &Caps::default()).unwrap();
    assert!(read.lookup("cid:i0@x", "cid:i0@x").is_some());
    assert!(read.lookup("cid:ghost@x", "cid:ghost@x").is_none());
    assert!(
        read.lookup("ghost.png", "https://example.org/ghost.png")
            .is_none()
    );
    assert_eq!(read.inner_names(), 1);
}

/// The work steps and the indexed names of one parse of an unopened multipart with `n`
/// parts.
fn inner_work(n: usize) -> (u64, usize) {
    let m = deep_with(n, "x");
    let before = mimeparts::work_steps().unwrap_or(0);
    let read = parse(&m, &Caps::default()).unwrap();
    (
        mimeparts::work_steps().unwrap_or(0) - before,
        read.inner_names(),
    )
}

#[test]
fn the_inner_index_stays_bounded_at_two_sizes() {
    let cap = Caps::default().max_parts;
    let (small, small_names) = inner_work(cap * 2);
    let (large, large_names) = inner_work(cap * 4);
    // Past the cap the index holds no more names, whatever the size.
    assert_eq!((small_names, large_names), (cap, cap));
    if mimeparts::work_steps().is_some() {
        // The scan stays linear in the input.
        assert!(large <= small * 9 / 4, "{small} -> {large}");
    }
}
