// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The prolog of a page (spec 4.2 and 4.3): the XML declaration, the DOCTYPE with its
//! internal subset, and the root element, and from them the choice of parser.
//!
//! The walk follows the same rules as Rezzer's detection (`rezzer-detect`, the prolog walk
//! of call 2), so that a page detected as HTML by its doctype or root element is the page
//! this module calls HTML; `crates/rezzer/tests/all/prolog_agreement.rs` runs the detection cases
//! through both. Unlike detection it goes on after an `html` doctype to the root element,
//! because the parser choice needs the root's namespace.

use std::ops::Range;

/// How far the walk reads. Reason: the same cap as detection's prolog walk (spec 4.2), so
/// both stop at the same point; a licence comment before the doctype is rarely over a few
/// KiB.
pub const PROLOG_BYTES: usize = 64 * 1024;

/// Bytes of an XML declaration's `encoding` value kept. Reason: every label of the WHATWG
/// Encoding standard is under 20 bytes; 64 keeps any near miss readable (the value of
/// `Caps::max_label_bytes`), and a longer value is no label.
const ENCODING_BYTES: usize = 64;

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// What the prolog of a page holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prolog {
    /// An XML declaration (`<?xml` and white space) at the very start (after a BOM).
    pub xml_declaration: bool,
    /// Its `encoding` value, if it has one of at most 64 bytes.
    pub xml_encoding: Option<String>,
    /// The DOCTYPE's name in ASCII lower case, if the prolog has a DOCTYPE that ends within
    /// the walk.
    pub doctype: Option<String>,
    /// The root element is `html` in the XHTML namespace: unprefixed with
    /// `xmlns="http://www.w3.org/1999/xhtml"`, or with a prefix declared to that namespace on
    /// the element itself.
    pub xhtml_root: bool,
    /// The root element's local name is `html` (any case), unprefixed or with a prefix
    /// declared to the XHTML namespace: what detection calls "html root element". A page
    /// whose first element is `head` or `body` is HTML to detection (Likely) but has no
    /// `html` root here.
    pub html_root: bool,
    /// The DOCTYPE's internal subset, `[` to `]` included, as a byte range of the text.
    pub internal_subset: Option<Range<usize>>,
}

/// Walks the prolog of `text`: white space, a BOM, comments, processing instructions (the
/// XML declaration is one) and one DOCTYPE, then the root element. Reads at most
/// [`PROLOG_BYTES`]; every step moves forward, so the work is linear in that cap. An unclosed
/// comment, processing instruction or DOCTYPE ends the walk.
pub fn prolog(text: &str) -> Prolog {
    let mut end = text.len().min(PROLOG_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let s = &text[..end];
    let mut out = Prolog::default();
    let body = s.strip_prefix('\u{FEFF}').unwrap_or(s);
    if let Some(decl) = body.strip_prefix("<?xml")
        && decl.starts_with([' ', '\t', '\n', '\r'])
    {
        out.xml_declaration = true;
        if let Some(close) = decl.find("?>") {
            out.xml_encoding = pseudo_attr(&decl[..close], "encoding")
                .filter(|v| v.len() <= ENCODING_BYTES)
                .map(str::to_string);
        }
    }
    let mut pos = 0usize;
    let mut seen_doctype = false;
    loop {
        let rest = s[pos..].trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        pos = s.len() - rest.len();
        let Some(after) = rest.strip_prefix('<') else {
            break;
        };
        let consumed = if let Some(c) = after.strip_prefix("!--") {
            // `<!-->` and `<!--->` are empty comments in the HTML tokenizer.
            if c.starts_with('>') {
                Some(5)
            } else if c.starts_with("->") {
                Some(6)
            } else {
                c.find("-->").map(|i| 4 + i + 3)
            }
        } else if let Some(c) = after.strip_prefix('?') {
            c.find("?>").map(|i| 2 + i + 2)
        } else if let Some(c) = after.strip_prefix('!') {
            if seen_doctype || !starts_with_ci(c, "doctype") {
                break;
            }
            seen_doctype = true;
            let decl_start = pos + 2 + 7;
            let decl = &c[7..];
            let Some(n) = doctype_end(decl) else {
                break;
            };
            out.doctype = Some(doctype_name(&decl[..n]).to_ascii_lowercase());
            out.internal_subset =
                subset(&decl[..n]).map(|r| decl_start + r.start..decl_start + r.end);
            Some(2 + 7 + n + 1)
        } else {
            root(after, &mut out);
            break;
        };
        let Some(n) = consumed else {
            break;
        };
        pos += n;
    }
    out
}

/// Whether the page is read with xml5ever (spec 4.3): the root is `html` in the XHTML
/// namespace and there is XML evidence, an XML declaration at the start or a declared MIME
/// type `application/xhtml+xml`. The extension `.xhtml` or `.xht` of `name` is a tie-break
/// only: it counts when no MIME type is declared. Every other page, an XHTML 1.0 page served
/// or saved as HTML included, is read with html5ever, as a browser reads it.
pub fn wants_xml(prolog: &Prolog, declared_mime: Option<&str>, name: &str) -> bool {
    if !prolog.xhtml_root {
        return false;
    }
    if prolog.xml_declaration {
        return true;
    }
    match declared_mime {
        Some(mime) => {
            let essence = mime.split(';').next().unwrap_or("").trim();
            essence.eq_ignore_ascii_case("application/xhtml+xml")
        }
        None => {
            let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
            ext.eq_ignore_ascii_case("xhtml") || ext.eq_ignore_ascii_case("xht")
        }
    }
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// The value of a pseudo-attribute (`encoding="..."`) in an XML declaration.
fn pseudo_attr<'a>(decl: &'a str, key: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = decl[from..].find(key) {
        let at = from + i;
        from = at + key.len();
        // A whole word: white space before it.
        if !decl[..at].ends_with([' ', '\t', '\n', '\r']) {
            continue;
        }
        let Some(v) = decl[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        let q = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let v = &v[1..];
        return v.find(q).map(|e| &v[..e]);
    }
    None
}

/// Offset of the `>` that ends a DOCTYPE declaration (text after `<!DOCTYPE`), skipping
/// quoted ids and an internal subset in brackets: the rule of detection's walk. Comments
/// inside the subset are not read, so a quote in such a comment hides the end; then the walk
/// ends with no DOCTYPE and nothing is removed (neither parser expands an entity anyway).
fn doctype_end(s: &str) -> Option<usize> {
    let (mut quote, mut depth) = (None, 0usize);
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) => {
                if b == q {
                    quote = None;
                }
            }
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => depth += 1,
            (None, b']') => depth = depth.saturating_sub(1),
            (None, b'>') if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn doctype_name(decl: &str) -> &str {
    let decl = decl.trim_start();
    let end = decl
        .find(|c: char| c.is_whitespace() || c == '[')
        .unwrap_or(decl.len());
    &decl[..end]
}

/// The internal subset of a DOCTYPE declaration that ends at its end (`decl` stops before the
/// closing `>`): from the first `[` outside quotes to the `]` that closes it.
fn subset(decl: &str) -> Option<Range<usize>> {
    let (mut quote, mut depth, mut start) = (None, 0usize, None);
    for (i, b) in decl.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) => {
                if b == q {
                    quote = None;
                }
            }
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => {
                if depth == 0 && start.is_none() {
                    start = Some(i);
                }
                depth += 1;
            }
            (None, b']') if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(s) = start
                {
                    return Some(s..i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The root element decides `html_root` and `xhtml_root`. `after` follows the `<`.
fn root(after: &str, out: &mut Prolog) {
    let name_end = after
        .find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
        .unwrap_or(after.len());
    let name = &after[..name_end];
    let (prefix, local) = match name.rsplit_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, name),
    };
    if !local.eq_ignore_ascii_case("html") {
        return;
    }
    let tag = &after[name_end..];
    let tag = &tag[..doctype_end(tag).unwrap_or(tag.len())];
    let key = match prefix {
        Some(p) => format!("xmlns:{p}"),
        None => "xmlns".to_string(),
    };
    let declared = declares(tag, &key);
    out.html_root = prefix.is_none() || declared;
    out.xhtml_root = declared;
}

/// True when the start tag (text after the element name) holds `key="<XHTML>"`.
fn declares(tag: &str, key: &str) -> bool {
    let mut from = 0;
    while let Some(i) = tag[from..].find(key) {
        from += i + key.len();
        // Detection's rule: the key followed by `=` (so `xmlns` does not match `xmlns:h`).
        let Some(v) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        if let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            let val = &v[1..];
            if val.find(q).is_some_and(|e| &val[..e] == XHTML_NS) {
                return true;
            }
        }
    }
    false
}

/// The text with the internal subset blanked: its bytes become spaces, so the DOCTYPE stays
/// well-formed for both parsers and every byte offset into the text stays the same. Returns
/// `None` when there is no subset.
pub(crate) fn without_subset(text: &str, prolog: &Prolog) -> Option<String> {
    let range = prolog.internal_subset.clone()?;
    let mut bytes = text.as_bytes().to_vec();
    bytes[range].fill(b' ');
    // Only whole characters inside the brackets were replaced by ASCII, so the text stays
    // UTF-8; the fallback keeps that a fact, not an assumption.
    Some(
        String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_range_covers_the_brackets() {
        let t = "<!DOCTYPE html [<!ENTITY a \"]\">]><html/>";
        let p = prolog(t);
        let r = p.internal_subset.clone().unwrap();
        assert_eq!(&t[r.clone()], "[<!ENTITY a \"]\">]");
        assert_eq!(p.doctype.as_deref(), Some("html"));
        let blank = without_subset(t, &p).unwrap();
        assert_eq!(blank.len(), t.len());
        assert_eq!(
            blank,
            format!("<!DOCTYPE html {}><html/>", " ".repeat(r.len()))
        );
    }
}
