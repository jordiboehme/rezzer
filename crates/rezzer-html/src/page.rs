// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page facts and what `read_body` gathers from the tree before the hidden check: the base
//! address, the in-page link targets, the style sheet text and the doctype.

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::{Caps, NodeKind, Ns, PROLOG_BYTES, Provenance, Tree};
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
    /// The page's own address, read once: the first `base href` resolved against the input's
    /// base, else the input's base. Not yet in its stored form.
    pub(crate) base: Option<htmlparts::Base>,
    /// The `#fragment` targets of the page's own links (the part before a fragment directive),
    /// as written and percent-decoded.
    pub(crate) keep: BTreeSet<String>,
    /// The values in `keep` that some element in the tree has as its id, or an `a` as its
    /// name, with the first such element: a link to one of them that lands nowhere points at
    /// content the read left out, it is not broken.
    pub(crate) present: BTreeMap<String, htmlparts::NodeId>,
    /// The text of the document's `style` elements, joined: one sheet for the document scope.
    pub(crate) style: String,
    /// The text of the `style` elements of a frameset page's `noframes` content, joined: a
    /// sheet for that content only.
    pub(crate) noframes_style: String,
    /// `style` elements whose rules are not applied: a `media` attribute that could not be
    /// read, a stray `}`, or text the depth cap lifted out of the element.
    pub(crate) style_skipped: u32,
    /// The doctype as written: its name, then the public and system ids when it has them.
    pub(crate) doctype: Option<String>,
    /// Why the first `base href` was not used, if it was not.
    pub(crate) base_dropped: Option<BaseDrop>,
    /// The time ran out while the in-page link targets were gathered: `keep` misses some.
    pub(crate) links_stopped: bool,
    /// The scheme of a `base href` (or of the input's base, when no `base href` is used) that
    /// was not used for its length (lowercased). The page's base is then not known: a browser
    /// uses that base, so nothing else is one to fall back to, and an address that needs a base
    /// (see [`htmlparts::needs_base`]) has no target.
    pub(crate) unknown_base: Option<String>,
}

/// Scans the document tree once, in document order (template contents and shadow trees are
/// not children, so they are not visited; B8b reads the shadow trees' sheets).
pub(crate) fn scan(
    tree: &Tree,
    input_base: Option<&htmlparts::Base>,
    input_unknown: Option<&str>,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
) -> Scan {
    let mut out = Scan::default();
    let mut lifted_styles: BTreeSet<htmlparts::NodeId> = BTreeSet::new();
    let mut first_base: Option<Result<Option<htmlparts::Base>, BaseDrop>> = None;
    let mut hrefs: Vec<&str> = Vec::new();
    let mut named: BTreeMap<&str, htmlparts::NodeId> = BTreeMap::new();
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
            NodeKind::Element(e) => {
                if let Some(v) = tree.attr(id, "id").filter(|v| !v.is_empty()) {
                    named.entry(v).or_insert(id);
                }
                if e.ns == Ns::Html
                    && e.local == "a"
                    && let Some(v) = tree.attr(id, "name").filter(|v| !v.is_empty())
                {
                    named.entry(v).or_insert(id);
                }
            }
            _ => {}
        }
        match tree.kind(id) {
            NodeKind::Element(e) if e.ns == Ns::Html => match e.local.as_str() {
                // A `base` in a frameset page's `noframes` content does not act: a browser
                // that shows the frames never reads that content.
                "base" if first_base.is_none() && !tree.from_noframes(id) => {
                    if let Some(href) = tree.attr(id, "href") {
                        // Against an input base that is not known, a `base href` that needs
                        // one is not known either.
                        first_base = Some(match input_unknown {
                            Some(sc) if htmlparts::needs_base(sc, href) => Ok(None),
                            _ => guarded_base(input_base, href, caps),
                        });
                    }
                }
                "a" => {
                    if let Some(href) = tree.attr(id, "href") {
                        hrefs.push(href);
                    }
                }
                // A `style` of a frameset page's `noframes` content styles that content only:
                // a browser that shows the frames never reads it.
                "style" if !tree.lifted_from_shadow(id) => {
                    style_text(tree, id, caps, tree.from_noframes(id), &mut out);
                }
                _ => {}
            },
            // A link of an inline SVG picture (read as a link in its drawn text): `href`,
            // else a prefixed `href`, as the walk reads it.
            NodeKind::Element(e) if e.ns == Ns::Svg && e.local == "a" => {
                let href = tree.attr(id, "href").or_else(|| {
                    e.attrs
                        .iter()
                        .find(|(n, _)| n.ends_with(":href"))
                        .map(|(_, v)| v.as_str())
                });
                if let Some(href) = href {
                    hrefs.push(href);
                }
            }
            // Text the depth cap lifted out of a document `style`: its rules are not read
            // (B8b), and they apply to the whole page, so the loss names them.
            NodeKind::Text(_) => {
                if let Some(from) = tree.lifted_from(id)
                    && tree
                        .element(from)
                        .is_some_and(|e| e.ns == Ns::Html && e.local == "style")
                    && !tree.lifted_from_shadow(from)
                {
                    lifted_styles.insert(from);
                }
            }
            _ => {}
        }
        stack.extend(tree.children(id).iter().rev().copied());
    }
    out.style_skipped = out
        .style_skipped
        .saturating_add(u32::try_from(lifted_styles.len()).unwrap_or(u32::MAX));
    out.base = match first_base {
        Some(Ok(Some(b))) => Some(b),
        Some(Err(BaseDrop::TooLong { scheme })) => {
            out.base_dropped = Some(BaseDrop::TooLong {
                scheme: scheme.clone(),
            });
            out.unknown_base = Some(scheme);
            None
        }
        Some(Err(why)) => {
            out.base_dropped = Some(why);
            out.unknown_base = input_unknown.map(str::to_string);
            input_base.cloned()
        }
        _ => {
            out.unknown_base = input_unknown.map(str::to_string);
            input_base.cloned()
        }
    };
    let mut resolved = 0u64;
    for href in hrefs {
        // Only an address with a fragment can name an id; the others cost nothing here.
        if !href.contains('#') {
            continue;
        }
        work::add(1);
        // Under a base that is not known, a relative address goes nowhere known: it names no
        // id of this page (the mapping gives it no target).
        if let Some(sc) = &out.unknown_base
            && htmlparts::needs_base(sc, href)
        {
            continue;
        }
        // A bare fragment resolves to the page itself and that fragment, cleaned as the
        // resolver cleans it: no copy of the base is needed.
        let t = href.trim_matches(|c: char| c <= ' ');
        let r = if t.starts_with('#') {
            work::add(t.len() as u64);
            t.chars()
                .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
                .collect::<String>()
        } else {
            // The rest copies the base: the clock is read as in the link pass, at the first
            // such address and every `LINK_TIME_EVERY` after it.
            resolved += 1;
            if (resolved - 1).is_multiple_of(crate::map::LINK_TIME_EVERY) && !tick() {
                out.links_stopped = true;
                break;
            }
            match htmlparts::resolve_checked_with(out.base.as_ref(), href) {
                Ok(r) => r,
                Err(_) => continue,
            }
        };
        if let Some(f) = crate::links::page_fragment(&r, out.base.as_ref()) {
            let f = crate::links::element_part(f);
            if !f.is_empty() {
                out.keep.insert(percent_decode(f));
                out.keep.insert(f.to_string());
            }
        }
    }
    out.present = out
        .keep
        .iter()
        .filter_map(|f| named.get(f.as_str()).map(|&n| (f.clone(), n)))
        .collect();
    out
}

/// Why a base address was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BaseDrop {
    /// Login text in its path, or a host that is not one.
    Unusable,
    /// Longer than `Caps::max_link_bytes` once resolved; `scheme` is its scheme, lowercased.
    TooLong { scheme: String },
}

/// A base address resolved against `against` (the input's base for a `base href`, nothing for
/// the input's base itself), through the same guard as every link, and read once. `Ok(None)`
/// for a base that is ignored as browsers ignore it: a `javascript:` or `data:` base (the HTML
/// standard's frozen base URL) or one without a scheme. A base longer than
/// `Caps::max_link_bytes` once resolved is not used: no address resolved against it could be
/// listed, and every link would copy it. The length measured is that of the base as read
/// ([`htmlparts::Base::as_str`]), which is what each resolved address copies.
pub(crate) fn guarded_base(
    against: Option<&htmlparts::Base>,
    href: &str,
    caps: &Caps,
) -> Result<Option<htmlparts::Base>, BaseDrop> {
    let r = htmlparts::resolve_checked_with(against, href).map_err(|_| BaseDrop::Unusable)?;
    if matches!(
        htmlparts::scheme(&r).as_deref(),
        Some("javascript" | "data")
    ) {
        return Ok(None);
    }
    let base = htmlparts::Base::new(&r);
    if let Some(b) = &base
        && b.as_str().len() > caps.max_link_bytes
    {
        return Err(BaseDrop::TooLong {
            scheme: htmlparts::scheme(b.as_str()).unwrap_or_default(),
        });
    }
    Ok(base)
}

/// Adds the text of one `style` element to the joined sheet. A `media` attribute other than
/// empty, `all` or `screen` wraps the text in an `@media` block, so the scanner applies the
/// rules only where it would (a print sheet hides nothing on screen). A `media` value that
/// could break out of that block (see [`safe_media`]), or a sheet with a stray `}` (see
/// [`htmlparts::sheet_end`]), is not applied and is counted.
fn style_text(tree: &Tree, id: htmlparts::NodeId, caps: &Caps, noframes: bool, out: &mut Scan) {
    let mut skipped = out.style_skipped;
    let style = if noframes {
        &mut out.noframes_style
    } else {
        &mut out.style
    };
    style_text_into(tree, id, caps, style, &mut skipped);
    out.style_skipped = skipped;
}

fn style_text_into(
    tree: &Tree,
    id: htmlparts::NodeId,
    caps: &Caps,
    style: &mut String,
    skipped: &mut u32,
) {
    let mut text = String::new();
    for &c in tree.children(id) {
        work::add(1);
        if let NodeKind::Text(t) = tree.kind(c) {
            text.push_str(t);
        }
    }
    // Each element is a sheet of its own in a browser: what it leaves open ends with it.
    let Some(end) = htmlparts::sheet_end(&text, caps) else {
        *skipped = skipped.saturating_add(1);
        return;
    };
    text.push_str(&end);
    let media = tree.attr(id, "media").map(str::trim).unwrap_or("");
    let plain = media.is_empty()
        || media.eq_ignore_ascii_case("all")
        || media.eq_ignore_ascii_case("screen");
    if plain {
        style.push_str(&text);
        style.push('\n');
    } else if !safe_media(media) {
        *skipped = skipped.saturating_add(1);
    } else {
        style.push_str("@media ");
        style.push_str(media);
        style.push_str(" {\n");
        style.push_str(&text);
        style.push_str("\n}\n");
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

    /// The scan of a page of `n` links `p#s` (each resolved against the base) with a clock
    /// that answers `false` from its `fail_at`-th reading on: the readings and the scan.
    fn scan_links(n: usize, fail_at: u64) -> (u64, Scan) {
        let html = format!(
            "{}<h2 id=s>S</h2>",
            "<p><a href=\"p#s\">t</a></p>".repeat(n)
        );
        let caps = Caps::default();
        let (parsed, _) = htmlparts::parse_page(&html, false, &caps, &mut || true);
        let base = htmlparts::Base::new("https://e.org/d/p");
        let mut reads = 0u64;
        let mut tick = || {
            reads += 1;
            reads < fail_at
        };
        let scan = scan(&parsed.tree, base.as_ref(), None, &caps, &mut tick);
        (reads, scan)
    }

    #[test]
    fn the_fragment_scan_reads_the_clock_at_the_first_link_and_every_64th_after() {
        for (n, want) in [(1, 1), (64, 1), (65, 2), (129, 3)] {
            let (reads, s) = scan_links(n, u64::MAX);
            assert_eq!(reads, want, "{n} links");
            assert!(!s.links_stopped);
            assert!(s.keep.contains("s"));
        }
        // A clock that runs out on its second reading stops the scan there.
        let (reads, s) = scan_links(640, 2);
        assert_eq!(reads, 2);
        assert!(s.links_stopped);
    }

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
}
