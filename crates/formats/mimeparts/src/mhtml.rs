// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding the root page of an MHTML file and the parts its references name (RFC 2557).
//!
//! The index is built once, when the message is parsed, so a page with thousands of
//! references costs one hash lookup each, not a scan of the parts. Addresses are compared
//! as given: the caller resolves a reference against the page's base before it asks
//! (mimeparts does not depend on the HTML crates, and nothing here touches a file or the
//! network).

use std::collections::HashMap;

use crate::{Inner, Message, Part, cid};

/// The lookup tables of a message. Built from the parts at parse time; the parts of a
/// [`Message`] are public, so a caller may change them: a lookup then checks that the part
/// it finds still carries the key asked for, and finds nothing if not.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Index {
    /// Content-ID key (see `cid`) to the first part with it.
    by_cid: HashMap<Vec<u8>, usize>,
    /// Content-Location as written to the first part with it.
    by_location: HashMap<String, usize>,
    /// Content-Location in its serialised form ([`location_key`]) to the first part with it.
    by_location_key: HashMap<String, usize>,
    /// The Content-ID keys and the Content-Location keys of the header lines inside a
    /// multipart that was not opened, to that multipart and the header block inside it.
    inner_cid: HashMap<Vec<u8>, (usize, u32)>,
    inner_location: HashMap<String, (usize, u32)>,
    /// The root block of each multipart that was not opened ([`root_block`]), by its place.
    root_block: HashMap<usize, u32>,
    root: Option<usize>,
}

impl std::fmt::Debug for Index {
    // The maps are left out: their order is not stable, and they repeat the parts.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("cids", &self.by_cid.len())
            .field("locations", &self.by_location.len())
            .field("inner", &(self.inner_cid.len() + self.inner_location.len()))
            .field("root", &self.root)
            .finish()
    }
}

impl Index {
    /// Indexes `parts`. `start` and `root_type` are the `start` and `type` parameters of
    /// the top `multipart/related`, when given.
    pub(crate) fn build(parts: &[Part], start: Option<&str>, root_type: Option<&str>) -> Index {
        let mut index = Index::default();
        for (at, part) in parts.iter().enumerate() {
            if let Some(key) = part.content_id.as_deref().and_then(cid::id_key) {
                index.by_cid.entry(key).or_insert(at);
            }
            if let Some(location) = &part.content_location {
                crate::work::add(location.len() as u64 + 1);
                index.by_location.entry(location.clone()).or_insert(at);
                index
                    .by_location_key
                    .entry(location_key(location))
                    .or_insert(at);
            }
            if part.cut.is_some() && part.media_type.starts_with("multipart/") {
                index.root_block.insert(at, root_block(part));
            }
            for inner in part.inner() {
                match inner {
                    Inner::Id(id, block) => {
                        if let Some(key) = cid::id_key(id) {
                            index.inner_cid.entry(key).or_insert((at, *block));
                        }
                    }
                    Inner::Location(l, block) => {
                        index
                            .inner_location
                            .entry(location_key(l))
                            .or_insert((at, *block));
                    }
                }
            }
        }
        // RFC 2557 section 7: the root is the part `start` names, else the first part;
        // a saved page's first part is its HTML, so the first part of the root's type
        // (`type`, else text/html) is taken, which also skips a leading style sheet.
        let started = start
            .and_then(cid::id_key)
            .and_then(|key| index.by_cid.get(&key).copied());
        let wanted = root_type.map(str::to_ascii_lowercase);
        let of_type = |media: &str| {
            crate::work::add(parts.len() as u64);
            parts.iter().position(|p| p.media_type == media)
        };
        index.root = started
            .or_else(|| wanted.as_deref().and_then(of_type))
            .or_else(|| of_type("text/html"));
        index
    }
}

/// The part a reference names ([`Message::find`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found<'a> {
    pub part: &'a Part,
    /// For a multipart that was not opened, found by a name inside it: the header block that
    /// holds the name, counted from 1 in that multipart. The names of one block name one part,
    /// so a caller counts the parts a page names by `(part.id, inner)`. Found by its own
    /// Content-ID or Content-Location, such a multipart stands for its root (RFC 2387): the
    /// block whose Content-ID its `start` parameter names, else the first block. `None` for
    /// any other part.
    pub inner: Option<u32>,
}

/// The root block of a multipart that was not opened (RFC 2387): the header block whose
/// Content-ID its `start` parameter names, else the first block. One pass over the names
/// inside it, done once when the index is built.
fn root_block(part: &Part) -> u32 {
    crate::work::add(part.inner().len() as u64 + 1);
    let Some(key) = part
        .params
        .iter()
        .find(|(n, _)| n == "start")
        .and_then(|(_, v)| cid::id_key(v))
    else {
        return 1;
    };
    part.inner()
        .iter()
        .find_map(|i| match i {
            Inner::Id(id, block) if cid::id_key(id).as_ref() == Some(&key) => Some(*block),
            _ => None,
        })
        .unwrap_or(1)
}

impl Message {
    /// The root page: the part the top multipart's `start` parameter names, else the first
    /// part of its `type` parameter's type, else the first `text/html` part.
    pub fn root_html(&self) -> Option<&Part> {
        self.index.root.and_then(|at| self.parts.get(at))
    }

    /// The first part with this Content-ID (given with or without angle brackets; the
    /// domain compares without case).
    pub fn by_content_id(&self, cid: &str) -> Option<&Part> {
        self.by_cid_key(&cid::id_key(cid)?).map(|f| f.part)
    }

    /// The first part whose Content-Location is exactly `location`. The whole string is
    /// compared, so a fragment (`#top`) or a query that the part's address lacks makes it
    /// miss: the caller resolves a reference and strips its fragment before it asks.
    ///
    /// When no part has the address exactly, the address is compared in its serialised form
    /// ([`location_key`]): a page that writes `a b.png`, `ü.png` or an uppercase host finds
    /// the part a saving tool stored as `a%20b.png`, `%C3%BC.png` or with a lowercase host.
    /// Last, a multipart that was not opened is found by a Content-Location inside it; it has
    /// no bytes and its [`Part::cut`] says why.
    pub fn by_location(&self, location: &str) -> Option<&Part> {
        self.find_location(location).map(|f| f.part)
    }

    /// A part found by its own Content-ID or Content-Location (see [`Found::inner`]): a
    /// multipart that was not opened stands for its root block, looked up in the index.
    fn own<'m>(&'m self, part: &'m Part, at: usize) -> Found<'m> {
        let inner = (part.cut.is_some() && part.media_type.starts_with("multipart/"))
            .then(|| self.index.root_block.get(&at).copied().unwrap_or(1));
        Found { part, inner }
    }

    fn find_location(&self, location: &str) -> Option<Found<'_>> {
        crate::work::add(location.len() as u64 + 1);
        if let Some(&at) = self.index.by_location.get(location) {
            let part = self.parts.get(at)?;
            // A stale index (the public parts changed since parse) finds nothing rather
            // than the wrong part.
            return (part.content_location.as_deref() == Some(location))
                .then(|| self.own(part, at));
        }
        let key = location_key(location);
        if let Some(&at) = self.index.by_location_key.get(&key) {
            let part = self.parts.get(at)?;
            let current = part.content_location.as_deref().map(location_key);
            return (current.as_deref() == Some(key.as_str())).then(|| self.own(part, at));
        }
        let &(at, block) = self.index.inner_location.get(&key)?;
        let part = self.parts.get(at)?;
        part.cut.is_some().then_some(Found {
            part,
            inner: Some(block),
        })
    }

    /// The part the index holds for a Content-ID key, if it still carries that key; else a
    /// multipart that was not opened and holds the key in a header line inside it.
    fn by_cid_key(&self, key: &[u8]) -> Option<Found<'_>> {
        if let Some(&at) = self.index.by_cid.get(key) {
            let part = self.parts.get(at)?;
            let current = part.content_id.as_deref().and_then(cid::id_key)?;
            return (current == key).then(|| self.own(part, at));
        }
        let &(at, block) = self.index.inner_cid.get(key)?;
        let part = self.parts.get(at)?;
        part.cut.is_some().then_some(Found {
            part,
            inner: Some(block),
        })
    }

    /// The part a reference names: a `cid:` address (`written`, the address as the page
    /// wrote it) by its Content-ID, any other by `resolved`, the address resolved against
    /// the page's base. Cut parts are found too; their `bytes()` is `None`.
    pub fn lookup(&self, written: &str, resolved: &str) -> Option<&Part> {
        self.find(written, resolved).map(|f| f.part)
    }

    /// [`Message::lookup`], and for a multipart that was not opened, which header block
    /// inside it holds the name.
    pub fn find(&self, written: &str, resolved: &str) -> Option<Found<'_>> {
        let trimmed = written.trim();
        let is_cid = trimmed
            .get(..4)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:"));
        if is_cid {
            self.by_cid_key(&cid::reference_key(trimmed)?)
        } else {
            self.find_location(resolved)
        }
    }
}

/// The longest host label turned into its ASCII form, in characters. Reason: RFC 1035 2.3.4
/// allows a DNS label 63 octets, so a longer label names no host; and the encoder's work grows
/// with the square of a label's length. A longer label is compared as written: a miss, never
/// a wrong part.
pub const MAX_HOST_LABEL_CHARS: usize = 63;

/// An address in the form URL serialisation gives it (WHATWG URL), for comparing a page's
/// reference with a part's Content-Location: the scheme and the host lowercased, a host with
/// non-ASCII characters (written, or percent-encoded as UTF-8) in its ASCII form (each such
/// label lowercased and Punycode-encoded with `xn--`, RFC 3492; the full IDNA mapping of UTS 46
/// is not applied), white space,
/// controls, non-ASCII characters (as UTF-8) and the characters `"<>`{}` percent-encoded, and
/// the hex digits of every escape uppercased. Nothing is decoded: `%2F` never becomes a path
/// step, and `%41` stays apart from `A`, as a browser keeps them.
pub fn location_key(address: &str) -> String {
    crate::work::add(1 + address.len() as u64 / 16);
    let t = address.trim();
    let scheme_end = t.find(':').filter(|&i| {
        i > 0
            && t[..i].starts_with(|c: char| c.is_ascii_alphabetic())
            && t[..i]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    if let Some(i) = scheme_end {
        out.push_str(&t[..=i].to_ascii_lowercase());
        rest = &t[i + 1..];
        if let Some(after) = rest.strip_prefix("//") {
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let (authority, tail) = after.split_at(end);
            out.push_str("//");
            match authority.rsplit_once('@') {
                Some((user, host)) => {
                    escape(user, &mut out);
                    out.push('@');
                    push_host(host, &mut out);
                }
                None => push_host(authority, &mut out),
            }
            rest = tail;
        }
    }
    escape(rest, &mut out);
    out
}

/// Writes a host (with its port, if any) in the form [`location_key`] compares.
fn push_host(host: &str, out: &mut String) {
    let decoded;
    let host = if host.contains('%') {
        decoded = percent_encoding::percent_decode_str(host).decode_utf8();
        match &decoded {
            // Only a host that decodes to non-ASCII text is read decoded; any other stays
            // as written, as before.
            Ok(text) if !text.is_ascii() => text.as_ref(),
            _ => host,
        }
    } else {
        host
    };
    if host.is_ascii() {
        out.push_str(&host.to_ascii_lowercase());
        return;
    }
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => (name, Some(port)),
        _ => (host, None),
    };
    // The full stops UTS 46 maps to a dot separate labels too.
    for (i, label) in name
        .split(['.', '\u{3002}', '\u{FF0E}', '\u{FF61}'])
        .enumerate()
    {
        crate::work::add(1 + label.len() as u64 / 16);
        if i > 0 {
            out.push('.');
        }
        if label.is_ascii() {
            out.push_str(&label.to_ascii_lowercase());
            continue;
        }
        let lower: Vec<char> = label.chars().flat_map(char::to_lowercase).collect();
        let ascii = (lower.len() <= MAX_HOST_LABEL_CHARS)
            .then(|| punycode(&lower))
            .flatten();
        match ascii {
            Some(a) => {
                out.push_str("xn--");
                out.push_str(&a);
            }
            None => out.extend(lower),
        }
    }
    if let Some(port) = port {
        out.push(':');
        out.push_str(port);
    }
}

/// The Punycode form of a label (RFC 3492 section 6.3, its parameters from section 5): the
/// basic characters in order, a hyphen when there are any, then the insertions as
/// generalized variable-length integers. `None` on an overflow, which a label of at most
/// [`MAX_HOST_LABEL_CHARS`] characters never reaches.
fn punycode(input: &[char]) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    const INITIAL_BIAS: u32 = 72;
    const INITIAL_N: u32 = 128;
    let digit = |d: u32| -> char {
        // 0 to 25 are a to z, 26 to 35 are 0 to 9.
        char::from(if d < 26 {
            b'a' + d as u8
        } else {
            b'0' + (d - 26) as u8
        })
    };
    let adapt = |delta: u32, points: u32, first: bool| -> u32 {
        let mut delta = if first { delta / DAMP } else { delta / 2 };
        delta += delta / points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) / 2 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + (BASE - TMIN + 1) * delta / (delta + SKEW)
    };
    crate::work::add(input.len() as u64);
    let mut out: String = input.iter().filter(|c| c.is_ascii()).collect();
    let basic = out.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    let total = input.len() as u32;
    while handled < total {
        crate::work::add(input.len() as u64);
        let m = input.iter().map(|&c| c as u32).filter(|&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in input {
            let c = c as u32;
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(out)
}

/// Percent-encodes what URL serialisation encodes and uppercases the hex of the escapes.
fn escape(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            out.push('%');
            out.push(b[i + 1].to_ascii_uppercase() as char);
            out.push(b[i + 2].to_ascii_uppercase() as char);
            i += 3;
            continue;
        }
        if c <= b' ' || c >= 0x7f || matches!(c, b'"' | b'<' | b'>' | b'`' | b'{' | b'}') {
            out.push('%');
            out.push(HEX[usize::from(c >> 4)] as char);
            out.push(HEX[usize::from(c & 15)] as char);
        } else {
            out.push(c as char);
        }
        i += 1;
    }
}
