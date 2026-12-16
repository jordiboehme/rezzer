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
    let m = related(&format!(
        "--B\r\nContent-Type: image/png\r\nContent-ID: <h@x>\r\nX-Pad: {}\r\n\r\nabc\r\n",
        "p".repeat(300)
    ));
    let caps = Caps {
        max_header_bytes: 200,
        ..Caps::default()
    };
    let m = parse(&m, &caps).unwrap();
    let part = m.lookup("cid:h@x", "cid:h@x").unwrap();
    assert_eq!((part.bytes(), part.cut), (None, Some(Cut::HeaderOver)));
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
