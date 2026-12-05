// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page facts and what `read_body` gathers from the tree before the hidden check: the base
//! address, the in-page link targets, the style sheet text and the doctype.

use std::collections::BTreeSet;

use htmlparts::{NodeKind, Ns, PROLOG_BYTES, Provenance, Tree};
use rezzer_model::text::percent_decode;
use rezzer_model::{Page, SavedBy, SourceUrl};

use crate::work;

/// The first bytes of a page as text, for the prolog walk before the encoding is known: UTF-16
/// when a byte order mark or the UTF-16 pattern of `<?xml` says so (so an XHTML page in UTF-16
/// is read with the XML parser and its encoding found by the pattern), else UTF-8 with every
/// bad sequence replaced. The prolog is ASCII markup, so any ASCII-compatible encoding reads
/// the same here.
pub(crate) fn prolog_view(bytes: &[u8]) -> String {
    let window = &bytes[..bytes.len().min(PROLOG_BYTES)];
    let utf16 = |big: bool| {
        let units = window.as_chunks::<2>().0.iter().map(|&p| {
            if big {
                u16::from_be_bytes(p)
            } else {
                u16::from_le_bytes(p)
            }
        });
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    if window.starts_with(&[0xFF, 0xFE]) || window.starts_with(b"<\0?\0") {
        utf16(false)
    } else if window.starts_with(&[0xFE, 0xFF]) || window.starts_with(b"\0<\0?") {
        utf16(true)
    } else {
        String::from_utf8_lossy(window).into_owned()
    }
}

/// The save records of the page's first bytes into the page facet: the saved-from comment
/// first, then the SingleFile banner (spec 6.2). A SingleFile date is kept as written; it is
/// not read as a date.
pub(crate) fn provenance(p: &Provenance, page: &mut Page) {
    if let Some(url) = &p.saved_from {
        page.source_url = Some(SourceUrl {
            url: url.clone(),
            from: "saved-from comment".into(),
        });
    }
    if let Some(sf) = &p.singlefile {
        if page.source_url.is_none()
            && let Some(url) = &sf.url
        {
            page.source_url = Some(SourceUrl {
                url: url.clone(),
                from: "singlefile comment".into(),
            });
        }
        page.saved = Some(SavedBy {
            tool: Some("SingleFile".into()),
            date: sf.date.as_deref().and_then(js_date),
            date_written: sf.date.clone(),
        });
    }
}

/// A date in the form of JavaScript's `Date.toString()`, which SingleFile writes
/// (`Mon Nov 03 2026 10:00:00 GMT+0100 (Central European Standard Time)`), as RFC 3339
/// (`2026-11-03T10:00:00+01:00`). `None` for any other form or a day the calendar does not
/// have. The weekday and the zone name are not checked.
pub(crate) fn js_date(s: &str) -> Option<String> {
    let mut w = s.split_ascii_whitespace();
    let _weekday = w.next()?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = w.next()?;
    let month = MONTHS.iter().position(|m| *m == name)? + 1;
    let num = |t: &str, len: usize| -> Option<u32> {
        (t.len() == len && t.bytes().all(|c| c.is_ascii_digit())).then(|| t.parse().ok())?
    };
    let day = num(w.next()?, 2)?;
    let year = num(w.next()?, 4)?;
    let time = w.next()?;
    let mut hms = time.split(':');
    let (h, m, sec) = (
        num(hms.next()?, 2)?,
        num(hms.next()?, 2)?,
        num(hms.next()?, 2)?,
    );
    if hms.next().is_some() || h > 23 || m > 59 || sec > 59 {
        return None;
    }
    let zone = w.next()?.strip_prefix("GMT")?;
    let (sign, digits) = zone.split_at_checked(1)?;
    if !matches!(sign, "+" | "-") {
        return None;
    }
    let (zh, zm) = (num(digits.get(..2)?, 2)?, num(digits.get(2..)?, 2)?);
    if zh > 23 || zm > 59 {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day == 0 || day > days {
        return None;
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{sec:02}{sign}{zh:02}:{zm:02}"
    ))
}

/// What the scan of the tree found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// The page's own address: the first `base href` resolved against the input's base, else
    /// the input's base. Not yet in its stored form.
    pub(crate) base: Option<String>,
    /// The `#fragment` targets of the page's own links, as written and percent-decoded.
    pub(crate) keep: BTreeSet<String>,
    /// The text of the document's `style` elements, joined: one sheet for the document scope.
    pub(crate) style: String,
    /// `style` elements whose `media` attribute could not be read, so their rules are not
    /// applied.
    pub(crate) style_skipped: u32,
    /// The doctype as written: its name, then the public and system ids when it has them.
    pub(crate) doctype: Option<String>,
}

/// Scans the document tree once, in document order (template contents and shadow trees are
/// not children, so they are not visited; B8b reads the shadow trees' sheets).
pub(crate) fn scan(tree: &Tree, input_base: Option<&str>) -> Scan {
    let mut out = Scan::default();
    let mut first_base: Option<Option<String>> = None;
    let mut hrefs: Vec<&str> = Vec::new();
    let mut stack: Vec<htmlparts::NodeId> = tree
        .children(tree.document())
        .iter()
        .rev()
        .copied()
        .collect();
    while let Some(id) = stack.pop() {
        work::add(1);
        match tree.kind(id) {
            NodeKind::Doctype {
                name,
                public_id,
                system_id,
            } if out.doctype.is_none() => {
                out.doctype = Some(doctype(name, public_id, system_id));
            }
            NodeKind::Element(e) if e.ns == Ns::Html => match e.local.as_str() {
                "base" if first_base.is_none() => {
                    if let Some(href) = tree.attr(id, "href") {
                        first_base = Some(base_of(input_base, href));
                    }
                }
                "a" => {
                    if let Some(href) = tree.attr(id, "href") {
                        hrefs.push(href);
                    }
                }
                "style" if !tree.lifted_from_shadow(id) => {
                    style_text(tree, id, &mut out);
                }
                _ => {}
            },
            _ => {}
        }
        stack.extend(tree.children(id).iter().rev().copied());
    }
    out.base = match first_base {
        Some(Some(b)) => Some(b),
        _ => input_base.map(str::to_string),
    };
    for href in hrefs {
        let r = htmlparts::resolve(out.base.as_deref(), href);
        if htmlparts::same_document(&r, out.base.as_deref())
            && let Some(f) = htmlparts::fragment(&r)
            && !f.is_empty()
        {
            out.keep.insert(percent_decode(f));
            out.keep.insert(f.to_string());
        }
    }
    out
}

/// The first `base href` resolved against the input's base. A `javascript:` or `data:` base is
/// ignored, as browsers do (the HTML standard's frozen base URL): `None`.
fn base_of(input_base: Option<&str>, href: &str) -> Option<String> {
    let r = htmlparts::resolve(input_base, href);
    match htmlparts::scheme(&r).as_deref() {
        Some("javascript" | "data") => None,
        _ => Some(r),
    }
}

/// What closes what one sheet leaves open at its end (a pending escape, a string, a comment,
/// blocks and brackets), as a browser ends a sheet at the end of its text, so the next
/// element's rules are read on their own. `None` when the sheet closes a block it never
/// opened (a `}` with nothing open): in the joined text that brace would end a block around
/// it (an `@media` wrapper) or spoil the next element's first rule, so the element is not
/// applied. One pass with the token rules of CSS Syntax that matter here: comments, strings
/// that end at their quote or at a line break, escapes. Linear in the text.
fn sheet_end(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut open: Vec<u8> = Vec::new();
    let mut i = 0;
    work::add(b.len() as u64);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => match text[i + 2..].find("*/") {
                Some(n) => i += 2 + n + 2,
                None => {
                    let mut end = String::from("*/");
                    end.extend(open.iter().rev().map(|&c| char::from(c)));
                    return Some(end);
                }
            },
            q @ (b'"' | b'\'') => {
                i += 1;
                loop {
                    match b.get(i) {
                        None => {
                            // An escape at the very end would take the quote: a space first.
                            let mut end = String::new();
                            if b.last() == Some(&b'\\') {
                                end.push(' ');
                            }
                            end.push(char::from(q));
                            end.extend(open.iter().rev().map(|&c| char::from(c)));
                            return Some(end);
                        }
                        Some(&c) if c == q => {
                            i += 1;
                            break;
                        }
                        Some(b'\n') => break,
                        Some(b'\\') => i += 2,
                        Some(_) => i += 1,
                    }
                }
            }
            b'\\' => {
                if i + 1 >= b.len() {
                    let mut end = String::from(" ");
                    end.extend(open.iter().rev().map(|&c| char::from(c)));
                    return Some(end);
                }
                i += 2;
            }
            b'{' => {
                open.push(b'}');
                i += 1;
            }
            b'(' => {
                open.push(b')');
                i += 1;
            }
            b'[' => {
                open.push(b']');
                i += 1;
            }
            c @ (b'}' | b')' | b']') => {
                if open.last() == Some(&c) {
                    open.pop();
                } else if open.is_empty() && c == b'}' {
                    return None;
                }
                // Any other closer is a token inside what is open, as in CSS Syntax.
                i += 1;
            }
            _ => i += 1,
        }
    }
    Some(open.iter().rev().map(|&c| char::from(c)).collect())
}

/// Adds the text of one `style` element to the joined sheet. A `media` attribute other than
/// empty, `all` or `screen` wraps the text in an `@media` block, so the scanner applies the
/// rules only where it would (a print sheet hides nothing on screen). A `media` value that
/// could break out of that block (see [`safe_media`]), or a sheet with a stray `}` (see
/// [`sheet_end`]), is not applied and is counted.
fn style_text(tree: &Tree, id: htmlparts::NodeId, out: &mut Scan) {
    let mut text = String::new();
    for &c in tree.children(id) {
        work::add(1);
        if let NodeKind::Text(t) = tree.kind(c) {
            text.push_str(t);
        }
    }
    // Each element is a sheet of its own in a browser: what it leaves open ends with it.
    let Some(end) = sheet_end(&text) else {
        out.style_skipped = out.style_skipped.saturating_add(1);
        return;
    };
    text.push_str(&end);
    let media = tree.attr(id, "media").map(str::trim).unwrap_or("");
    let plain = media.is_empty()
        || media.eq_ignore_ascii_case("all")
        || media.eq_ignore_ascii_case("screen");
    if plain {
        out.style.push_str(&text);
        out.style.push('\n');
    } else if !safe_media(media) {
        out.style_skipped = out.style_skipped.saturating_add(1);
    } else {
        out.style.push_str("@media ");
        out.style.push_str(media);
        out.style.push_str(" {\n");
        out.style.push_str(&text);
        out.style.push_str("\n}\n");
    }
}

/// A media query list that stays inside the `@media` prelude it is put in: no brace, `;`,
/// quote, backslash or comment start, and parentheses that close in order.
fn safe_media(media: &str) -> bool {
    if media.contains("/*") {
        return false;
    }
    let mut depth = 0u32;
    for c in media.chars() {
        match c {
            '{' | '}' | ';' | '"' | '\'' | '\\' | '[' | ']' => return false,
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

fn doctype(name: &str, public_id: &str, system_id: &str) -> String {
    let mut s = name.to_string();
    if !public_id.is_empty() {
        s.push_str(&format!(" PUBLIC \"{public_id}\""));
        if !system_id.is_empty() {
            s.push_str(&format!(" \"{system_id}\""));
        }
    } else if !system_id.is_empty() {
        s.push_str(&format!(" SYSTEM \"{system_id}\""));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_dates_become_rfc3339() {
        let d = "Mon Nov 03 2026 10:00:00 GMT+0100 (Central European Standard Time)";
        assert_eq!(js_date(d).as_deref(), Some("2026-11-03T10:00:00+01:00"));
        assert_eq!(
            js_date("Thu Feb 29 2024 23:59:59 GMT-0530").as_deref(),
            Some("2024-02-29T23:59:59-05:30")
        );
        for bad in [
            "Fri Feb 29 2025 10:00:00 GMT+0000",
            "Mon Nov 3 2026 10:00:00 GMT+0100",
            "Mon Nov 03 2026 24:00:00 GMT+0100",
            "Mon Nov 03 2026 10:00:00 UTC",
            "2026-11-03T10:00:00Z",
            "",
        ] {
            assert_eq!(js_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_sheet_end_closes_what_is_open() {
        assert_eq!(sheet_end(".a{color:red").as_deref(), Some("}"));
        assert_eq!(sheet_end("@media x { .a{b:url(c").as_deref(), Some(")}}"));
        assert_eq!(sheet_end("/* x").as_deref(), Some("*/"));
        assert_eq!(sheet_end(".a{content:\"x").as_deref(), Some("\"}"));
        assert_eq!(sheet_end(".a{content:\"x\\").as_deref(), Some(" \"}"));
        assert_eq!(sheet_end(".a{content:\"}\"}").as_deref(), Some(""));
        assert_eq!(sheet_end(".a{x:(}").as_deref(), Some(")}"));
        assert_eq!(sheet_end("/* } */ .a{}").as_deref(), Some(""));
        assert_eq!(sheet_end("} .s{display:none}"), None);
        assert_eq!(sheet_end(".a{} }"), None);
    }
}
