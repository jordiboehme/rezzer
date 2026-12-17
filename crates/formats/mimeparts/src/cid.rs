// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `cid:` addresses (RFC 2392).
//!
//! RFC 2392 section 2: a `cid` URL becomes the Content-ID it names by removing the `cid:`
//! prefix and decoding the `%` escapes. A Content-ID is a message id (RFC 5322 3.6.4):
//! `id-left "@" id-right`. Its left side compares with case, its right side (a domain)
//! without; the `cid` scheme compares without case, as every URL scheme does.
//!
//! Both sides are brought to one key: the id without angle brackets, the part after the
//! domain `@` lowercased (ASCII). The domain `@` is the last `@`, or for a domain literal
//! (`a@[...]`) the `@` before its `[`. An id without `@` keeps its case.
//!
//! A `%` that does not start two hex digits is malformed: the address names no Content-ID
//! and matches nothing (`percent-encoding` would keep it as written, which could match an
//! id the writer did not mean). An empty id matches nothing either.

/// The comparison key of a Content-ID, given with or without angle brackets.
pub(crate) fn id_key(content_id: &str) -> Option<Vec<u8>> {
    let id = content_id.trim();
    let id = id
        .strip_prefix('<')
        .and_then(|id| id.strip_suffix('>'))
        .unwrap_or(id);
    key(id.as_bytes().to_vec())
}

/// The comparison key of a `cid:` address; `None` when it is not one, or malformed.
pub(crate) fn reference_key(reference: &str) -> Option<Vec<u8>> {
    let reference = reference.trim();
    let scheme = reference.get(..4)?;
    if !scheme.eq_ignore_ascii_case("cid:") {
        return None;
    }
    let encoded = reference.get(4..)?.as_bytes();
    if !well_formed(encoded) {
        return None;
    }
    key(percent_encoding::percent_decode(encoded).collect())
}

/// Whether every `%` starts two hex digits.
fn well_formed(encoded: &[u8]) -> bool {
    crate::work::add(encoded.len() as u64);
    let mut rest = encoded;
    while let Some(at) = rest.iter().position(|&b| b == b'%') {
        match rest.get(at + 1..at + 3) {
            Some([high, low]) if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                rest = &rest[at + 3..];
            }
            _ => return false,
        }
    }
    true
}

fn key(mut id: Vec<u8>) -> Option<Vec<u8>> {
    crate::work::add(id.len() as u64 + 1);
    if id.is_empty() {
        return None;
    }
    let at = if id.ends_with(b"]") {
        id.windows(2).rposition(|w| w == b"@[")
    } else {
        id.iter().rposition(|&b| b == b'@')
    };
    if let Some(at) = at {
        id[at + 1..].make_ascii_lowercase();
    }
    Some(id)
}

/// Whether the `cid:` address `reference` names the part with this Content-ID (given with
/// or without angle brackets), by RFC 2392: the `cid:` prefix removed (any case), `%`
/// escapes decoded, the left side compared with case and the domain without. A malformed
/// `%` sequence, an empty id or an address that is not `cid:` never matches.
pub fn cid_matches(reference: &str, content_id: &str) -> bool {
    match (reference_key(reference), id_key(content_id)) {
        (Some(reference), Some(id)) => reference == id,
        _ => false,
    }
}
