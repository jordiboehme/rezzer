// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The address functions on arbitrary text: two strings into the resolver and the stored
//! forms. None may panic; a clean absolute address resolves to itself.
#![no_main]

use htmlparts::{
    DataUrlError, data_url, decode_data_url, fragment, host, resolve, same_document, scheme,
    stored_href, without_userinfo,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (cut, rest) = data.split_first().map_or((0, data), |(c, r)| (*c as usize, r));
    let cut = cut.min(rest.len());
    let a = String::from_utf8_lossy(&rest[..cut]);
    let b = String::from_utf8_lossy(&rest[cut..]);
    let out = resolve(Some(&a), &b);
    let _ = resolve(None, &b);
    let _ = (scheme(&a), host(&a), fragment(&a), without_userinfo(&a), stored_href(&a));
    let _ = (scheme(&out), host(&out), stored_href(&out));
    let _ = same_document(&out, Some(&a));
    // `data:` URLs: the size counted without decoding is the size decoded, and the stored form
    // agrees with the header.
    for u in [&*a, &*b, &*out] {
        let _ = stored_href(u);
        let decoded = decode_data_url(u, 1 << 16);
        match data_url(u) {
            Some(d) if d.decoded_len <= 1 << 16 => {
                assert_eq!(decoded.map(|v| v.len()), Ok(d.decoded_len));
            }
            Some(d) => assert_eq!(
                decoded,
                Err(DataUrlError::TooLarge {
                    size: d.decoded_len,
                    max: 1 << 16
                })
            ),
            None => assert_eq!(decoded, Err(DataUrlError::Malformed)),
        }
    }
    let with_head = format!("data:{a},{b}");
    let _ = (data_url(&with_head), decode_data_url(&with_head, 1 << 16));
    // The result of a resolution has no user information left after `without_userinfo`.
    assert!(!host(&without_userinfo(&out)).is_some_and(|h| h.contains('@')));

    // A clean absolute address (lower case host, plain segments) resolves to itself.
    let seg: String = b
        .chars()
        .filter(char::is_ascii_lowercase)
        .take(12)
        .collect();
    let abs = format!("http://{seg}.example/{seg}/{seg}?{seg}#{seg}");
    assert_eq!(resolve(None, &abs), abs);
    assert_eq!(resolve(Some(&a), &abs), abs);
});
