// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addresses as strings: the resolver (WHATWG for special schemes, RFC 3986 section 5.2 for the
//! rest) and the stored forms of an address.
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

/// A base address read once, so that each address resolved against it costs its own length
/// plus the copy of the base the result holds, not a new reading of the base.
///
/// The base is cleaned as [`resolve`] cleans an address; a special scheme's authority in any
/// form a browser reads (`https:h/`, `https:/u@h`) is written as `scheme://host` without its
/// login, `\` counts as `/` before the query of a special scheme, the host is lowercased, dot
/// segments leave a hierarchical path and the fragment is dropped. [`Base::as_str`] is then
/// exactly the address an in-page link (`#x`) resolves to, less its fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// The document address, as described above.
    text: String,
    /// `text` without the user information of its authority (only a non-special scheme still
    /// has one).
    bare: Option<String>,
    /// The scheme as written.
    scheme: String,
    special: bool,
    /// The authority, its host lowercased.
    authority: Option<String>,
    path: String,
    query: Option<String>,
}

impl Base {
    /// The base read from `raw`; `None` when it has no scheme (such a base is ignored, as
    /// [`resolve`] ignores it).
    pub fn new(raw: &str) -> Option<Base> {
        let b = clean(raw);
        let (sc, _) = split_scheme(&b)?;
        let special = is_special(sc);
        // A base in an authority-less form (`https:u@h/`) is read as the authority it is.
        let b = normalize_authority(&b).unwrap_or(b);
        let b = if special { fix_backslashes(b) } else { b };
        let p = parse(&b);
        let scheme = p.scheme?.to_owned();
        let authority = p.authority.map(lower_authority);
        let path = tidy(p.path, p.authority.is_some());
        let query = p.query.map(str::to_owned);
        let text = assemble(Some(&scheme), authority.as_deref(), &path, p.query, None);
        let bare = Some(without_userinfo(&text)).filter(|t| *t != text);
        Some(Base {
            text,
            bare,
            scheme,
            special,
            authority,
            path,
            query,
        })
    }

    /// The document address (see [`Base`]).
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The document address without user information.
    pub fn bare(&self) -> &str {
        self.bare.as_deref().unwrap_or(&self.text)
    }

    /// True when the document address has user information (only a non-special scheme keeps
    /// it), so [`Base::bare`] differs from [`Base::as_str`].
    pub fn has_login(&self) -> bool {
        self.bare.is_some()
    }
}

/// Resolves `reference` against `base` as a browser does (the WHATWG URL standard for special
/// schemes, RFC 3986 section 5.2 for the rest): leading and trailing C0 controls and spaces
/// and every tab and line break are removed, `\` counts as `/` in the authority and path of
/// `http`, `https`, `ftp`, `file`, `ws` and `wss` addresses, the host is lowercased, a special
/// scheme (not `file`) equal to the base's and not followed by two slashes is relative
/// (`https:/p` on an `https` base is a path), and a base written without slashes
/// (`https:h/`) is read as the authority it is. Any other special address (not `file`) has its
/// authority after any number of slashes, written after two (`https:/./u@k/x` is
/// `https://./u@k/x`, host `.`, as in a browser): the authority is read before dot segments
/// leave the path. Nothing else is normalised (scheme case, port, percent escapes, the query
/// stay as written).
///
/// A base without a scheme is ignored. Without a base, a reference without a scheme comes back
/// cleaned and relative, as written. Pure string work: nothing is fetched or opened, and a
/// `file:`, `javascript:` or UNC address is only text. The result can hold quotes, `<`, `>`,
/// `\`, line separators and bidirectional controls; writers escape.
///
/// This reads the base anew; for many addresses against one base, read it once with
/// [`Base::new`] and use [`resolve_with`].
pub fn resolve(base: Option<&str>, reference: &str) -> String {
    resolve_with(base.and_then(Base::new).as_ref(), reference)
}

/// [`resolve`] against a base read once: the work is the reference's length plus the copy of
/// the base the result holds.
pub fn resolve_with(base: Option<&Base>, reference: &str) -> String {
    let r = clean(reference);
    let eff_special = match split_scheme(&r) {
        Some((s, _)) => Some(is_special(s)),
        None => base.map(|b| b.special),
    };
    let r = if eff_special == Some(true) {
        fix_backslashes(r)
    } else {
        r
    };
    // A special scheme equal to the base's and not followed by two slashes is a relative
    // reference (WHATWG "special relative or authority"): `https:/p` on an `https` base is a
    // path, not a host.
    let r = match same_scheme_relative(base.map(|b| b.scheme.as_str()), &r) {
        Some(rest) => rest,
        None => authority_after_slashes(r, base.map(|b| b.scheme.as_str())),
    };
    let rp = parse(&r);
    let Some(b) = base else {
        if rp.scheme.is_none() {
            return r;
        }
        let path = tidy(rp.path, rp.authority.is_some());
        return assemble(rp.scheme, rp.authority, &path, rp.query, rp.fragment);
    };

    if rp.scheme.is_some() {
        let path = tidy(rp.path, rp.authority.is_some());
        return assemble(rp.scheme, rp.authority, &path, rp.query, rp.fragment);
    }
    let scheme = Some(b.scheme.as_str());
    if rp.authority.is_some() {
        let path = tidy(rp.path, true);
        return assemble(scheme, rp.authority, &path, rp.query, rp.fragment);
    }
    let has_authority = b.authority.is_some();
    let (path, query) = if rp.path.is_empty() {
        (b.path.clone(), rp.query.or(b.query.as_deref()))
    } else if rp.path.starts_with('/') {
        (tidy(rp.path, has_authority), rp.query)
    } else {
        let merged = if has_authority && b.path.is_empty() {
            format!("/{}", rp.path)
        } else {
            let dir = b.path.rfind('/').map_or(0, |i| i + 1);
            format!("{}{}", &b.path[..dir], rp.path)
        };
        (tidy(&merged, has_authority), rp.query)
    };
    assemble(scheme, b.authority.as_deref(), &path, query, rp.fragment)
}

/// A reference of a special scheme read as a browser reads its authority: after the scheme
/// (not `file`), or at the start of a reference without a scheme, any number of slashes leads
/// to the authority (WHATWG "special authority ignore slashes"), which is written after
/// exactly two. So the authority is read before dot segments leave the path: `https:/./u@k/x`
/// names the host `.` and the path `/u@k/x`, as in a browser, not the host `k`. The scheme is
/// the reference's, else the base's (`base_scheme`); `file` reads its host its own way and is
/// left as written. Backslashes of a special scheme are already slashes. A reference without a
/// scheme keeps a single leading slash (a path).
fn authority_after_slashes(r: String, base_scheme: Option<&str>) -> String {
    let wanted = |sc: &str| is_special(sc) && !sc.eq_ignore_ascii_case("file");
    let (prefix, rest) = match split_scheme(&r) {
        Some((sc, rest)) if wanted(sc) => (format!("{sc}:"), rest),
        Some(_) => return r,
        None if base_scheme.is_some_and(wanted) && r.starts_with("//") => {
            (String::new(), r.as_str())
        }
        None => return r,
    };
    let slashes = rest.len() - rest.trim_start_matches('/').len();
    if slashes == 2 {
        return r;
    }
    work::add(r.len() as u64);
    format!("{prefix}//{}", &rest[slashes..])
}

/// True when what `reference` resolves to depends on the base, for a base of the scheme
/// `base_scheme`: it has no scheme, or it names the base's own special scheme (not `file`)
/// without two slashes, which [`resolve`] reads as a path on the base. Any other reference
/// resolves the same on every base of that scheme. When the base is not known (it was not
/// used), a reference that needs it has no known target.
pub fn needs_base(base_scheme: &str, reference: &str) -> bool {
    let r = clean(reference);
    match split_scheme(&r) {
        None => true,
        Some((sc, _)) if is_special(sc) => {
            same_scheme_relative(Some(base_scheme), &fix_backslashes(r.clone())).is_some()
        }
        Some(_) => false,
    }
}

/// The reference without its scheme when it names the base's own special scheme (`base_scheme`)
/// and no authority (fewer than two slashes after the colon, backslashes read as slashes);
/// `None` otherwise. A rest that could be read as a scheme gets `./` in front.
fn same_scheme_relative(base_scheme: Option<&str>, r: &str) -> Option<String> {
    let bs = base_scheme?;
    let (rs, rest) = split_scheme(r)?;
    if !is_special(bs) || bs.eq_ignore_ascii_case("file") || !rs.eq_ignore_ascii_case(bs) {
        return None;
    }
    let slashes = rest
        .chars()
        .take(2)
        .take_while(|c| matches!(c, '/' | '\\'))
        .count();
    if slashes >= 2 {
        return None;
    }
    Some(if rest.is_empty() || rest.starts_with(['/', '?', '#']) {
        rest.to_owned()
    } else {
        format!("./{rest}")
    })
}

/// True when `reference` is a relative path on the base (see [`resolve`]) whose first
/// segments hold `@`, as `https:/user:pw@host/x` does on an `https` base. A browser reads that
/// as a path, not a login; the text is not an address worth storing, and a path with login
/// details in it must not be stored as it is.
pub fn login_in_relative_path(base: Option<&str>, reference: &str) -> bool {
    login_in_relative_path_with(base.and_then(Base::new).as_ref(), reference)
}

/// [`login_in_relative_path`] against a base read once.
pub fn login_in_relative_path_with(base: Option<&Base>, reference: &str) -> bool {
    let Some(rest) = relative_rest(base, &clean(reference)) else {
        return false;
    };
    rest.split(['?', '#']).next().unwrap_or("").contains('@')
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
    // A `data:` address is read in place: it can be 64 MiB, so it is not copied to be cleaned.
    let t = href.trim_matches(|c: char| c <= ' ');
    let mut head = t.bytes().filter(|c| !matches!(c, b'\t' | b'\n' | b'\r'));
    if b"data:"
        .iter()
        .all(|w| head.next().is_some_and(|c| c.eq_ignore_ascii_case(w)))
    {
        return data_form(t);
    }
    let h = clean(href);
    match split_scheme(&h).map(|(s, r)| (s.to_ascii_lowercase(), r)) {
        Some((s, _)) if matches!(s.as_str(), "javascript" | "vbscript" | "livescript") => {
            format!("{s}:")
        }
        _ => normalize_authority(&h).unwrap_or_else(|| without_userinfo(&h)),
    }
}

/// An authority a browser reads in an address, cut into its parts.
struct Auth<'a> {
    /// The text before the authority: the scheme, its colon and the slashes, or the slashes.
    prefix: &'a str,
    /// The scheme as written; `None` for a scheme-relative address.
    scheme: Option<&'a str>,
    /// The host and port, after the last `@`.
    hostport: &'a str,
    /// Whether the authority held login details (text before an `@`).
    login: bool,
    /// The rest: from the first `/`, `\`, `?` or `#` after the authority.
    tail: &'a str,
}

/// The authority of an address in every form a browser reads one: a special scheme (not `file`)
/// followed by no, one or more slashes or backslashes (`http:c.example/x`, `https:/u@h`,
/// `http:\\\\h`), or no scheme and two or more slashes or backslashes in any mix (`//h`,
/// `\\\\h`, `/\\h`), as the WHATWG parser's "special authority ignore slashes" state reads
/// them. This holds for an address with no base or a base of another scheme: [`resolve`] has
/// already turned a special scheme equal to the base's, without `//`, into a relative reference.
/// `None` when the address has no such authority.
fn authority_of(h: &str) -> Option<Auth<'_>> {
    work::add(h.len() as u64);
    let slash = |c: char| c == '/' || c == '\\';
    let (scheme, after) = match split_scheme(h) {
        Some((s, rest)) if is_special(s) && !s.eq_ignore_ascii_case("file") => {
            (Some(s), rest.trim_start_matches(slash))
        }
        Some(_) => return None,
        None => {
            let mut c = h.chars();
            if c.next().is_some_and(slash) && c.next().is_some_and(slash) {
                (None, h.trim_start_matches(slash))
            } else {
                return None;
            }
        }
    };
    let end = after.find(['/', '\\', '?', '#']).unwrap_or(after.len());
    let (authority, tail) = after.split_at(end);
    let at = authority.rfind('@');
    Some(Auth {
        prefix: &h[..h.len() - after.len()],
        scheme,
        hostport: at.map_or(authority, |at| &authority[at + 1..]),
        login: at.is_some(),
        tail,
    })
}

impl Auth<'_> {
    /// True when the host is one a browser accepts: not empty, not `.` or `..` (also written
    /// with `%2e`), no white space, control or forbidden host code point (`<`, `>`, `^`, `|`,
    /// `\`, `@`, `[` and `]` outside an IPv6 address). The port is not read.
    fn host_ok(&self) -> bool {
        let h = self.hostport;
        if let Some(rest) = h.strip_prefix('[') {
            return rest.contains(']');
        }
        let host = h.split(':').next().unwrap_or("");
        // `.` and `..` are dot segments, not names: no address can go to such a host. A
        // browser decodes `%2e` in a host to `.` first. The longest such form is `%2e%2e`, six
        // bytes, so a longer host is not looked at.
        let dots = host.len() <= 6 && {
            let d = host.to_ascii_lowercase().replace("%2e", ".");
            d == "." || d == ".."
        };
        !host.is_empty()
            && !dots
            && !host
                .chars()
                .any(|c| c <= ' ' || c == '\x7f' || "<>^|\\@[]".contains(c))
    }
}

/// The address with every authority a browser reads written as `scheme://host...` or
/// `//host...` and its login details removed; `None` when it has none (see [`authority_of`]).
fn normalize_authority(h: &str) -> Option<String> {
    let a = authority_of(h)?;
    Some(match a.scheme {
        Some(s) => format!("{s}://{}{}", a.hostport, a.tail),
        None => format!("//{}{}", a.hostport, a.tail),
    })
}

/// True when `address` (resolved) has an authority whose host is not valid (empty, white space,
/// forbidden characters): a browser fails such an address, so it has no target and no host.
pub fn host_invalid(address: &str) -> bool {
    authority_of(address).is_some_and(|a| !a.host_ok())
}

/// The `href` as the author wrote it, with only the login removed: no rewriting into a form
/// that names a host the link does not go to. A form the base reads as a path (a special scheme
/// equal to the base's, no `//`) and an address with no authority come back as written, apart
/// from what [`stored_href`] does for scripts, `data:` and non-special logins.
pub fn stored_written_href(base: Option<&str>, href: &str) -> String {
    stored_written_href_with(base.and_then(Base::new).as_ref(), href)
}

/// [`stored_written_href`] against a base read once.
pub fn stored_written_href_with(base: Option<&Base>, href: &str) -> String {
    let h = clean(href);
    if relative_rest(base, &h).is_some() {
        return h;
    }
    match authority_of(&h) {
        Some(a) if a.login => format!("{}{}{}", a.prefix, a.hostport, a.tail),
        Some(_) => h,
        None => stored_href(href),
    }
}

/// What [`same_scheme_relative`] gives for a cleaned reference, read as [`resolve`] reads it
/// (backslashes of a special scheme fixed first).
fn relative_rest(base: Option<&Base>, reference: &str) -> Option<String> {
    let r = if split_scheme(reference).is_some_and(|(s, _)| is_special(s)) {
        fix_backslashes(reference.to_owned())
    } else {
        reference.to_owned()
    };
    same_scheme_relative(base.map(|b| b.scheme.as_str()), &r)
}

/// The reason an address could not be resolved to something worth storing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// A path on the base's site that holds login-like text (`https:/user:pw@host/x` on an
    /// `https` base): not an authority, and not stored as it is.
    LoginInPath,
    /// An authority whose host is not valid (see [`host_invalid`]).
    BadHost,
}

/// [`resolve`] with the guard every caller needs: the address, or why it is not stored. Use
/// this and not `resolve` for any address that reaches the output.
pub fn resolve_checked(base: Option<&str>, reference: &str) -> Result<String, Unusable> {
    resolve_checked_with(base.and_then(Base::new).as_ref(), reference)
}

/// [`resolve_checked`] against a base read once: the work is the reference's length plus the
/// copy of the base the result holds.
pub fn resolve_checked_with(base: Option<&Base>, reference: &str) -> Result<String, Unusable> {
    if login_in_relative_path_with(base, reference) {
        return Err(Unusable::LoginInPath);
    }
    let r = resolve_with(base, reference);
    if host_invalid(&r) {
        return Err(Unusable::BadHost);
    }
    Ok(r)
}

fn data_form(href: &str) -> String {
    let Some(h) = head(href) else {
        return "data:".to_owned();
    };
    let essence = h.mime.split(';').next().unwrap_or("");
    let ty = if essence.len() <= MAX_DATA_TYPE_BYTES {
        essence
    } else {
        "text/plain"
    };
    match size(&h) {
        Some((_, n)) => format!("data:{ty};{n} bytes"),
        // The type is kept, the payload is not.
        None => format!("data:{ty};malformed"),
    }
}

/// The header of a `data:` URL and the size of its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataUrl {
    /// The media type as the URL standard serialises it: the essence in lower case, then the
    /// parameters (`;name=value`, names in lower case, first of a name wins). A type that does
    /// not parse is `text/plain;charset=US-ASCII`, as the standard has it.
    pub mime: String,
    /// True when the payload is base64 (`;base64` at the end of the header).
    pub base64: bool,
    /// The size of the decoded payload in bytes, counted without decoding.
    pub decoded_len: usize,
}

/// Why a `data:` URL was not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataUrlError {
    /// The decoded payload is larger than the caller allows. Nothing was decoded.
    TooLarge {
        /// The decoded size.
        size: usize,
        /// The limit.
        max: usize,
    },
    /// Not a `data:` URL, no comma, or a payload that is not valid base64.
    Malformed,
}

/// Longest media type text read in a header. Reason: real types are under 200 bytes with their
/// parameters; a longer header is not a type, and the standard's answer for a type that does
/// not parse is `text/plain;charset=US-ASCII`.
const MAX_MIME_HEADER_BYTES: usize = 4096;

/// The fallback type of the URL standard for a media type that does not parse.
const FALLBACK_MIME: &str = "text/plain;charset=US-ASCII";

fn is_http_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// The bytes of a payload after the URL standard's pre-processing: a tab or line break is
/// dropped, then `%XX` is decoded (a `%` without two hex digits stays). No copy is made.
struct Payload<'a> {
    src: std::iter::Copied<std::slice::Iter<'a, u8>>,
    back: [u8; 2],
    back_len: usize,
}

impl<'a> Payload<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            src: bytes.iter().copied(),
            back: [0; 2],
            back_len: 0,
        }
    }

    fn take(&mut self) -> Option<u8> {
        if self.back_len > 0 {
            self.back_len -= 1;
            return Some(self.back[self.back_len]);
        }
        self.src
            .by_ref()
            .find(|b| !matches!(b, b'\t' | b'\n' | b'\r'))
    }
}

impl Iterator for Payload<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        let b = self.take()?;
        if b != b'%' {
            return Some(b);
        }
        let h1 = self.take();
        let h2 = if h1.is_some() { self.take() } else { None };
        let hex = |h: Option<u8>| h.and_then(|h| char::from(h).to_digit(16));
        if let (Some(a), Some(b)) = (hex(h1), hex(h2)) {
            return Some((a * 16 + b) as u8);
        }
        // Not an escape: give the two bytes back, the first one out first.
        for h in [h2, h1].into_iter().flatten() {
            self.back[self.back_len] = h;
            self.back_len += 1;
        }
        Some(b'%')
    }
}

/// What the header and one pass over the payload say.
struct Scan<'a> {
    mime: String,
    base64: bool,
    body: &'a [u8],
    /// Base64 characters that carry data (the padding and white space are not among them).
    chars: usize,
    decoded_len: usize,
}

/// The header and the size of a `data:` URL, by the URL standard's "data: URL processor" up to
/// the decoding. Differences from the standard: none in the result; the payload is checked and
/// counted in one pass without being copied, so the size is known before anything is decoded.
fn scan(url: &str) -> Option<Scan<'_>> {
    let h = head(url)?;
    let (chars, decoded_len) = size(&h)?;
    Some(Scan {
        mime: h.mime,
        base64: h.base64,
        body: h.body,
        chars,
        decoded_len,
    })
}

/// The header of a `data:` URL, before the payload is looked at.
struct Head<'a> {
    mime: String,
    base64: bool,
    body: &'a [u8],
}

/// Reads the header: the cleaning of the URL parser without a copy, `data:`, the text up to
/// the first comma. The header is read as the serialised URL has it: a control or non-ASCII
/// byte is `%XX` text.
fn head(url: &str) -> Option<Head<'_>> {
    // C0 controls and spaces at both ends, the fragment cut off; tabs and line breaks are
    // dropped while reading.
    let t = url.trim_matches(|c: char| c <= ' ');
    let t = t.split('#').next().unwrap_or("");
    let b = t.as_bytes();
    work::add(b.len() as u64);
    let mut it = b
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, c)| !matches!(c, b'\t' | b'\n' | b'\r'));
    for want in b"data:" {
        if !it.next()?.1.eq_ignore_ascii_case(want) {
            return None;
        }
    }
    let mut header: Vec<u8> = Vec::new();
    let mut flag = Base64Flag::default();
    let mut too_long = false;
    let mut body_start = None;
    for (i, c) in it {
        if c == b',' {
            body_start = Some(i + 1);
            break;
        }
        let mut push = |x: u8| {
            if header.len() < MAX_MIME_HEADER_BYTES {
                header.push(x);
            } else {
                too_long = true;
            }
            flag.feed(x);
        };
        if !(0x20..0x7F).contains(&c) {
            for x in [b'%', HEX[usize::from(c >> 4)], HEX[usize::from(c & 15)]] {
                push(x);
            }
        } else {
            push(c);
        }
    }
    let body = &b[body_start?..];
    let (mime, base64) = if too_long {
        // Only the type falls back; the flag comes from the end of the header.
        (FALLBACK_MIME.to_owned(), flag.done())
    } else {
        // The header holds ASCII only (everything else was written as `%XX`).
        let h = std::str::from_utf8(&header).unwrap_or("");
        let (mime_text, base64) = split_base64(h);
        debug_assert_eq!(base64, flag.done());
        let mime_text = if mime_text.starts_with(';') {
            format!("text/plain{mime_text}")
        } else {
            mime_text.to_owned()
        };
        (
            parse_mime(&mime_text).unwrap_or_else(|| FALLBACK_MIME.to_owned()),
            base64,
        )
    };
    Some(Head { mime, base64, body })
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Decides, byte by byte, whether a header ends in `;base64` (any case, spaces allowed after
/// the `;`, white space at the end ignored). It keeps a state and no bytes, so a header of any
/// length is decided exactly: no run of spaces can push the `;` out of a buffer.
#[derive(Default)]
struct Base64Flag {
    state: FlagState,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum FlagState {
    /// Nothing that can lead to `;base64`.
    #[default]
    None,
    /// A `;` and then only spaces.
    Semicolon,
    /// This many characters of `base64` after the `;` and spaces (1 to 5).
    Matching(u8),
    /// `;base64` and then only white space.
    Done,
}

impl Base64Flag {
    fn feed(&mut self, c: u8) {
        const WORD: &[u8; 6] = b"base64";
        self.state = match (self.state, c) {
            (_, b';') => FlagState::Semicolon,
            (FlagState::Semicolon, b' ') => FlagState::Semicolon,
            (FlagState::Semicolon, c) if c.eq_ignore_ascii_case(&WORD[0]) => FlagState::Matching(1),
            (FlagState::Matching(n), c) if c.eq_ignore_ascii_case(&WORD[usize::from(n)]) => {
                if n == 5 {
                    FlagState::Done
                } else {
                    FlagState::Matching(n + 1)
                }
            }
            (FlagState::Done, c) if is_http_space(c) => FlagState::Done,
            _ => FlagState::None,
        };
    }

    fn done(&self) -> bool {
        self.state == FlagState::Done
    }
}

/// The number of base64 characters and of decoded bytes of the payload, or `None` when it is
/// not valid (for base64). One pass, no copy.
fn size(h: &Head<'_>) -> Option<(usize, usize)> {
    if !h.base64 {
        return Some((0, Payload::new(h.body).count()));
    }
    // Forgiving base64: white space is dropped, up to two `=` at the end go when the count is
    // a multiple of 4, a remainder of 1 or any other character is an error.
    let (mut total, mut run) = (0usize, 0usize);
    for c in Payload::new(h.body) {
        if is_http_space(c) {
            continue;
        }
        if c == b'=' {
            run += 1;
        } else if c.is_ascii_alphanumeric() || c == b'+' || c == b'/' {
            if run > 0 {
                return None;
            }
        } else {
            return None;
        }
        total += 1;
    }
    let strip = if total % 4 == 0 { run.min(2) } else { 0 };
    if run > strip {
        return None;
    }
    let chars = total - strip;
    if chars % 4 == 1 {
        return None;
    }
    Some((chars, chars * 3 / 4))
}

/// The header of a `data:` URL (its type, whether it is base64) and the decoded size of the
/// payload, without decoding it. `None` for anything the URL standard's processor fails on: not
/// a `data:` URL, no comma, or a base64 payload that is not valid. The payload is read through
/// once and not copied.
pub fn data_url(url: &str) -> Option<DataUrl> {
    let s = scan(url)?;
    Some(DataUrl {
        mime: s.mime,
        base64: s.base64,
        decoded_len: s.decoded_len,
    })
}

/// Decodes the payload of a `data:` URL (percent escapes first, then base64 when the header
/// says so, as the URL standard has it). The decoded size is known first: over `max` it is
/// `TooLarge` with the exact size and nothing is decoded; otherwise memory use is the result
/// plus a small constant.
pub fn decode_data_url(url: &str, max: usize) -> Result<Vec<u8>, DataUrlError> {
    let s = scan(url).ok_or(DataUrlError::Malformed)?;
    if s.decoded_len > max {
        return Err(DataUrlError::TooLarge {
            size: s.decoded_len,
            max,
        });
    }
    let mut out = Vec::with_capacity(s.decoded_len);
    if !s.base64 {
        out.extend(Payload::new(s.body));
        return Ok(out);
    }
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let (mut acc, mut bits, mut seen) = (0u32, 0u32, 0usize);
    for c in Payload::new(s.body) {
        if is_http_space(c) {
            continue;
        }
        if seen == s.chars {
            break;
        }
        seen += 1;
        acc = (acc << 6) | u32::from(value(c));
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    work::add(out.len() as u64);
    Ok(out)
}

/// Splits `;base64` off the end of a header (case-insensitive, spaces allowed after the `;`).
/// The header is stripped of white space first.
fn split_base64(h: &str) -> (&str, bool) {
    let h = h.trim_matches(|c: char| c.is_ascii() && is_http_space(c as u8));
    if let Some(i) = h.len().checked_sub(6)
        && h.is_char_boundary(i)
        && h[i..].eq_ignore_ascii_case("base64")
    {
        let before = h[..i].trim_end_matches(' ');
        if let Some(rest) = before.strip_suffix(';') {
            return (rest, true);
        }
    }
    (h, false)
}

/// The URL standard's "parse a MIME type" and its serialisation: `None` when it fails.
fn parse_mime(s: &str) -> Option<String> {
    let s = s.trim_matches(|c: char| c.is_ascii() && is_http_space(c as u8));
    let (ty, rest) = s.split_once('/')?;
    let (sub, params) = match rest.split_once(';') {
        Some((a, p)) => (a, Some(p)),
        None => (rest, None),
    };
    let sub = sub.trim_end_matches(|c: char| c.is_ascii() && is_http_space(c as u8));
    let tok = |t: &str| !t.is_empty() && t.bytes().all(is_token);
    if !tok(ty) || !tok(sub) {
        return None;
    }
    let mut out = format!("{}/{}", ty.to_ascii_lowercase(), sub.to_ascii_lowercase());
    let mut names: Vec<String> = Vec::new();
    let mut rest = params;
    while let Some(p) = rest {
        let p = p.trim_start_matches(|c: char| c.is_ascii() && is_http_space(c as u8));
        let end = p.find(['=', ';']).unwrap_or(p.len());
        let name = p[..end].to_ascii_lowercase();
        let after = &p[end..];
        let Some(after) = after.strip_prefix('=') else {
            rest = after.strip_prefix(';');
            continue;
        };
        let quoted = after.starts_with('"');
        let (value, next): (String, Option<&str>) = if let Some(q) = after.strip_prefix('"') {
            // A quoted string: a backslash takes the next character; the text up to the next
            // `;` after the closing quote is dropped.
            let mut v = String::new();
            let mut chars = q.char_indices();
            let mut end = q.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => match chars.next() {
                        Some((_, n)) => v.push(n),
                        None => {
                            v.push('\\');
                            end = q.len();
                            break;
                        }
                    },
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    c => v.push(c),
                }
            }
            (v, q[end.min(q.len())..].split_once(';').map(|(_, r)| r))
        } else {
            let (v, n) = match after.split_once(';') {
                Some((v, n)) => (v, Some(n)),
                None => (after, None),
            };
            (
                v.trim_end_matches(|c: char| c.is_ascii() && is_http_space(c as u8))
                    .to_owned(),
                n,
            )
        };
        rest = next;
        let quotable = |b: u8| b == b'\t' || (0x20..=0x7E).contains(&b) || b >= 0x80;
        if (value.is_empty() && !quoted)
            || !tok(&name)
            || !value.bytes().all(quotable)
            || names.contains(&name)
        {
            continue;
        }
        out.push(';');
        out.push_str(&name);
        out.push('=');
        if !value.is_empty() && value.bytes().all(is_token) {
            out.push_str(&value);
        } else {
            out.push('"');
            for c in value.chars() {
                if c == '"' || c == '\\' {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push('"');
        }
        names.push(name);
    }
    Some(out)
}
