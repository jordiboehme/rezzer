// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The page's style sheets for the hidden check (spec 14): one joined sheet per scope.
//!
//! - A scope is the document, a frameset page's `noframes` content, or one shadow root (spec
//!   13.5: a shadow root's sheets apply inside its tree only). Every sheet of a scope joins
//!   that scope's one sheet, so each element is probed once ([`htmlparts::hidden`])
//! - The text of each `style` element (an SVG one too, as a browser applies it to the page's
//!   HTML) is read in its scope. An `@import` in an SVG `style` is not followed (its address
//!   never leaves the picture's markup) and is counted
//! - A `link rel=stylesheet` and an `@import` are resolved against the page's base (an
//!   `@import` in a part against that part's address) and looked up in the caller's parts
//!   ([`PartResolver`]). A part found is read into the scope's sheet, its `@import` rules
//!   followed in turn; it is reported used. A part is read once per scope (a visited set by
//!   part id), so a loop of imports ends. `@import` goes `Caps::max_import_depth` levels deep
//!   (the sheet of a `style` or a `link` is level 0); a sheet past that is not read, and named
//!   in a Limit loss. A `media` other than `all` or `screen` (on the `link`, or on the sheet
//!   that imports) wraps the sheet, so a print sheet hides nothing
//! - A `data:` style sheet is in the page: decoded and read as a part
//! - A sheet no part has is remote or local (as a picture's address, spec 4.4): listed once,
//!   never fetched or read. A part over the part cap, a `cid:` part that is not there and an
//!   address that cannot be used are said in losses
//!
//! Work: one step per piece and per address looked up; the bytes of each sheet read are
//! counted by the decoder and by the CSS scanner (each sheet text is scanned once to find its
//! `@import` rules when it has one, then once as part of its scope's sheet).

use std::collections::{BTreeMap, BTreeSet};

use htmlparts::{Base, Caps, CssFacts, NodeId, ScopedSheet};
use rezzer_model::LossReason;

use crate::assets::{Outcome, elsewhere};
use crate::losses::{self, Losses};
use crate::page::wrap_sheet;
use crate::plural::{count, has, is, its, pick, was};
use crate::{PartMiss, PartResolver, work};

/// Addresses named one by one in a loss; the rest are counted. Reason: as for pictures, a
/// loss is a line for a reader, and ten addresses show where to look.
const MAX_NAMED: usize = 10;

/// The tree a sheet styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Scope {
    Document,
    /// A frameset page's `noframes` content (see [`htmlparts::ScopedSheet::noframes`]).
    Noframes,
    /// The tree of this shadow root.
    Shadow(NodeId),
}

/// One style sheet of the page, in document order, with its scope.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) scope: Scope,
    pub(crate) sheet: Sheet,
    /// Its `title` in the document tree: the style sheet set it belongs to.
    pub(crate) title: Option<String>,
}

/// What the page says about how its sheets are read.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PageStyle<'a> {
    /// The encoding the page was decoded with: the last fallback of a part's decoding.
    pub(crate) encoding: Option<&'a str>,
    /// The preferred style sheet set a `<meta http-equiv=default-style>` names.
    pub(crate) default_style: Option<&'a str>,
    /// The page is in quirks mode: a sheet part of the page's own origin applies whatever
    /// media type it has (HTML, link type "stylesheet").
    pub(crate) quirks: bool,
}

#[derive(Debug)]
pub(crate) enum Sheet {
    /// A `style` element's text, ready to join (see [`crate::page::wrap_sheet`]); empty when
    /// it was not applied.
    Text { text: String, svg: bool },
    /// A `link rel=stylesheet`: its `href` as written and its `media`.
    Link { href: String, media: String },
}

/// A count with the first addresses.
#[derive(Debug, Default)]
struct Named {
    n: u32,
    first: Vec<String>,
}

impl Named {
    fn add(&mut self, address: String) {
        self.n = self.n.saturating_add(1);
        if self.first.len() < MAX_NAMED {
            self.first.push(address);
        }
    }

    /// The addresses named, and how many more there are.
    fn list(&self) -> String {
        let mut s = self.first.join(", ");
        let more = (self.n as usize).saturating_sub(self.first.len());
        if more > 0 {
            s.push_str(&format!(" and {more} more"));
        }
        s
    }
}

/// What [`build`] gives.
#[derive(Debug, Default)]
pub(crate) struct Styles {
    /// One sheet per scope; the document's always.
    pub(crate) sheets: Vec<ScopedSheet>,
    /// The facts of all sheets, said with the page's style losses.
    pub(crate) css: CssFacts,
    /// Sheets whose rules are not applied: a stray `}` or a `media` that is not read.
    pub(crate) skipped: u32,
    /// The ids of the parts read.
    pub(crate) used: BTreeSet<String>,
    /// Remote (`true`) and local addresses of sheets not read, each once, in page order: the
    /// caller lists them.
    pub(crate) listed: Vec<(bool, String)>,
    too_deep: Named,
    cut: Vec<(String, u64)>,
    cut_n: u32,
    /// Sheet parts without bytes for another reason: by reason, the count and the first
    /// few addresses.
    unread: std::collections::BTreeMap<crate::PartCut, (u32, Vec<String>)>,
    /// The ids of the parts counted in `cut_n` and `unread`: two addresses of one part
    /// count once.
    part_ids: BTreeSet<String>,
    over_total: Named,
    missing: Named,
    unusable: u32,
    no_base: u32,
    svg_imports: u32,
    /// `@import` rules not followed for their media list or `supports()` condition.
    conditional_imports: u32,
    /// Parts given for a sheet whose media type is not CSS, with the type.
    not_css: Named,
}

/// A sheet to look up.
struct Load {
    written: String,
    /// What it resolves against: the page's base (`None` with `page`: none), or the address of
    /// the part that imports it.
    against: Option<Base>,
    page: bool,
    level: u32,
    media: String,
    scope: Scope,
}

/// True when the text may hold an `@import` rule: the scan for the targets runs only then.
fn may_import(text: &str) -> bool {
    work::add(text.len() as u64 / 64);
    text.as_bytes()
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"@import"))
}

/// The `@import` targets of a sheet a browser follows, as written, and how many imports were
/// not followed for their condition (see [`htmlparts::CssFacts::conditional_imports`]).
fn imports(text: &str, caps: &Caps) -> (Vec<String>, u32) {
    if !may_import(text) {
        return (Vec::new(), 0);
    }
    let f = htmlparts::style_sheet(text, caps).1;
    (f.imports, f.conditional_imports)
}

/// Joins the page's sheets into one sheet per scope, following `link` and `@import` into the
/// caller's parts (see the module docs). `unknown_base` is the scheme of a page base that was
/// not used: an address that needs it resolves to nothing known.
pub(crate) fn build(
    pieces: &[Piece],
    page: PageStyle<'_>,
    base: Option<&Base>,
    unknown_base: Option<&str>,
    resolver: Option<&dyn PartResolver>,
    caps: &Caps,
) -> Styles {
    let mut out = Styles::default();
    let mut joined: BTreeMap<Scope, String> = BTreeMap::new();
    joined.insert(Scope::Document, String::new());
    let mut visited: BTreeSet<(Scope, bool, String)> = BTreeSet::new();
    let mut listed: BTreeSet<String> = BTreeSet::new();
    // Bytes of parts read, over all scopes. Reason: one scope's sheet is read up to
    // `Caps::max_css_bytes`; the same bound for all parts together keeps a page whose many
    // shadow roots link one large part from copying it once per root.
    let mut part_bytes = 0usize;
    let mut queue: Vec<Load> = Vec::new();
    // The preferred style sheet set (HTML, CSSOM): named by `default-style`, else by the
    // first titled sheet the page makes. A sheet of another set is not applied.
    let mut preferred: Option<String> = page.default_style.map(str::to_owned);
    for piece in pieces {
        work::add(1);
        if let (Some(t), Some(p)) = (&piece.title, &preferred)
            && t != p
        {
            continue;
        }
        // A titled link whose part is given but is no sheet (not CSS, missing, unusable)
        // makes no sheet and names no set.
        let failed_before = out.failed();
        match &piece.sheet {
            Sheet::Text { text, svg } => {
                let (found, conditional) = imports(text, caps);
                if *svg {
                    out.svg_imports = out
                        .svg_imports
                        .saturating_add(u32::try_from(found.len()).unwrap_or(u32::MAX));
                } else {
                    out.conditional_imports = out.conditional_imports.saturating_add(conditional);
                    queue.extend(found.into_iter().rev().map(|written| Load {
                        written,
                        against: base.cloned(),
                        page: true,
                        level: 1,
                        media: String::new(),
                        scope: piece.scope,
                    }));
                }
                joined.entry(piece.scope).or_default().push_str(text);
            }
            Sheet::Link { href, media } => queue.push(Load {
                written: href.clone(),
                against: base.cloned(),
                page: true,
                level: 0,
                media: media.clone(),
                scope: piece.scope,
            }),
        }
        while let Some(load) = queue.pop() {
            work::add(1);
            let Some(text) = load_one(
                &load,
                page,
                base,
                unknown_base,
                resolver,
                caps,
                &mut part_bytes,
                &mut visited,
                &mut listed,
                &mut out,
            ) else {
                continue;
            };
            let (text, address) = text;
            let (found, conditional) = imports(&text, caps);
            out.conditional_imports = out.conditional_imports.saturating_add(conditional);
            let against = Base::new(&address);
            queue.extend(found.into_iter().rev().map(|written| Load {
                written,
                against: against.clone(),
                page: false,
                level: load.level.saturating_add(1),
                media: load.media.clone(),
                scope: load.scope,
            }));
            match wrap_sheet(text, &load.media, caps) {
                Some(t) => joined.entry(load.scope).or_default().push_str(&t),
                None => out.skipped = out.skipped.saturating_add(1),
            }
        }
        if let Some(t) = &piece.title
            && preferred.is_none()
            && (matches!(piece.sheet, Sheet::Text { .. }) || out.failed() == failed_before)
        {
            preferred = Some(t.clone());
        }
    }
    for (scope, text) in joined {
        let (sheet, facts) = htmlparts::style_sheet(&text, caps);
        merge(&mut out.css, facts);
        out.sheets.push(ScopedSheet {
            sheet,
            scope: match scope {
                Scope::Shadow(root) => Some(root),
                _ => None,
            },
            noframes: scope == Scope::Noframes,
        });
    }
    out
}

/// Looks up one sheet: its text and the address it was found at when a part (or a `data:`
/// address) gives it, else `None` with the outcome counted or listed.
#[allow(clippy::too_many_arguments)]
fn load_one(
    load: &Load,
    page: PageStyle<'_>,
    base: Option<&Base>,
    unknown_base: Option<&str>,
    resolver: Option<&dyn PartResolver>,
    caps: &Caps,
    part_bytes: &mut usize,
    visited: &mut BTreeSet<(Scope, bool, String)>,
    listed: &mut BTreeSet<String>,
    out: &mut Styles,
) -> Option<(String, String)> {
    let written = load.written.as_str();
    if load.page
        && let Some(sc) = unknown_base
        && htmlparts::needs_base(sc, written)
    {
        out.no_base = out.no_base.saturating_add(1);
        return None;
    }
    let Ok(resolved) = htmlparts::resolve_checked_with(load.against.as_ref(), written) else {
        out.unusable = out.unusable.saturating_add(1);
        return None;
    };
    work::add(resolved.len() as u64 / 64);
    // A part is named without the fragment.
    let resolved = resolved.split('#').next().unwrap_or("").to_string();
    let stored = htmlparts::stored_href(&resolved);
    // An address looked up once in a scope is not looked up again: an import loop costs one
    // lookup per sheet. Checked before the depth, so a loop at the depth limit is no loss.
    let key = (load.scope, false, format!("#{resolved}"));
    if visited.contains(&key) {
        return None;
    }
    if load.level > caps.max_import_depth {
        out.too_deep.add(stored);
        return None;
    }
    visited.insert(key);
    // `part` is the id to report used; a `data:` sheet is no part.
    let mut take = |key: String, part: bool, bytes: &[u8], charset: Option<&str>| {
        if !visited.insert((load.scope, part, key.clone())) {
            return None;
        }
        if part_bytes.saturating_add(bytes.len()) > caps.max_css_bytes {
            out.over_total.add(stored.clone());
            return None;
        }
        *part_bytes += bytes.len();
        if part {
            out.used.insert(key);
        }
        Some(htmlparts::decode_css(bytes, charset, page.encoding))
    };
    if htmlparts::scheme(&resolved).as_deref() == Some("data") {
        let Ok(bytes) = htmlparts::decode_data_url(written.trim(), caps.max_data_url_bytes) else {
            out.unusable = out.unusable.saturating_add(1);
            return None;
        };
        // Read once per scope, keyed by its address (an import of it in itself is a loop).
        let text = take(resolved.clone(), false, &bytes, None);
        return text.map(|t| (t, resolved));
    }
    let got = match resolver {
        Some(r) => r.resolve(written, &resolved),
        None => Err(PartMiss::NotFound),
    };
    match got {
        Ok(part) => {
            // A browser applies a linked or imported sheet only when it is served as CSS.
            // An empty type is unknown, and read.
            let essence = part
                .media_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let quirk = page.quirks && same_origin(base, &resolved);
            if !essence.is_empty() && essence != "text/css" && !quirk {
                out.not_css.add(format!("{stored} ({essence})"));
                return None;
            }
            let text = take(part.id.clone(), true, part.bytes, part.charset.as_deref())?;
            Some((text, resolved))
        }
        Err(PartMiss::Cut { size, part }) => {
            if out.part_ids.insert(part) {
                out.cut_n = out.cut_n.saturating_add(1);
                if out.cut.len() < MAX_NAMED {
                    out.cut.push((stored, size));
                }
            }
            None
        }
        Err(PartMiss::Unread { why, part }) => {
            if out.part_ids.insert(part) {
                let (n, named) = out.unread.entry(why).or_default();
                *n = n.saturating_add(1);
                if named.len() < MAX_NAMED {
                    named.push(stored);
                }
            }
            None
        }
        Err(PartMiss::NotFound) if htmlparts::scheme(&resolved).as_deref() == Some("cid") => {
            out.missing.add(stored);
            None
        }
        Err(PartMiss::NotFound) => {
            match elsewhere(written, &resolved) {
                (Outcome::Remote, _, address) if !address.is_empty() => {
                    if listed.insert(address.clone()) {
                        out.listed.push((true, address));
                    }
                }
                (Outcome::Local, _, address) if !address.is_empty() => {
                    if listed.insert(address.clone()) {
                        out.listed.push((false, address));
                    }
                }
                _ => out.unusable = out.unusable.saturating_add(1),
            }
            None
        }
    }
}

/// Whether `address` has the origin of the page's base: scheme, host and port compared
/// without case, a default port (80 for http, 443 for https) and user info left out. An
/// address with no host (a `cid:` part of the same file) is the page's own; an address with a
/// host never is when the page has no base with a host.
fn same_origin(base: Option<&Base>, address: &str) -> bool {
    fn origin(a: &str) -> Option<String> {
        let at = a.find("://")?;
        let scheme = a[..at].to_ascii_lowercase();
        let rest = &a[at + 3..];
        let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
        let authority = &rest[..end];
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = host.to_ascii_lowercase();
        let host = match scheme.as_str() {
            "http" => host.strip_suffix(":80").unwrap_or(&host).to_owned(),
            "https" => host.strip_suffix(":443").unwrap_or(&host).to_owned(),
            _ => host,
        };
        Some(format!("{scheme}://{host}"))
    }
    match (base.and_then(|b| origin(b.as_str())), origin(address)) {
        (Some(b), Some(a)) => a == b,
        (None, Some(_)) => false,
        (_, None) => true,
    }
}

impl Styles {
    /// A count of the sheets that were given but are no sheet: a part that is not CSS, a
    /// missing `cid:` part, an address that cannot be used.
    fn failed(&self) -> (u32, u32, u32, u32) {
        (self.not_css.n, self.missing.n, self.unusable, self.no_base)
    }
}

/// Adds the facts of one scope's sheet to the page's.
fn merge(into: &mut CssFacts, n: CssFacts) {
    into.rules = into.rules.saturating_add(n.rules);
    into.unmatched_hiding = into.unmatched_hiding.saturating_add(n.unmatched_hiding);
    into.positioned = into.positioned.saturating_add(n.positioned);
    into.conditional_skipped = into
        .conditional_skipped
        .saturating_add(n.conditional_skipped);
    for hit in n.cut {
        if !into.cut.iter().any(|h| h.cap == hit.cap) {
            into.cut.push(hit);
        }
    }
}

/// `n style sheets` or `1 style sheet`.
fn sheets(n: u32) -> String {
    count(n, "style sheet", "style sheets")
}

impl Styles {
    /// The losses of the sheets that were not read. `over` counts the addresses of
    /// [`Styles::listed`] the page's address total left out of the list.
    /// `container` names what holds the page's parts (`archive`, `mail`).
    pub(crate) fn losses(&self, over: u32, caps: &Caps, container: &str, l: &mut Losses) {
        let not_listed = |n: u32| {
            if n > 0 {
                format!(
                    " ({n} {} not listed: the addresses the page stores reached their limit)",
                    was(n)
                )
            } else {
                String::new()
            }
        };
        let mut what = Vec::new();
        let root = self
            .listed
            .iter()
            .filter(|(rem, a)| !*rem && crate::assets::from_root(a))
            .count();
        let root = u32::try_from(root).unwrap_or(u32::MAX);
        let (all_remote, all_local) =
            self.listed.iter().fold(
                (0u32, 0u32),
                |(r, lo), (rem, _)| {
                    if *rem { (r + 1, lo) } else { (r, lo + 1) }
                },
            );
        if all_remote > 0 {
            what.push(format!(
                "{} {} {} not fetched",
                sheets(all_remote),
                pick(all_remote, "at a remote address", "at remote addresses"),
                was(all_remote)
            ));
        }
        if all_local > 0 {
            what.push(format!(
                "{} {} not read",
                crate::assets::local_where(
                    all_local,
                    root,
                    ("style sheet", "style sheets"),
                    (
                        "at an address relative to the page",
                        "at addresses relative to the page"
                    )
                ),
                was(all_local)
            ));
        }
        if !what.is_empty() {
            l.info(
                losses::STYLES,
                format!(
                    "{}; {} hiding rules are not applied; {} listed{}",
                    what.join("; "),
                    its(all_remote + all_local),
                    pick(
                        all_remote + all_local,
                        "its address is",
                        "their addresses are"
                    ),
                    not_listed(over)
                ),
                LossReason::NotImplemented,
            );
        }
        if self.too_deep.n > 0 {
            let max = caps.max_import_depth;
            l.info(
                losses::STYLES,
                format!(
                    "{} imported past the limit of {} of @import {} not read; {} hiding rules \
                     are not applied: {}",
                    sheets(self.too_deep.n),
                    count(max, "level", "levels"),
                    was(self.too_deep.n),
                    its(self.too_deep.n),
                    self.too_deep.list()
                ),
                LossReason::Limit,
            );
        }
        if self.cut_n > 0 {
            let mut named: Vec<String> = self
                .cut
                .iter()
                .map(|(a, size)| format!("{a} ({size} bytes)"))
                .collect();
            let more = (self.cut_n as usize).saturating_sub(self.cut.len());
            if more > 0 {
                named.push(format!("and {more} more"));
            }
            l.info(
                losses::STYLES,
                format!(
                    "{} {} over the part size limit and {} not read; {} hiding rules are not \
                     applied: {}",
                    sheets(self.cut_n),
                    pick(self.cut_n, "is a part", "are parts"),
                    was(self.cut_n),
                    its(self.cut_n),
                    named.join(", ")
                ),
                LossReason::Limit,
            );
        }
        for (why, (n, named)) in &self.unread {
            let more = (*n as usize).saturating_sub(named.len());
            let mut named = named.clone();
            if more > 0 {
                named.push(format!("and {more} more"));
            }
            l.info(
                losses::STYLES,
                format!(
                    "{} not read, as {} {}; {} hiding rules are not applied: {}",
                    sheets(*n),
                    pick(*n, "a part", "parts"),
                    why.says(*n == 1, container),
                    its(*n),
                    named.join(", ")
                ),
                why.reason(),
            );
        }
        if self.over_total.n > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} {} not read: the style sheets read reached the limit of {} bytes; {} \
                     hiding rules are not applied: {}",
                    sheets(self.over_total.n),
                    was(self.over_total.n),
                    caps.max_css_bytes,
                    its(self.over_total.n),
                    self.over_total.list()
                ),
                LossReason::Limit,
            );
        }
        if self.missing.n > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} {} that {} not in the file; {} hiding rules are not applied: {}",
                    sheets(self.missing.n),
                    pick(self.missing.n, "names a part", "name parts"),
                    is(self.missing.n),
                    its(self.missing.n),
                    self.missing.list()
                ),
                LossReason::Damaged,
            );
        }
        let unusable = self.unusable.saturating_add(self.no_base);
        if unusable > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} {} an address that cannot be used (a scheme that names no file, a data \
                     address that does not decode, or a relative address under a base address \
                     that was not used); {} hiding rules are not applied",
                    sheets(unusable),
                    has(unusable),
                    its(unusable)
                ),
                LossReason::Unsupported,
            );
        }
        if self.conditional_imports > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} only in print, on some screens or under a supports() condition and \
                     {} not followed; content {} hiding rules may hide is kept",
                    count(
                        self.conditional_imports,
                        "@import rule applies",
                        "@import rules apply"
                    ),
                    was(self.conditional_imports),
                    its(self.conditional_imports)
                ),
                LossReason::Uncertain,
            );
        }
        if self.not_css.n > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} given with a media type that is not CSS and not applied, as \
                     a browser does: {}",
                    count(self.not_css.n, "style sheet is", "style sheets are"),
                    self.not_css.list()
                ),
                LossReason::Unsupported,
            );
        }
        if self.svg_imports > 0 {
            l.info(
                losses::STYLES,
                format!(
                    "{} imported with @import in SVG style elements {} not read; {} hiding rules \
                     are not applied",
                    sheets(self.svg_imports),
                    was(self.svg_imports),
                    its(self.svg_imports)
                ),
                LossReason::NotImplemented,
            );
        }
    }
}
