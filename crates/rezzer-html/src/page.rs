// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Page facts and what `read_body` gathers from the tree before the hidden check: the base
//! address, the in-page link targets, the style sheet text and the doctype.

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::{Caps, NodeKind, Ns, PROLOG_BYTES, Provenance, Tree};
use rezzer_model::text::percent_decode;
use rezzer_model::{HeadLink, LossReason, Page, Refresh, SavedBy, SourceUrl};

use crate::losses::{self, Losses};
use crate::styles::{Piece, Scope, Sheet};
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

/// True for an absolute `http` or `https` address with a host: the model's one rule, which
/// the Overview's feeds and alternates use too.
fn is_web(address: &str) -> bool {
    rezzer_model::is_web_address(address)
}

/// The page's own claim of its web address (`link rel=canonical` or `og:url`, spec 6.2) as
/// stored, login removed: only an absolute http(s) address, or a relative one resolved against
/// an http(s) base. A `file:` path names a folder on the machine that built or saved the page,
/// and a `javascript:` or `data:` address or an unresolved path is no web address: `None`.
fn web_claim(written: &str, base: Option<&htmlparts::Base>) -> Option<String> {
    work::add(1 + written.len() as u64 / 64);
    let stored = htmlparts::stored_written_href_with(base, written);
    if is_web(&stored) {
        return Some(stored);
    }
    let b = base.filter(|b| is_web(b.as_str()))?;
    if htmlparts::scheme(&stored).is_some() {
        return None;
    }
    htmlparts::resolve_checked_with(Some(b), written)
        .ok()
        .map(|r| htmlparts::stored_href(&r))
        .filter(|r| is_web(r))
}

/// The head facts into the page facet (spec 6.1): the `meta`, Open Graph and Twitter pairs, the
/// refresh, the head links with their addresses stored without login and resolved against the
/// page's base, the canonical address (`link rel=canonical`, else `og:url`, each only as a web
/// address, [`web_claim`]) and the withheld count; the caps and the RDFa marks give their
/// losses. The title and the languages go to the properties through the caller.
pub(crate) fn head_facts(
    head: &mut htmlparts::Head,
    base: Option<&htmlparts::Base>,
    unknown_base: Option<&str>,
    caps: &Caps,
    page: &mut Page,
    l: &mut Losses,
) {
    page.meta = std::mem::take(&mut head.meta);
    page.open_graph = std::mem::take(&mut head.open_graph);
    page.twitter = std::mem::take(&mut head.twitter);
    page.counts.withheld = page
        .counts
        .withheld
        .saturating_add(u64::from(head.withheld));
    page.refresh = head.refresh.take().map(|(seconds, target)| Refresh {
        seconds,
        target: target.map(|t| htmlparts::stored_written_href_with(base, &t)),
    });
    for raw in std::mem::take(&mut head.links) {
        work::add(1);
        let href = htmlparts::stored_written_href_with(base, &raw.href);
        // The resolved form only when the base decides where the address goes, and only when
        // that base is known.
        let resolved = match (base, unknown_base) {
            (_, Some(sc)) if htmlparts::needs_base(sc, &raw.href) => None,
            (Some(b), _)
                if htmlparts::needs_base(
                    &htmlparts::scheme(b.as_str()).unwrap_or_default(),
                    &raw.href,
                ) =>
            {
                htmlparts::resolve_checked_with(Some(b), &raw.href)
                    .ok()
                    .map(|r| htmlparts::stored_href(&r))
            }
            _ => None,
        };
        let canonical = raw
            .rel
            .split(' ')
            .any(|w| w.eq_ignore_ascii_case("canonical"));
        if canonical && page.canonical.is_none() {
            page.canonical = web_claim(&raw.href, base);
        }
        page.links.push(HeadLink {
            rel: raw.rel,
            href,
            resolved,
            media_type: raw.media_type,
            hreflang: raw.hreflang,
            title: raw.title,
        });
    }
    if page.canonical.is_none() {
        page.canonical = page
            .open_graph
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("og:url"))
            .and_then(|(_, v)| web_claim(v, base));
    }
    let n = |v: u32| v as usize;
    if head.left_out > 0 {
        l.info(
            losses::HEAD,
            format!(
                "{} left out: each of the meta, Open Graph, Twitter card, head link and \
                 Content-Language lists holds at most {}",
                were(n(head.left_out), "entry", "entries"),
                caps.max_meta
            ),
            LossReason::Limit,
        );
    }
    let mut cut = Vec::new();
    if head.cut_values > 0 {
        cut.push(format!(
            "{} cut at {} characters",
            were(n(head.cut_values), "text value", "text values"),
            caps.max_value_chars
        ));
    }
    if head.long_addresses > 0 {
        cut.push(format!(
            "{} longer than {} bytes {} left out",
            crate::plural::count(head.long_addresses, "address", "addresses"),
            caps.max_link_bytes,
            crate::plural::was(head.long_addresses)
        ));
    }
    if !cut.is_empty() {
        l.info(
            losses::HEAD,
            format!("in the head, {}", cut.join("; ")),
            LossReason::Limit,
        );
    }
    if head.rdfa_marks > 0 {
        l.info(
            losses::MARKUP,
            format!(
                "the page is marked up with RDFa (vocab or prefix on {}); RDFa is not read, only \
                 the Open Graph meta tags",
                crate::assets::count_of(n(head.rdfa_marks), "element")
            ),
            LossReason::NotImplemented,
        );
    }
}

/// `1 <one> was` or `<n> <many> were`.
fn were(n: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        crate::plural::count(n, one, many),
        crate::plural::was(n)
    )
}

/// What the scan of the tree found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// The value of the first `<meta http-equiv=default-style>`: the preferred style sheet
    /// set.
    pub(crate) default_style: Option<String>,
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
    /// The elements of `present` whose heading before them (in document order) stands in a
    /// sectioning element (`section`, `article`, `aside`, `nav`) that does not hold them: that
    /// heading names another part of the page, so a link to them does not land on it.
    pub(crate) astray: BTreeSet<htmlparts::NodeId>,
    /// The page's style sheets in document order, each with its scope: the text of each
    /// `style` element (an SVG one too) and each `link rel=stylesheet`. [`crate::styles`]
    /// joins them into one sheet per scope.
    pub(crate) pieces: Vec<Piece>,
    /// `style` elements whose rules are not applied: a `media` attribute that could not be
    /// read, or a stray `}`.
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

/// Scans the document tree once, in document order, shadow trees included (template contents
/// are not children, so they are not visited).
pub(crate) fn scan(
    tree: &Tree,
    input_base: Option<&htmlparts::Base>,
    input_unknown: Option<&str>,
    caps: &Caps,
    tick: &mut dyn FnMut() -> bool,
) -> Scan {
    let mut out = Scan::default();
    // The text of each `style` element as found (also the text the depth cap lifted out of it,
    // which stands after it), by element: an index into `raw`.
    let mut style_at: BTreeMap<htmlparts::NodeId, usize> = BTreeMap::new();
    let mut raw: Vec<RawStyle> = Vec::new();
    let mut first_base: Option<Result<Option<htmlparts::Base>, BaseDrop>> = None;
    let mut hrefs: Vec<&str> = Vec::new();
    // Each id (and `a` name) with its first element, and whether the heading before that
    // element stands in a section that does not hold it.
    let mut named: BTreeMap<&str, (htmlparts::NodeId, bool)> = BTreeMap::new();
    // The last heading of the document tree met so far, in document order, with the
    // sectioning element around it as its place in `open` (`None`: the body).
    let mut heading: Option<(htmlparts::NodeId, Option<(usize, htmlparts::NodeId)>)> = None;
    // The sectioning elements (`section`, `article`, `aside`, `nav`) around the node being
    // visited, outermost first, each with its depth. A node of depth `d` closes every open one
    // at depth `d` or deeper: in document order it comes after their content.
    let mut open: Vec<(u32, htmlparts::NodeId)> = Vec::new();
    // Each node with the shadow root of its tree (`None`: the document).
    // Each with its depth below the document.
    let mut stack: Vec<(htmlparts::NodeId, Option<htmlparts::NodeId>, u32)> = tree
        .children(tree.document())
        .iter()
        .rev()
        .map(|&c| (c, None, 0))
        .collect();
    while let Some((id, scope, depth)) = stack.pop() {
        work::add(1);
        while open.last().is_some_and(|&(d, _)| d >= depth) {
            open.pop();
        }
        // A node the depth cap lifted out of a shadow tree is still of that tree.
        let scope = tree.lifted_scope(id).or(scope);
        let sheet_scope = match scope {
            Some(root) => Scope::Shadow(root),
            // A `style` of a frameset page's `noframes` content styles that content only: a
            // browser that shows the frames never reads it.
            None if tree.from_noframes(id) => Scope::Noframes,
            None => Scope::Document,
        };
        match tree.kind(id) {
            NodeKind::Doctype {
                name,
                public_id,
                system_id,
            } if out.doctype.is_none() => {
                out.doctype = Some(doctype(name, public_id, system_id));
            }
            // A fragment names an element of the document tree only, never one inside a
            // shadow tree.
            NodeKind::Element(e) if scope.is_none() => {
                // A heading counts before its own id: a link to it lands on it.
                if e.ns == Ns::Html && is_heading(&e.local) {
                    heading = Some((id, open.len().checked_sub(1).map(|i| (i, open[i].1))));
                }
                // The heading before stands in a section that does not hold this element.
                let astray = heading.is_some_and(|(_, around)| {
                    around.is_some_and(|(i, s)| open.get(i).is_none_or(|&(_, o)| o != s))
                });
                if let Some(v) = tree.attr(id, "id").filter(|v| !v.is_empty()) {
                    named.entry(v).or_insert((id, astray));
                }
                if e.ns == Ns::Html
                    && e.local == "a"
                    && let Some(v) = tree.attr(id, "name").filter(|v| !v.is_empty())
                {
                    named.entry(v).or_insert((id, astray));
                }
                if e.ns == Ns::Html
                    && matches!(e.local.as_str(), "section" | "article" | "aside" | "nav")
                {
                    open.push((depth, id));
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
                "style" if css_type(tree.attr(id, "type")) => {
                    style_at.insert(id, raw.len());
                    raw.push(RawStyle::new(tree, id, sheet_scope, false, &mut out));
                    if let Some(p) = out.pieces.last_mut() {
                        p.title = title(tree, id, scope);
                    }
                }
                // `<meta http-equiv=default-style>` names the preferred style sheet set (the
                // first one with a value; HTML "default style state").
                "meta"
                    if out.default_style.is_none()
                        && scope.is_none()
                        && tree
                            .attr(id, "http-equiv")
                            .is_some_and(|v| v.trim().eq_ignore_ascii_case("default-style")) =>
                {
                    out.default_style = tree
                        .attr(id, "content")
                        .filter(|c| !c.is_empty())
                        .map(str::to_owned);
                }
                "link" => {
                    if let Some(href) = stylesheet_link(tree, id) {
                        out.pieces.push(Piece {
                            scope: sheet_scope,
                            title: title(tree, id, scope),
                            sheet: Sheet::Link {
                                href: href.to_string(),
                                media: tree.attr(id, "media").unwrap_or("").trim().to_string(),
                            },
                        });
                    }
                }
                _ => {}
            },
            // An SVG `style` styles the page's HTML too, as in a browser.
            NodeKind::Element(e) if e.ns == Ns::Svg && e.local == "style" => {
                style_at.insert(id, raw.len());
                raw.push(RawStyle::new(tree, id, sheet_scope, true, &mut out));
            }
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
            // Text the depth cap lifted out of a `style`: it stands after the element, and is
            // read into its sheet.
            NodeKind::Text(t) => {
                if let Some(&k) = tree.lifted_from(id).and_then(|from| style_at.get(&from)) {
                    work::add(t.len() as u64 / 64);
                    raw[k].text.push_str(t);
                }
            }
            _ => {}
        }
        // A host's shadow tree is part of the page: its sheets, links and targets count.
        if let Some(root) = tree.element(id).and_then(|e| e.shadow) {
            stack.extend(
                tree.children(root)
                    .iter()
                    .rev()
                    .map(|&c| (c, Some(root), depth + 1)),
            );
        }
        stack.extend(
            tree.children(id)
                .iter()
                .rev()
                .map(|&c| (c, scope, depth + 1)),
        );
    }
    for r in raw {
        r.finish(caps, &mut out);
    }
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
    for f in &out.keep {
        if let Some(&(n, astray)) = named.get(f.as_str()) {
            out.present.insert(f.clone(), n);
            if astray {
                out.astray.insert(n);
            }
        }
    }
    out
}

/// True for the HTML heading elements `h1` to `h6`.
fn is_heading(local: &str) -> bool {
    matches!(local, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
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

/// The text of one `style` element while the scan gathers it: its place in `pieces`.
struct RawStyle {
    at: usize,
    media: String,
    text: String,
}

impl RawStyle {
    /// Takes the element's own text children (an SVG `style` holds text only under the HTML
    /// parser; any element in it is not style text) and holds its place in the pieces.
    fn new(
        tree: &Tree,
        id: htmlparts::NodeId,
        scope: Scope,
        svg: bool,
        out: &mut Scan,
    ) -> RawStyle {
        let mut text = String::new();
        for &c in tree.children(id) {
            work::add(1);
            if let NodeKind::Text(t) = tree.kind(c) {
                work::add(t.len() as u64 / 64);
                text.push_str(t);
            }
        }
        out.pieces.push(Piece {
            scope,
            title: None,
            sheet: Sheet::Text {
                text: String::new(),
                svg,
            },
        });
        RawStyle {
            at: out.pieces.len() - 1,
            media: tree.attr(id, "media").unwrap_or("").trim().to_string(),
            text,
        }
    }

    /// Puts the gathered text in its piece, through [`wrap_sheet`]; a sheet it cannot wrap is
    /// counted in `style_skipped`.
    fn finish(self, caps: &Caps, out: &mut Scan) {
        let wrapped = wrap_sheet(self.text, &self.media, caps);
        if let Some(Piece {
            sheet: Sheet::Text { text, .. },
            ..
        }) = out.pieces.get_mut(self.at)
        {
            match wrapped {
                Some(w) => *text = w,
                None => out.style_skipped = out.style_skipped.saturating_add(1),
            }
        }
    }
}

/// One sheet's text made ready to join others: what it leaves open is closed (each sheet is
/// a sheet of its own in a browser, see [`htmlparts::sheet_end`]), and a `media` other than
/// empty, `all` or `screen` wraps it in an `@media` block, so the scanner applies the rules
/// only where it would (a print sheet hides nothing on screen). `None` for a sheet with a
/// stray `}` or a `media` value that could break out of that block (see [`safe_media`]).
pub(crate) fn wrap_sheet(mut text: String, media: &str, caps: &Caps) -> Option<String> {
    let end = htmlparts::sheet_end(&text, caps)?;
    text.push_str(&end);
    let media = media.trim();
    let plain = media.is_empty()
        || media.eq_ignore_ascii_case("all")
        || media.eq_ignore_ascii_case("screen");
    if plain {
        text.push('\n');
        Some(text)
    } else if !safe_media(media) {
        None
    } else {
        work::add(text.len() as u64 / 64);
        Some(format!("@media {media} {{\n{text}\n}}\n"))
    }
}

/// The `href` of a `link` that is a style sheet a browser applies: `rel` has the token
/// `stylesheet` and not `alternate` (an alternate sheet is off until a reader picks it), no
/// `disabled` attribute, and an `href` that is not empty.
fn stylesheet_link(tree: &Tree, id: htmlparts::NodeId) -> Option<&str> {
    let rel = tree.attr(id, "rel")?;
    work::add(1 + rel.len() as u64 / 64);
    let mut sheet = false;
    for token in rel.split_ascii_whitespace() {
        if token.eq_ignore_ascii_case("alternate") {
            return None;
        }
        sheet |= token.eq_ignore_ascii_case("stylesheet");
    }
    if !sheet || tree.attr(id, "disabled").is_some() || !css_type(tree.attr(id, "type")) {
        return None;
    }
    tree.attr(id, "href").filter(|h| !h.trim().is_empty())
}

/// Whether a `type` attribute of a `style` or style sheet `link` lets a browser read the sheet
/// as CSS: absent, empty or `text/css` (a `link` may add parameters).
fn css_type(t: Option<&str>) -> bool {
    t.is_none_or(|t| {
        let essence = t.split(';').next().unwrap_or("").trim();
        essence.is_empty() || essence.eq_ignore_ascii_case("text/css")
    })
}

/// The style sheet set title of a sheet: its `title`, in the document tree only (CSSOM: a
/// sheet in a shadow tree has none).
fn title(tree: &Tree, id: htmlparts::NodeId, scope: Option<htmlparts::NodeId>) -> Option<String> {
    if scope.is_some() {
        return None;
    }
    tree.attr(id, "title")
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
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
