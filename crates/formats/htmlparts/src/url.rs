// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addresses as strings: the RFC 3986 section 5.2 resolver and the stored forms of an address.
//!
//! Everything here is pure string work. Nothing is fetched, opened or looked up, whatever the
//! scheme says (`file:`, `javascript:` and `data:` are text like any other). The work is linear
//! in the input: each pass over a string counts its bytes in [`crate::work_steps`], and dot
//! segments are removed with one stack, not by rewriting the path.
//!
//! Addresses are data from the file. The functions return them as written, apart from the
//! changes the docs name, so a result can hold quotes, `<`, `>`, `\`, Unicode line separators
//! and bidirectional controls: every writer that puts an address into Markdown, frontmatter
//! or JSON escapes it.

use crate::work;

/// Schemes whose path and authority read `\` as `/` in a browser (the WHATWG URL standard's
/// special schemes).
const SPECIAL: [&str; 6] = ["http", "https", "ftp", "file", "ws", "wss"];

/// Longest media type kept in the stored form of a `data:` address. Reason: real types are
/// under 100 bytes; a longer text is not a type and may carry payload.
const MAX_DATA_TYPE_BYTES: usize = 100;

fn is_special(scheme: &str) -> bool {
    SPECIAL.iter().any(|s| scheme.eq_ignore_ascii_case(s))
}

/// Removes leading and trailing C0 controls and spaces, and every tab and line break, as a
/// browser does before it reads an address.
fn clean(s: &str) -> String {
    work::add(s.len() as u64);
    s.trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// The scheme of `s` as written, if it starts with one (`ALPHA *( ALPHA / DIGIT / + / - / . )`
/// and `:` before any `/`, `?` or `#`). Returns the scheme and the rest after the colon.
fn split_scheme(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    if !b.first()?.is_ascii_alphabetic() {
        return None;
    }
    for (i, &c) in b.iter().enumerate() {
        match c {
            b':' => return Some((&s[..i], &s[i + 1..])),
            c if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.') => {}
            _ => return None,
        }
    }
    None
}

/// Replaces `\` with `/` before the query or fragment (the part a browser reads as authority
/// and path of a special scheme).
fn fix_backslashes(s: String) -> String {
    if !s.contains('\\') {
        return s;
    }
    work::add(s.len() as u64);
    let end = s.find(['?', '#']).unwrap_or(s.len());
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..end].replace('\\', "/"));
    out.push_str(&s[end..]);
    out
}

/// The parts of an address, by the generic syntax of RFC 3986 appendix B.
struct Parts<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

fn parse(s: &str) -> Parts<'_> {
    let (rest, fragment) = match s.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (s, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (rest, None),
    };
    let (scheme, rest) = match split_scheme(rest) {
        Some((sc, r)) => (Some(sc), r),
        None => (None, rest),
    };
    let (authority, path) = match rest.strip_prefix("//") {
        Some(r) => {
            let end = r.find('/').unwrap_or(r.len());
            (Some(&r[..end]), &r[end..])
        }
        None => (None, rest),
    };
    Parts {
        scheme,
        authority,
        path,
        query,
        fragment,
    }
}

/// RFC 3986 5.2.4 with one stack: linear in the path.
fn remove_dot_segments(path: &str) -> String {
    work::add(path.len() as u64);
    let rooted = path.starts_with('/');
    let body = if rooted { &path[1..] } else { path };
    let mut out: Vec<&str> = Vec::new();
    let mut parts = body.split('/').peekable();
    while let Some(seg) = parts.next() {
        let last = parts.peek().is_none();
        match seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                out.pop();
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    let mut s = String::with_capacity(path.len());
    if rooted {
        s.push('/');
    }
    s.push_str(&out.join("/"));
    s
}

/// The host part of an authority is lowercased (ASCII only; the user information stays).
fn lower_authority(auth: &str) -> String {
    match auth.rsplit_once('@') {
        Some((user, host)) => format!("{user}@{}", host.to_ascii_lowercase()),
        None => auth.to_ascii_lowercase(),
    }
}

fn assemble(
    scheme: Option<&str>,
    authority: Option<&str>,
    path: &str,
    query: Option<&str>,
    fragment: Option<&str>,
) -> String {
    let mut out = String::with_capacity(path.len() + 64);
    if let Some(s) = scheme {
        out.push_str(s);
        out.push(':');
    }
    if let Some(a) = authority {
        out.push_str("//");
        out.push_str(&lower_authority(a));
    }
    out.push_str(path);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    work::add(out.len() as u64);
    out
}

/// Dots come out of a path that can be read as a hierarchy (it has an authority or starts
/// with `/`); an opaque path such as `alert(1)` or `a/../b` of `javascript:` stays as it is.
fn tidy(path: &str, has_authority: bool) -> String {
    if has_authority || path.starts_with('/') {
        remove_dot_segments(path)
    } else {
        path.to_owned()
    }
}

/// Resolves `reference` against `base` by RFC 3986 section 5.2 (strict), with the WHATWG
/// quirks that decide what a browser would open: leading and trailing C0 controls and spaces
/// and every tab and line break are removed, `\` counts as `/` in the authority and path of
/// `http`, `https`, `ftp`, `file`, `ws` and `wss` addresses, and the host is lowercased. Nothing
/// else is normalised (scheme case, port, percent escapes, the query stay as written).
///
/// A base without a scheme is ignored. Without a base, a reference without a scheme comes back
/// cleaned and relative, as written. Pure string work: nothing is fetched or opened, and a
/// `file:`, `javascript:` or UNC address is only text. The result can hold quotes, `<`, `>`,
/// `\`, line separators and bidirectional controls; writers escape.
pub fn resolve(base: Option<&str>, reference: &str) -> String {
    let r = clean(reference);
    let base = base.map(clean).filter(|b| split_scheme(b).is_some());
    let base_special = base
        .as_deref()
        .and_then(split_scheme)
        .map(|(s, _)| is_special(s));
    let eff_special = match split_scheme(&r) {
        Some((s, _)) => Some(is_special(s)),
        None => base_special,
    };
    let r = if eff_special == Some(true) {
        fix_backslashes(r)
    } else {
        r
    };
    let rp = parse(&r);
    let Some(base) = base else {
        if rp.scheme.is_none() {
            return r;
        }
        let path = tidy(rp.path, rp.authority.is_some());
        return assemble(rp.scheme, rp.authority, &path, rp.query, rp.fragment);
    };
    let base = if base_special == Some(true) {
        fix_backslashes(base)
    } else {
        base
    };
    let bp = parse(&base);

    if rp.scheme.is_some() {
        let path = tidy(rp.path, rp.authority.is_some());
        return assemble(rp.scheme, rp.authority, &path, rp.query, rp.fragment);
    }
    if rp.authority.is_some() {
        let path = tidy(rp.path, true);
        return assemble(bp.scheme, rp.authority, &path, rp.query, rp.fragment);
    }
    let (path, query) = if rp.path.is_empty() {
        (bp.path.to_owned(), rp.query.or(bp.query))
    } else if rp.path.starts_with('/') {
        (tidy(rp.path, bp.authority.is_some()), rp.query)
    } else {
        let merged = if bp.authority.is_some() && bp.path.is_empty() {
            format!("/{}", rp.path)
        } else {
            let dir = bp.path.rfind('/').map_or(0, |i| i + 1);
            format!("{}{}", &bp.path[..dir], rp.path)
        };
        (tidy(&merged, bp.authority.is_some()), rp.query)
    };
    assemble(bp.scheme, bp.authority, &path, query, rp.fragment)
}

/// The scheme of an address, lowercased.
pub fn scheme(url: &str) -> Option<String> {
    split_scheme(url).map(|(s, _)| s.to_ascii_lowercase())
}

/// The range of the authority in `url` (after `//`, up to `/`, `?`, `#`, and `\` for the
/// special schemes), if it has one.
fn authority_range(url: &str) -> Option<(usize, usize)> {
    let (sc, rest) = split_scheme(url)?;
    let start = sc.len() + 1;
    let r = rest.strip_prefix("//")?;
    let special = is_special(sc);
    let end = r
        .find(|c| matches!(c, '/' | '?' | '#') || (special && c == '\\'))
        .unwrap_or(r.len());
    Some((start + 2, start + 2 + end))
}

/// The host of an address, lowercased, without user information and port (an IPv6 address keeps
/// its brackets); `None` for an address without an authority or with an empty host.
pub fn host(url: &str) -> Option<String> {
    let (a, b) = authority_range(url)?;
    let auth = url.get(a..b)?;
    let hostport = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(i) => &hostport[..=i],
            None => hostport,
        }
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// The fragment of an address (after the first `#`), as written.
pub fn fragment(url: &str) -> Option<&str> {
    url.split_once('#').map(|(_, f)| f)
}

/// The address with the whole user information (`user:password@`) removed from its
/// authority, as `downloaded_from` does. Anything without an authority comes back unchanged.
pub fn without_userinfo(url: &str) -> String {
    work::add(url.len() as u64);
    if let Some((a, b)) = authority_range(url)
        && let Some(auth) = url.get(a..b)
        && let Some(at) = auth.rfind('@')
    {
        return format!("{}{}", &url[..a], &url[a + at + 1..]);
    }
    url.to_owned()
}

/// True when `url` points into the document itself: it is only a fragment (or empty), or it
/// equals `page` apart from the fragment. `page` is the document's own address for this read
/// (the resolved `base href`, else the input's base), never the saved-from address.
pub fn same_document(url: &str, page: Option<&str>) -> bool {
    let u = url.split('#').next().unwrap_or("");
    if u.is_empty() {
        return true;
    }
    page.is_some_and(|p| p.split('#').next().unwrap_or("") == u)
}

/// The form of an `href` that is stored in the model. A `javascript:` address becomes
/// `javascript:` (the script is never kept); a `data:` address becomes
/// `data:<type>;<n> bytes` with the decoded length of its payload (the type is `text/plain`
/// when the address names none that is a media type); any other address comes back with its
/// user information removed. The input is cleaned like a browser would (so a tab inside
/// `java<TAB>script:` does not hide the scheme).
pub fn stored_href(href: &str) -> String {
    let h = clean(href);
    match split_scheme(&h).map(|(s, r)| (s.to_ascii_lowercase(), r)) {
        Some((s, _)) if matches!(s.as_str(), "javascript" | "vbscript" | "livescript") => {
            format!("{s}:")
        }
        Some((s, rest)) if s == "data" => data_form(rest),
        _ => without_userinfo(&h),
    }
}

fn data_form(rest: &str) -> String {
    let (meta, payload) = rest.split_once(',').unwrap_or((rest, ""));
    let mut parts = meta.split(';');
    let ty = parts.next().unwrap_or("").trim();
    let base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let ty = if is_media_type(ty) { ty } else { "text/plain" };
    work::add(payload.len() as u64);
    let n = if base64 {
        // Percent escapes are decoded first: `%2B` is the base64 character `+`.
        let alphabet = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_');
        let p = payload.as_bytes();
        let (mut c, mut i) = (0, 0);
        while i < p.len() {
            let hex = |k: usize| p.get(i + k).and_then(|&h| char::from(h).to_digit(16));
            let (byte, step) = match (p[i], hex(1), hex(2)) {
                (b'%', Some(h), Some(l)) => ((h * 16 + l) as u8, 3),
                (b, _, _) => (b, 1),
            };
            c += usize::from(alphabet(byte));
            i += step;
        }
        c * 3 / 4
    } else {
        let b = payload.as_bytes();
        let mut n = 0;
        let mut i = 0;
        while i < b.len() {
            let esc = b[i] == b'%'
                && b.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
            i += if esc { 3 } else { 1 };
            n += 1;
        }
        n
    };
    format!("data:{ty};{n} bytes")
}

fn is_media_type(t: &str) -> bool {
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    t.len() <= MAX_DATA_TYPE_BYTES && t.split_once('/').is_some_and(|(a, b)| token(a) && token(b))
}
