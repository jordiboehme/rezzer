// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small CSS scanner that reads only what hides content: `display: none`, `visibility:
//! hidden` and `collapse`, and counts `position: absolute` and `fixed`.
//!
//! It follows the CSS Syntax Level 3 facts that matter for skipping safely: comments, strings
//! with escapes (an unescaped newline ends a string), `url(` with an unquoted address, blocks
//! that nest, at-rules ending at `;` or a block, and every unterminated construct ending at
//! the end of the text. Where it simplifies, it says so:
//!
//! - A style rule's block is read as a list of declarations; rules nested inside a rule
//!   (CSS nesting) are not read.
//! - A closing bracket past the depth cap (`Caps::max_css_depth`) is matched by count, not by
//!   kind.
//! - Escapes are decoded in identifiers of selectors and property names, not in values.
//! - The cascade is not run: specificity, `!important` between rules, `visibility: visible`
//!   on a child and inheritance are not modelled. Only a later declaration in the same block
//!   overrides an earlier one (an `!important` one is not overridden by a plain one).
//! - A rule that would hide the whole page (`*`, `html` or `body` as the type of a selector)
//!   is not applied: such rules are anti-flicker patterns that a script undoes, and reading
//!   them would drop everything. They count as unmatched. A rule that only reaches the root
//!   by class or id (`.loading` on `<html class="loading">`) cannot be told apart when the
//!   sheet is read, so [`StyleSheet::hides_counted`] never hides the `html` and `body`
//!   elements, and [`StyleSheet::hides_page_root`] tells the caller that such a rule matched,
//!   to count it with the unmatched ones.
//!
//! Selectors read are a type, `.class`, `#id` and attribute tests (`[attr]`, `=`, `~=`, `|=`,
//! `^=`, `$=` and `*=`; a flag such as `i` is not read), as compounds and lists. Any other
//! selector (a combinator, a pseudo class) is not applied; a hiding rule with one counts in
//! [`CssFacts::unmatched_hiding`] (once per rule, not per selector). A compound with more
//! than `Caps::max_css_parts` classes and attribute tests together is not read either
//! (`css_parts`; an id and a type come on top, so a compound can have two more tests).
//! Attribute values that HTML compares without case (`type`, `rel`, `lang` and the rest of
//! the list in the Selectors standard) are compared without case.
//!
//! Rules are indexed by one of their keys: an id, a class, an attribute name with its value
//! (`=`, `~=`, and `|=` by the part before the first `-`), an attribute name (`^=`, `$=`,
//! `*=` and plain presence) or a type. The key is the one with the fewest rules at insertion;
//! when even that bucket holds `Caps::max_css_bucket` rules, the rule is dropped (`css_bucket`)
//! and counted as unmatched.
//! An element looks up its own keys (each attribute gives a few), so matching costs the
//! element's keys plus the rules in those buckets, never rules times elements; the caller
//! charges [`StyleSheet::hides_counted`]'s checks to its work budget.
//!
//! The scan is linear in the bytes of the sheet: every byte is passed over a few times (the
//! rule, its prelude, its block) and counted in [`crate::work_steps`]. Whatever a helper
//! looks at beyond the cursor is counted too, and an escape is read from its own bytes only.

use std::collections::{BTreeMap, BTreeSet};

use crate::{CapHit, Caps, record_at, work};

/// Longest identifier kept from a selector. Reason: real tag, class and id names are far
/// shorter; a longer one is not a name a page uses to hide something, and keeping it would
/// let a sheet fill memory with one name.
const MAX_IDENT_BYTES: usize = 256;

/// Longest `@import` target kept. Reason: the address limit used for saved-from addresses
/// (2,048 bytes); a longer one is not a real style sheet address.
const MAX_IMPORT_BYTES: usize = 2048;

/// Most `@import` targets kept per sheet. Reason: real sheets import a handful; the caller
/// follows them to `Caps::max_import_depth` levels, never twice.
const MAX_IMPORTS: usize = 256;

/// Longest media query list read. Reason: real lists are under 100 bytes; a longer one is not
/// judged and its rules are skipped (the content is kept).
const MAX_MEDIA_BYTES: usize = 1024;

const DISPLAY_VALUES: &[&str] = &[
    "none",
    "block",
    "inline",
    "inline-block",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "table",
    "inline-table",
    "table-row",
    "table-cell",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-column",
    "table-column-group",
    "table-caption",
    "list-item",
    "contents",
    "flow-root",
    "run-in",
    "ruby",
    "ruby-base",
    "ruby-text",
    "-webkit-box",
    "-webkit-flex",
    "-webkit-inline-box",
];

/// How an attribute test compares the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    /// `[name]`
    Exists,
    /// `[name=value]`
    Eq,
    /// `[name~=word]`
    Word,
    /// `[name|=value]`: the value, or the value followed by `-`.
    Dash,
    /// `[name^=value]`
    Prefix,
    /// `[name$=value]`
    Suffix,
    /// `[name*=value]`
    Substr,
}

/// One attribute test of a compound selector.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AttrTest {
    /// The attribute name, lower case.
    name: String,
    op: Op,
    /// The value to compare; lower case when the attribute's values are case-insensitive in
    /// HTML (see [`ci_values`]). Empty for `Exists`.
    value: String,
}

/// One compound selector: a type, an id, classes and attribute tests that must all hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Compound {
    /// The type selector, lower case.
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<AttrTest>,
}

/// Attributes whose values HTML compares without case in a selector (the list of the
/// Selectors standard, for HTML elements).
fn ci_values(name: &str) -> bool {
    matches!(
        name,
        "accept"
            | "accept-charset"
            | "align"
            | "alink"
            | "axis"
            | "bgcolor"
            | "charset"
            | "checked"
            | "clear"
            | "codetype"
            | "color"
            | "compact"
            | "declare"
            | "defer"
            | "dir"
            | "direction"
            | "disabled"
            | "enctype"
            | "face"
            | "frame"
            | "hreflang"
            | "http-equiv"
            | "lang"
            | "language"
            | "link"
            | "media"
            | "method"
            | "multiple"
            | "nohref"
            | "noresize"
            | "noshade"
            | "nowrap"
            | "readonly"
            | "rel"
            | "rev"
            | "rules"
            | "scope"
            | "scrolling"
            | "selected"
            | "shape"
            | "target"
            | "text"
            | "type"
            | "valign"
            | "valuetype"
            | "vlink"
    )
}

/// The part of an attribute value before its first `-`.
fn first_segment(v: &str) -> &str {
    v.split('-').next().unwrap_or("")
}

/// The hiding rules of a style sheet, ready to match elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSheet {
    rules: Vec<Compound>,
    /// Rule indexes by key: `#id`, `.class`, `[name`, `[name=value`, `[name~word`,
    /// `[name|segment` or `<tag`.
    index: BTreeMap<String, Vec<u32>>,
    seen: BTreeSet<Compound>,
    /// Compounds dropped because their bucket was full, up to `Caps::max_css_rules`, so a
    /// repeated one is counted once.
    refused: BTreeSet<Compound>,
    /// The per-element limits of [`Caps`] this sheet was built with.
    max_keys: usize,
    max_checks: usize,
    /// `Caps::max_nodes`: the hidden check's budget of sheet probes per page.
    max_probes: usize,
}

impl Default for StyleSheet {
    fn default() -> Self {
        let caps = Caps::default();
        StyleSheet::with_limits(&caps)
    }
}

/// The answer of [`StyleSheet::hides_counted`] for one element.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HideCheck {
    /// A hiding rule matched.
    pub hidden: bool,
    /// The element reached `Caps::max_css_checks` before every key was looked at, so the
    /// answer is not complete: "hiding not checked". Never read it as visible. The caller
    /// records `CapHit "css_checks"` and counts the element once.
    pub not_checked: bool,
    /// Class words and attribute names past `Caps::max_css_keys` that were not looked up.
    /// The caller records `CapHit "css_keys"` and counts them.
    pub keys_dropped: u32,
}

impl HideCheck {
    /// True when every key of the element was looked at.
    pub fn complete(&self) -> bool {
        !self.not_checked && self.keys_dropped == 0
    }
}

/// What a scan found besides the rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CssFacts {
    /// Style rules read (the cap `max_css_rules` counts them).
    pub rules: u32,
    /// Hiding rules with at least one selector that was not applied (see the module docs).
    /// Counted per rule, not per selector.
    pub unmatched_hiding: u32,
    /// Rules with `position: absolute` or `fixed`.
    pub positioned: u32,
    /// Hiding rules inside a conditional block that was skipped and so not applied: `@media`
    /// (print, a width, `prefers-*`, `not`), `@supports not (...)`, `@container`, `@scope`, and
    /// any such block (or `@media` or `@supports` that would be read) below `max_css_depth`,
    /// where only the rules at the block's own level are counted. The number says how many
    /// rules the reader did not take; it does not count rules in other unread at-rules.
    pub conditional_skipped: u32,
    /// The targets of `@import`, as written, never fetched. The caller resolves them.
    pub imports: Vec<String>,
    /// `@import` rules not followed for their condition: a media list Rezzer does not apply
    /// (print, a width, `prefers-*`, as `@media`) or `supports(not ...)`.
    pub conditional_imports: u32,
    /// The caps that were reached: `css_bytes`, `css_rules`, `css_depth`, `css_imports`,
    /// `css_parts`.
    pub cut: Vec<CapHit>,
}

impl StyleSheet {
    fn with_limits(caps: &Caps) -> Self {
        StyleSheet {
            rules: Vec::new(),
            index: BTreeMap::new(),
            seen: BTreeSet::new(),
            refused: BTreeSet::new(),
            max_keys: caps.max_css_keys,
            max_checks: caps.max_css_checks,
            max_probes: caps.max_nodes,
        }
    }

    /// The limits this sheet was built with: `Caps::max_css_keys` and `Caps::max_css_checks`
    /// per element, and `Caps::max_nodes`, the hidden check's budget of sheet probes per page.
    pub(crate) fn limits(&self) -> (usize, usize, usize) {
        (self.max_keys, self.max_checks, self.max_probes)
    }

    /// Number of selectors kept.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// True when no selector is kept.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether a hiding rule matches an element with this local name (compared without case)
    /// and these attributes as (name, value) pairs, with the report of the per-element limits.
    /// There is no plain yes or no on purpose: an element that reached a limit has an answer
    /// that is not complete (see [`HideCheck`]), and the caller must count that.
    ///
    /// Adds to `checks` every key looked up and every rule tested, so the caller can charge
    /// them to its work budget. One element costs at most `Caps::max_css_checks` checks and
    /// looks up at most `Caps::max_css_keys` class words and attribute names; what was left
    /// unchecked is in the answer.
    pub fn hides_counted(&self, tag: &str, attrs: &[(&str, &str)], checks: &mut u64) -> HideCheck {
        if is_page_root(tag) {
            return HideCheck::default();
        }
        self.probe(tag, attrs, checks)
    }

    /// The answer for the `html` or `body` element, where a matching rule is not applied (it
    /// would drop the whole page); any other element gives the empty answer. The caller counts
    /// the page once, as a flag (one more unmatched hiding rule when `hidden` or `not_checked`
    /// is true for any `html` or `body` element: an element that stopped early may have had a
    /// match), not as a number of rules.
    pub fn hides_page_root(&self, tag: &str, attrs: &[(&str, &str)]) -> HideCheck {
        if is_page_root(tag) {
            self.probe(tag, attrs, &mut 0)
        } else {
            HideCheck::default()
        }
    }

    fn probe(&self, tag: &str, attrs: &[(&str, &str)], checks: &mut u64) -> HideCheck {
        let mut out = HideCheck::default();
        if self.rules.is_empty() {
            return out;
        }
        // The element once: attribute names in lower case (the first of a name counts), the
        // class words as a set. Every byte of the attribute text is charged to the work count.
        let tag = tag.to_ascii_lowercase();
        let mut by_name: BTreeMap<String, &str> = BTreeMap::new();
        let mut text = 0u64;
        for (n, v) in attrs {
            text += (n.len() + v.len()) as u64;
            by_name.entry(n.to_ascii_lowercase()).or_insert(*v);
        }
        work::add(text);
        let classes: BTreeSet<&str> = by_name
            .get("class")
            .map(|c| {
                c.split(|c: char| c.is_ascii_whitespace())
                    .filter(|w| !w.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let view = View {
            tag: &tag,
            attrs: &by_name,
            classes: &classes,
        };
        let mut p = Prober {
            sheet: self,
            view: &view,
            used: 0,
            found: false,
            stopped: false,
        };
        p.run(attrs, &mut out);
        *checks += p.used as u64;
        work::add(p.used as u64);
        out.hidden = p.found;
        out
    }

    /// Keeps a compound. `Err(Some(size))` when its rarest bucket already holds `max_bucket`
    /// rules (`size` of them): it is dropped, so the cost of matching an element stays
    /// bounded. `Err(None)` when the same compound was dropped before (tracked up to
    /// `max_rules` of them, so the count of dropped rules is of distinct rules).
    fn add(
        &mut self,
        c: Compound,
        max_bucket: usize,
        max_rules: usize,
    ) -> Result<(), Option<usize>> {
        if self.seen.contains(&c) {
            return Ok(());
        }
        if self.refused.contains(&c) {
            return Err(None);
        }
        // The rarest key at this moment: the one with the fewest rules so far. An attribute
        // test with `=`, `~=` or `|=` is keyed by its value, so rules that differ only in the
        // value fall into different buckets.
        let mut keys: Vec<String> = Vec::new();
        if let Some(id) = &c.id {
            keys.push(format!("#{id}"));
        }
        keys.extend(c.classes.iter().map(|x| format!(".{x}")));
        keys.extend(c.attrs.iter().map(|t| match t.op {
            Op::Eq => format!("[{}={}", t.name, t.value),
            Op::Word => format!("[{}~{}", t.name, t.value),
            Op::Dash => format!("[{}|{}", t.name, first_segment(&t.value)),
            Op::Exists | Op::Prefix | Op::Suffix | Op::Substr => format!("[{}", t.name),
        }));
        if let Some(t) = &c.tag {
            keys.push(format!("<{t}"));
        }
        let key = keys
            .into_iter()
            .min_by_key(|k| self.index.get(k).map_or(0, Vec::len))
            .unwrap_or_default();
        let size = self.index.get(&key).map_or(0, Vec::len);
        if size >= max_bucket {
            if self.refused.len() < max_rules {
                self.refused.insert(c);
            }
            return Err(Some(size));
        }
        self.seen.insert(c.clone());
        let at = self.rules.len() as u32;
        self.rules.push(c);
        self.index.entry(key).or_default().push(at);
        Ok(())
    }
}

/// An element prepared for matching.
struct View<'a> {
    tag: &'a str,
    /// Attribute values by lower-case name.
    attrs: &'a BTreeMap<String, &'a str>,
    classes: &'a BTreeSet<&'a str>,
}

/// One element's walk over the index, with its checks counted against the cap.
/// Bytes of an attribute value a rule test compares or lowers per check it is charged. Reason:
/// a check is one key lookup or one test of a short value, tens of nanoseconds; comparing or
/// lowering 64 bytes costs about as much. Without a charge per byte, one test of a 1 MiB value
/// (the attribute cap) costs as much as about 16,000 checks, so the per-element cap
/// (`Caps::max_css_checks`) would not bound the time of an element. With it an element scans
/// at most `max_css_checks * 64` bytes in its rule tests (128 KiB with the default caps).
pub const CSS_BYTES_PER_CHECK: usize = 64;

struct Prober<'a> {
    sheet: &'a StyleSheet,
    view: &'a View<'a>,
    used: usize,
    found: bool,
    stopped: bool,
}

impl Prober<'_> {
    /// Looks up one key and tests the rules under it. `true` when the walk is over: a rule
    /// matched, or the checks of this element ran out.
    fn look(&mut self, key: &str, out: &mut HideCheck) -> bool {
        if self.stopped {
            return true;
        }
        self.used += 1;
        if self.used > self.sheet.max_checks {
            self.stopped = true;
            out.not_checked = true;
            return true;
        }
        let Some(bucket) = self.sheet.index.get(key) else {
            return false;
        };
        for &i in bucket {
            let Some(rule) = self.sheet.rules.get(i as usize) else {
                continue;
            };
            // Charged before the test, so a test the element cannot pay for is never run.
            self.used = self.used.saturating_add(rule.cost(self.view));
            if self.used > self.sheet.max_checks {
                self.used = self.sheet.max_checks + 1;
                self.stopped = true;
                out.not_checked = true;
                return true;
            }
            if rule.matches(self.view) {
                self.found = true;
                self.stopped = true;
                return true;
            }
        }
        false
    }

    fn run(&mut self, attrs: &[(&str, &str)], out: &mut HideCheck) {
        let mut keys = 0usize;
        if self.look(&format!("<{}", self.view.tag), out) {
            return;
        }
        if let Some(id) = self.view.attrs.get("id")
            && self.look(&format!("#{id}"), out)
        {
            return;
        }
        for w in self.view.classes {
            if keys >= self.sheet.max_keys {
                out.keys_dropped = out.keys_dropped.saturating_add(1);
                continue;
            }
            keys += 1;
            if self.look(&format!(".{w}"), out) {
                return;
            }
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (name, _) in attrs {
            let name = name.to_ascii_lowercase();
            if !seen.insert(name.clone()) {
                continue;
            }
            if keys >= self.sheet.max_keys {
                out.keys_dropped = out.keys_dropped.saturating_add(1);
                continue;
            }
            keys += 1;
            let value = self.view.attrs.get(&name).copied().unwrap_or("");
            if self.look(&format!("[{name}"), out) {
                return;
            }
            // `=` matches the whole value, so a value over the length limit has no key; `|=`
            // matches on the part before the first `-`, which is short whatever the value.
            if value.len() <= MAX_IDENT_BYTES {
                let v = if ci_values(&name) {
                    value.to_ascii_lowercase()
                } else {
                    value.to_owned()
                };
                if self.look(&format!("[{name}={v}"), out) {
                    return;
                }
            }
            let segment = first_segment(value);
            if segment.len() <= MAX_IDENT_BYTES {
                let seg = if ci_values(&name) {
                    segment.to_ascii_lowercase()
                } else {
                    segment.to_owned()
                };
                if self.look(&format!("[{name}|{seg}"), out) {
                    return;
                }
            }
            for w in value
                .split(|c: char| c.is_ascii_whitespace())
                .filter(|w| !w.is_empty() && w.len() <= MAX_IDENT_BYTES)
            {
                let w = if ci_values(&name) {
                    w.to_ascii_lowercase()
                } else {
                    w.to_owned()
                };
                if self.look(&format!("[{name}~{w}"), out) {
                    return;
                }
            }
        }
    }
}

fn is_page_root(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("html") || tag.eq_ignore_ascii_case("body")
}

impl AttrTest {
    fn matches(&self, have: &str) -> bool {
        if self.op == Op::Exists {
            return true;
        }
        // The bytes compared, and lowered for a value compared without case.
        work::add(have.len() as u64);
        let have_lower;
        let have = if ci_values(&self.name) {
            have_lower = have.to_ascii_lowercase();
            have_lower.as_str()
        } else {
            have
        };
        let want = self.value.as_str();
        match self.op {
            Op::Exists => true,
            Op::Eq => have == want,
            Op::Word => have
                .split(|c: char| c.is_ascii_whitespace())
                .any(|w| w == want),
            Op::Dash => have
                .strip_prefix(want)
                .is_some_and(|r| r.is_empty() || r.starts_with('-')),
            Op::Prefix => have.starts_with(want),
            Op::Suffix => have.ends_with(want),
            Op::Substr => have.contains(want),
        }
    }
}

impl Compound {
    /// The checks a test of this compound against `view` is charged: 1, and 1 per
    /// [`CSS_BYTES_PER_CHECK`] bytes of each value its attribute tests compare.
    fn cost(&self, view: &View<'_>) -> usize {
        self.attrs
            .iter()
            .filter(|t| t.op != Op::Exists)
            .filter_map(|t| view.attrs.get(&t.name))
            .fold(1usize, |n, v| {
                n.saturating_add(v.len() / CSS_BYTES_PER_CHECK)
            })
    }

    fn matches(&self, view: &View<'_>) -> bool {
        if self.tag.as_deref().is_some_and(|t| t != view.tag) {
            return false;
        }
        if let Some(id) = &self.id
            && view.attrs.get("id") != Some(&id.as_str())
        {
            return false;
        }
        if !self
            .classes
            .iter()
            .all(|c| view.classes.contains(c.as_str()))
        {
            return false;
        }
        self.attrs
            .iter()
            .all(|t| view.attrs.get(&t.name).is_some_and(|have| t.matches(have)))
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static LARGEST_DECODE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reads the first character of `bytes`. The only place where an escaped character is
/// decoded: the caller hands it the character's own bytes (at most 4), it adds their number to
/// the work count, and a debug build remembers the largest slice it was given, so a test can
/// see a decoder that looks at more than it should.
fn decode_char(bytes: &[u8]) -> Option<char> {
    work::add(bytes.len() as u64);
    #[cfg(debug_assertions)]
    LARGEST_DECODE.with(|l| l.set(l.get().max(bytes.len())));
    std::str::from_utf8(bytes).ok()?.chars().next()
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}

/// A cursor over CSS text. All methods keep `pos` within the text and move it forward.
struct Scan<'a> {
    b: &'a [u8],
    pos: usize,
    max_depth: usize,
    /// The deepest nesting seen and its first place, for the `css_depth` cap.
    deepest: usize,
    deepest_at: Option<usize>,
    /// What closes the comment, string or bare `url(` that the end of the text cut, once one
    /// was (see [`sheet_end`]).
    tail: Option<&'static str>,
}

/// The brackets open at a point of a scan: the closers it waits for, inner last, and those
/// past `max_depth`, which any closer ends.
#[derive(Default)]
struct Open {
    stack: Vec<u8>,
    over: usize,
}

impl<'a> Scan<'a> {
    fn new(b: &'a [u8], max_depth: usize) -> Self {
        Scan {
            b,
            pos: 0,
            max_depth,
            deepest: 0,
            deepest_at: None,
            tail: None,
        }
    }

    fn peek(&self, k: usize) -> Option<u8> {
        self.b.get(self.pos + k).copied()
    }

    /// Skips white space, comments and the `<!--` and `-->` tokens of old style sheets.
    fn skip_trivia(&mut self) {
        let start = self.pos;
        loop {
            match self.peek(0) {
                Some(c) if is_ws(c) => self.pos += 1,
                Some(b'/') if self.peek(1) == Some(b'*') => self.skip_comment(),
                Some(b'<') if self.b[self.pos..].starts_with(b"<!--") => self.pos += 4,
                Some(b'-') if self.b[self.pos..].starts_with(b"-->") => self.pos += 3,
                _ => break,
            }
        }
        work::add((self.pos - start) as u64);
    }

    /// At `/*`: past the closing `*/`, or to the end.
    fn skip_comment(&mut self) {
        let rest = &self.b[self.pos + 2..];
        self.pos = match rest.windows(2).position(|w| w == b"*/") {
            Some(i) => self.pos + 2 + i + 2,
            None => {
                self.tail = Some("*/");
                self.b.len()
            }
        };
    }

    /// At a backslash: past it and the character it escapes. A CR LF pair is one line break.
    fn skip_escape(&mut self) {
        let escaped = self.peek(1);
        self.pos = (self.pos + 2).min(self.b.len());
        if escaped == Some(b'\r') && self.peek(0) == Some(b'\n') {
            self.pos += 1;
        }
    }

    /// At a quote: past the closing quote. An unescaped newline ends the string without being
    /// consumed (a bad string), as does the end of the text.
    fn skip_string(&mut self) {
        let q = self.b[self.pos];
        self.pos += 1;
        while let Some(c) = self.peek(0) {
            match c {
                b'\\' => self.skip_escape(),
                c if c == q => {
                    self.pos += 1;
                    return;
                }
                b'\n' | b'\r' | 0x0C => return,
                _ => self.pos += 1,
            }
        }
        self.tail = Some(if q == b'"' { "\"" } else { "'" });
    }

    /// At `url(` with an unquoted address: past the `)`.
    fn is_bare_url(&self) -> bool {
        let at = self.pos;
        if at > 0 && is_ident_byte(self.b[at - 1]) {
            return false;
        }
        let rest = &self.b[at..];
        if rest.len() < 4 || !rest[..4].eq_ignore_ascii_case(b"url(") {
            return false;
        }
        let blanks = rest[4..].iter().take_while(|&&c| is_ws(c)).count();
        work::add(blanks as u64 + 4);
        !matches!(rest.get(4 + blanks), Some(b'"' | b'\''))
    }

    fn skip_bare_url(&mut self) {
        self.pos += 4;
        while let Some(c) = self.peek(0) {
            match c {
                b'\\' => self.skip_escape(),
                b')' => {
                    self.pos += 1;
                    return;
                }
                _ => self.pos += 1,
            }
        }
        self.tail = Some(")");
    }

    /// Moves to the first of `stops` outside any nested bracket, comment or string, and
    /// returns it without consuming it; `None` at the end of the text. A closer with nothing
    /// open is a stop if it is in `stops`, else an ordinary character. Brackets nest to
    /// `max_depth`; a deeper one is counted, not typed.
    fn skip_to(&mut self, stops: &[u8]) -> Option<u8> {
        self.skip_to_open(stops, &mut Open::default())
    }

    /// [`Scan::skip_to`], leaving in `open` the brackets still open where it stopped.
    fn skip_to_open(&mut self, stops: &[u8], open: &mut Open) -> Option<u8> {
        let start = self.pos;
        let Open { stack, over } = open;
        let found = loop {
            let Some(c) = self.peek(0) else { break None };
            let top_level = stack.is_empty() && *over == 0;
            match c {
                b'/' if self.peek(1) == Some(b'*') => self.skip_comment(),
                b'"' | b'\'' => self.skip_string(),
                b'\\' => self.skip_escape(),
                b'u' | b'U' if self.is_bare_url() => self.skip_bare_url(),
                b'(' | b'[' | b'{' => {
                    if top_level && stops.contains(&c) {
                        break Some(c);
                    }
                    if stack.len() < self.max_depth {
                        stack.push(match c {
                            b'(' => b')',
                            b'[' => b']',
                            _ => b'}',
                        });
                    } else {
                        *over += 1;
                    }
                    let depth = stack.len() + *over;
                    if depth > self.deepest {
                        self.deepest = depth;
                    }
                    if depth > self.max_depth && self.deepest_at.is_none() {
                        self.deepest_at = Some(self.pos);
                    }
                    self.pos += 1;
                }
                b')' | b']' | b'}' => {
                    if *over > 0 {
                        *over -= 1;
                        self.pos += 1;
                    } else if stack.last() == Some(&c) {
                        stack.pop();
                        self.pos += 1;
                    } else if top_level && stops.contains(&c) {
                        break Some(c);
                    } else {
                        self.pos += 1;
                    }
                }
                c if top_level && stops.contains(&c) => break Some(c),
                _ => self.pos += 1,
            }
        };
        work::add((self.pos - start) as u64);
        found
    }

    /// Reads an identifier at the cursor, decoding escapes. `None` when there is none.
    /// An identifier over the cap is read to its end and also gives `None`.
    fn ident(&mut self) -> Option<String> {
        let start = self.pos;
        let mut out: Vec<u8> = Vec::new();
        let mut too_long = false;
        loop {
            match self.peek(0) {
                Some(b'\\') => {
                    let Some(n) = self.peek(1) else { break };
                    if matches!(n, b'\n' | b'\r' | 0x0C) {
                        break;
                    }
                    self.pos += 1;
                    let mut hex = 0u32;
                    let mut digits = 0;
                    while digits < 6 && self.peek(0).is_some_and(|c| c.is_ascii_hexdigit()) {
                        hex = hex * 16 + char::from(self.b[self.pos]).to_digit(16).unwrap_or(0);
                        self.pos += 1;
                        digits += 1;
                    }
                    let ch = if digits > 0 {
                        // One white space after a hex escape belongs to it.
                        if self.peek(0).is_some_and(is_ws) {
                            self.pos += 1;
                        }
                        char::from_u32(hex)
                            .filter(|&c| c != '\0')
                            .unwrap_or('\u{FFFD}')
                    } else {
                        // Any other character stands for itself (it may be multi-byte): read
                        // it from its own at most 4 bytes, never from the rest of the text.
                        let first = self.b[self.pos];
                        let len = match first {
                            0xC0..=0xDF => 2,
                            0xE0..=0xEF => 3,
                            0xF0..=0xF7 => 4,
                            _ => 1,
                        };
                        let bytes = self.b.get(self.pos..self.pos + len).unwrap_or(&[]);
                        match decode_char(bytes) {
                            Some(c) => {
                                self.pos += len;
                                c
                            }
                            None => {
                                self.pos += 1;
                                '\u{FFFD}'
                            }
                        }
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                Some(c) if is_ident_byte(c) => {
                    out.push(c);
                    self.pos += 1;
                }
                _ => break,
            }
            if out.len() > MAX_IDENT_BYTES {
                too_long = true;
                out.clear();
            }
        }
        work::add((self.pos - start) as u64);
        if too_long || out.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(&out).into_owned())
        }
    }
}

/// What the declarations of one block say.
#[derive(Default, Clone, Copy)]
struct Slot {
    value: Option<bool>,
    important: bool,
}

impl Slot {
    fn set(&mut self, v: bool, important: bool) {
        if self.important && !important {
            return;
        }
        self.value = Some(v);
        self.important = important;
    }
}

#[derive(Default)]
struct Effects {
    display: Slot,
    visibility: Slot,
    position: Slot,
}

impl Effects {
    fn hides(&self) -> bool {
        self.display.value == Some(true) || self.visibility.value == Some(true)
    }

    fn positioned(&self) -> bool {
        self.position.value == Some(true)
    }
}

/// Reads the declarations of a block (or a `style` attribute).
fn declarations(text: &[u8], max_depth: usize) -> Effects {
    let mut fx = Effects::default();
    let mut s = Scan::new(text, max_depth);
    while s.pos < text.len() {
        let start = s.pos;
        s.skip_to(b";");
        let decl = &text[start..s.pos.min(text.len())];
        if s.peek(0) == Some(b';') {
            s.pos += 1;
        }
        declaration(decl, &mut fx);
    }
    fx
}

fn declaration(decl: &[u8], fx: &mut Effects) {
    let mut s = Scan::new(decl, 0);
    s.skip_trivia();
    let Some(name) = s.ident() else { return };
    s.skip_trivia();
    if s.peek(0) != Some(b':') {
        return;
    }
    let value = value_text(&decl[s.pos + 1..]);
    let (value, important) = match value.rsplit_once('!') {
        Some((v, rest)) if rest.trim().eq_ignore_ascii_case("important") => (v.trim(), true),
        Some(_) => return,
        None => (value.trim(), false),
    };
    let value = value.to_ascii_lowercase();
    if value.split_ascii_whitespace().count() != 1 {
        return;
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "display" if DISPLAY_VALUES.contains(&value.as_str()) => {
            fx.display.set(value == "none", important);
        }
        "visibility" if matches!(value.as_str(), "visible" | "hidden" | "collapse") => {
            fx.visibility.set(value != "visible", important);
        }
        "position"
            if matches!(
                value.as_str(),
                "static" | "relative" | "absolute" | "fixed" | "sticky"
            ) =>
        {
            fx.position
                .set(matches!(value.as_str(), "absolute" | "fixed"), important);
        }
        _ => {}
    }
    work::add(decl.len() as u64);
}

/// The text of a value without comments.
fn value_text(v: &[u8]) -> String {
    let mut out = Vec::with_capacity(v.len());
    let mut i = 0;
    while i < v.len() {
        if v[i] == b'/' && v.get(i + 1) == Some(&b'*') {
            i = match v[i + 2..].windows(2).position(|w| w == b"*/") {
                Some(p) => i + 2 + p + 2,
                None => v.len(),
            };
            out.push(b' ');
        } else {
            out.push(v[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// True when a `style` attribute hides its element: `display: none`, or `visibility: hidden`
/// or `collapse`, after the rules of [`style_sheet`] for one block.
pub fn inline_style_hides(style: &str) -> bool {
    let fx = declarations(style.as_bytes(), Caps::default().max_css_depth as usize);
    fx.hides()
}

/// Reads the selectors of a list one at a time and hands each to `f` as `Ok(compound)` or
/// `Err(())` when it is not read; `f` returns false to stop. Also sets `over` to the most
/// classes plus attribute tests one compound had when it was over `max_parts`. Nothing is
/// collected, so a list of millions of selectors costs no memory beyond what `f` keeps.
fn selectors(
    prelude: &[u8],
    max_depth: usize,
    max_parts: usize,
    over: &mut usize,
    f: &mut dyn FnMut(Result<Compound, ()>) -> bool,
) {
    let mut s = Scan::new(prelude, max_depth);
    loop {
        let start = s.pos;
        s.skip_to(b",");
        let one = selector(
            &prelude[start..s.pos.min(prelude.len())],
            max_depth,
            max_parts,
            over,
        );
        if !f(one) {
            return;
        }
        if s.peek(0) == Some(b',') {
            s.pos += 1;
        } else {
            return;
        }
    }
}

fn selector(
    text: &[u8],
    max_depth: usize,
    max_parts: usize,
    over: &mut usize,
) -> Result<Compound, ()> {
    let mut s = Scan::new(text, max_depth);
    s.skip_trivia();
    let mut c = Compound::default();
    let mut parts = 0;
    while let Some(ch) = s.peek(0) {
        match ch {
            b'*' => return Err(()),
            b'.' => {
                s.pos += 1;
                c.classes.push(s.ident().ok_or(())?);
            }
            b'#' => {
                s.pos += 1;
                let id = s.ident().ok_or(())?;
                if c.id.as_ref().is_some_and(|x| *x != id) {
                    // Two different ids on one element never match.
                    return Err(());
                }
                c.id = Some(id);
            }
            b'[' => {
                s.pos += 1;
                let start = s.pos;
                if s.skip_to(b"]").is_none() {
                    return Err(());
                }
                let inner = &text[start..s.pos];
                s.pos += 1;
                c.attrs.push(attribute(inner, max_depth)?);
            }
            ch if parts == 0 && (ch.is_ascii_alphabetic() || ch == b'\\' || ch >= 0x80) => {
                c.tag = Some(s.ident().ok_or(())?.to_ascii_lowercase());
            }
            ch if is_ws(ch) || (ch == b'/' && s.peek(1) == Some(b'*')) => {
                s.skip_trivia();
                if s.pos < text.len() {
                    // White space between compounds is a descendant combinator.
                    return Err(());
                }
                break;
            }
            _ => return Err(()),
        }
        parts += 1;
        if c.classes.len() + c.attrs.len() > max_parts {
            // Too many tests for one compound: not read, and the cut says so.
            *over = (*over).max(c.classes.len() + c.attrs.len());
            return Err(());
        }
    }
    let page_wide = matches!(c.tag.as_deref(), Some("html" | "body"));
    if parts == 0 || page_wide {
        return Err(());
    }
    Ok(c)
}

fn attribute(inner: &[u8], max_depth: usize) -> Result<AttrTest, ()> {
    let mut s = Scan::new(inner, max_depth);
    s.skip_trivia();
    let name = s.ident().ok_or(())?.to_ascii_lowercase();
    s.skip_trivia();
    let op = match s.peek(0) {
        None => {
            return Ok(AttrTest {
                name,
                op: Op::Exists,
                value: String::new(),
            });
        }
        Some(b'=') => {
            s.pos += 1;
            Op::Eq
        }
        Some(c @ (b'~' | b'|' | b'^' | b'$' | b'*')) if s.peek(1) == Some(b'=') => {
            s.pos += 2;
            match c {
                b'~' => Op::Word,
                b'|' => Op::Dash,
                b'^' => Op::Prefix,
                b'$' => Op::Suffix,
                _ => Op::Substr,
            }
        }
        Some(_) => return Err(()),
    };
    s.skip_trivia();
    let value = match s.peek(0) {
        Some(q @ (b'"' | b'\'')) => {
            let start = s.pos + 1;
            s.skip_string();
            let end = if s.pos > start && inner.get(s.pos - 1) == Some(&q) {
                s.pos - 1
            } else {
                // An unterminated string is not a value.
                return Err(());
            };
            if inner[start..end].contains(&b'\\') {
                return Err(());
            }
            String::from_utf8_lossy(&inner[start..end]).into_owned()
        }
        _ => s.ident().ok_or(())?,
    };
    s.skip_trivia();
    // A flag (`i`, `s`) changes the comparison: not read.
    if s.pos < inner.len() {
        return Err(());
    }
    if value.len() > MAX_IDENT_BYTES {
        return Err(());
    }
    // `~=` needs one word; `^=`, `$=` and `*=` with an empty value match nothing.
    let has_space = value.bytes().any(|c| c.is_ascii_whitespace());
    match op {
        Op::Word if value.is_empty() || has_space => return Err(()),
        Op::Prefix | Op::Suffix | Op::Substr if value.is_empty() => return Err(()),
        _ => {}
    }
    let value = if ci_values(&name) {
        value.to_ascii_lowercase()
    } else {
        value
    };
    Ok(AttrTest { name, op, value })
}

/// Reads the media query list of an `@media` or `@import`: true when the rules apply to every
/// screen (`all`, `screen`, none), false for `print`, a width or `prefers-*` condition or
/// anything not understood.
fn media_applies(prelude: &[u8]) -> bool {
    if prelude.len() > MAX_MEDIA_BYTES {
        return false;
    }
    let text = value_text(prelude).to_ascii_lowercase();
    text.split(',').any(|q| {
        let words: Vec<&str> = q.split_ascii_whitespace().collect();
        match words.as_slice() {
            [] => true,
            [w] | ["only", w] => matches!(*w, "all" | "screen"),
            _ => false,
        }
    })
}

/// At-rules a browser keeps as valid rules (besides `@charset`, `@import` and `@layer`
/// statements): one of them ends the imports. Prefixed names count as their rule.
fn known_at_rule(name: &str) -> bool {
    let name = name
        .strip_prefix("-webkit-")
        .or_else(|| name.strip_prefix("-moz-"))
        .unwrap_or(name);
    matches!(
        name,
        "media"
            | "supports"
            | "font-face"
            | "keyframes"
            | "namespace"
            | "page"
            | "layer"
            | "counter-style"
            | "property"
            | "font-feature-values"
            | "font-palette-values"
            | "container"
            | "scope"
            | "starting-style"
            | "view-transition"
            | "position-try"
            | "document"
    )
}

/// Whether an `@import` with what follows its target applies on a screen: an optional
/// `layer` or `layer(...)`, then an optional `supports(...)` (not applied when it starts with
/// `not`, as `@supports`), then a media list judged by [`media_applies`] (empty applies).
fn import_applies(rest: &[u8]) -> bool {
    let mut r = rest.trim_ascii();
    // The bytes after a group that opens at `r[open]`, to its closing parenthesis.
    let after_group = |r: &[u8], open: usize| -> Option<usize> {
        let mut depth = 0usize;
        for (i, &c) in r.iter().enumerate().skip(open) {
            work::add(1);
            match c {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
        }
        None
    };
    let starts = |r: &[u8], w: &[u8]| r.len() >= w.len() && r[..w.len()].eq_ignore_ascii_case(w);
    if starts(r, b"layer(") {
        let Some(end) = after_group(r, 5) else {
            return false;
        };
        r = r[end..].trim_ascii();
    } else if starts(r, b"layer")
        && r.get(5)
            .is_none_or(|c| c.is_ascii_whitespace() || *c == b';')
    {
        r = r[5..].trim_ascii();
    }
    if starts(r, b"supports(") {
        let Some(end) = after_group(r, 8) else {
            return false;
        };
        let cond = value_text(&r[9..end - 1]).trim_start().to_ascii_lowercase();
        if cond.starts_with("not") {
            return false;
        }
        r = r[end..].trim_ascii();
    }
    r.is_empty() || media_applies(r)
}

/// Counts the rules of a block that hide, reading its own level only (nested blocks are
/// stepped over). Used where the depth cap forbids reading further.
fn hiding_rules_flat(block: &[u8], max_depth: usize) -> u32 {
    let mut n = 0u32;
    let mut s = Scan::new(block, max_depth);
    loop {
        s.skip_trivia();
        match s.peek(0) {
            None => return n,
            Some(b'}') => s.pos += 1,
            Some(b'@') => {
                s.pos += 1;
                if s.skip_to(b";{}") == Some(b'{') {
                    s.pos += 1;
                    s.skip_to(b"}");
                    s.pos = (s.pos + 1).min(block.len());
                } else if s.peek(0) == Some(b';') {
                    s.pos += 1;
                }
            }
            Some(_) => {
                if s.skip_to(b"{") != Some(b'{') {
                    return n;
                }
                s.pos += 1;
                let from = s.pos;
                s.skip_to(b"}");
                let to = s.pos.min(block.len());
                s.pos = (s.pos + 1).min(block.len());
                if declarations(&block[from..to], max_depth).hides() {
                    n = n.saturating_add(1);
                }
            }
        }
    }
}

/// The scanner state of one sheet.
struct Sheet<'a> {
    s: Scan<'a>,
    caps: &'a Caps,
    out: StyleSheet,
    facts: CssFacts,
    stopped: bool,
    /// Above 0 while reading inside a skipped `@media` block: rules are only counted.
    skipping: u32,
    /// No rule but `@charset`, `@import` and `@layer` statements came yet: an `@import` is
    /// still taken (CSS Cascade: a browser ignores one after any other rule).
    imports_open: bool,
}

impl Sheet<'_> {
    fn depth(&self) -> usize {
        self.caps.max_css_depth as usize
    }

    fn rules(&mut self, level: usize) {
        loop {
            self.s.skip_trivia();
            if self.stopped {
                return;
            }
            match self.s.peek(0) {
                None => return,
                Some(b'}') => {
                    self.s.pos += 1;
                    if level > 0 {
                        return;
                    }
                    // CSS Syntax: a `}` with nothing open goes into the prelude of the rule
                    // that follows, which is then no selector (or at-rule), so a browser drops
                    // that rule. It is skipped unread, to the end of its block.
                    self.drop_rule();
                }
                Some(b'@') => self.at_rule(level),
                Some(_) => self.qualified_rule(level),
            }
        }
    }

    /// Skips a top-level rule whose prelude is spoilt: to its block and past it.
    fn drop_rule(&mut self) {
        if self.s.skip_to(b"{") == Some(b'{') {
            self.s.pos += 1;
            self.s.skip_to(b"}");
            if self.s.peek(0) == Some(b'}') {
                self.s.pos += 1;
            }
        }
    }

    fn qualified_rule(&mut self, level: usize) {
        self.imports_open = false;
        let start = self.s.pos;
        let stops: &[u8] = if level > 0 { b"{}" } else { b"{" };
        match self.s.skip_to(stops) {
            Some(b'{') => {}
            Some(_) | None => return,
        }
        let prelude_end = self.s.pos;
        self.s.pos += 1;
        let block_start = self.s.pos;
        self.s.skip_to(b"}");
        let block_end = self.s.pos.min(self.s.b.len());
        if self.s.peek(0) == Some(b'}') {
            self.s.pos += 1;
        }
        if self.skipping > 0 {
            // Inside a skipped `@media`: only counted, never applied or counted as a rule.
            if declarations(&self.s.b[block_start..block_end], self.depth()).hides() {
                self.facts.conditional_skipped = self.facts.conditional_skipped.saturating_add(1);
            }
            return;
        }
        if self.facts.rules as usize >= self.caps.max_css_rules {
            record_at(
                &mut self.facts.cut,
                "css_rules",
                u64::from(self.facts.rules) + 1,
                self.caps.max_css_rules as u64,
                Some(start as u64),
                (self.s.b.len() - start) as u64,
                0,
                0,
            );
            self.stopped = true;
            return;
        }
        self.facts.rules += 1;
        let fx = declarations(&self.s.b[block_start..block_end], self.depth());
        if fx.positioned() {
            self.facts.positioned += 1;
        }
        if !fx.hides() {
            return;
        }
        let mut unmatched = false;
        let b = self.s.b;
        let (depth, parts, max_rules, max_bucket) = (
            self.depth(),
            self.caps.max_css_parts,
            self.caps.max_css_rules,
            self.caps.max_css_bucket,
        );
        let mut over = 0;
        selectors(
            &b[start..prelude_end],
            depth,
            parts,
            &mut over,
            &mut |sel| {
                match sel {
                    Ok(c) => {
                        if self.out.len() >= max_rules {
                            record_at(
                                &mut self.facts.cut,
                                "css_rules",
                                self.out.len() as u64 + 1,
                                max_rules as u64,
                                Some(start as u64),
                                (b.len() - start) as u64,
                                0,
                                0,
                            );
                            self.stopped = true;
                            return false;
                        }
                        match self.out.add(c, max_bucket, max_rules) {
                            Ok(()) => {}
                            Err(why) => {
                                // The bucket of its rarest key is full: not applied, and counted.
                                unmatched = true;
                                if let Some(size) = why {
                                    record_at(
                                        &mut self.facts.cut,
                                        "css_bucket",
                                        size as u64 + 1,
                                        max_bucket as u64,
                                        Some(start as u64),
                                        0,
                                        1,
                                        0,
                                    );
                                }
                            }
                        }
                    }
                    Err(()) => unmatched = true,
                }
                true
            },
        );
        if over > 0 {
            record_at(
                &mut self.facts.cut,
                "css_parts",
                over as u64,
                parts as u64,
                Some(start as u64),
                0,
                0,
                0,
            );
        }
        if self.stopped {
            return;
        }
        if unmatched {
            self.facts.unmatched_hiding += 1;
        }
    }

    fn at_rule(&mut self, level: usize) {
        self.s.pos += 1;
        let name = self.s.ident().unwrap_or_default().to_ascii_lowercase();
        let start = self.s.pos;
        let stop = self.s.skip_to(b";{}");
        let prelude = &self.s.b[start..self.s.pos.min(self.s.b.len())];
        let statement = matches!(name.as_str(), "charset" | "import")
            || (name == "layer" && stop != Some(b'{'));
        // An import is taken at the top level only, before any other rule.
        let import_here = name == "import" && level == 0 && self.imports_open && self.skipping == 0;
        // An at-rule a browser does not know is dropped as invalid and does not end the imports
        // (CSS Cascade 5: an import after any other valid rule is ignored).
        if !statement && known_at_rule(&name) {
            self.imports_open = false;
        }
        match stop {
            Some(b'{') => {
                self.s.pos += 1;
                let conditional =
                    matches!(name.as_str(), "media" | "supports" | "container" | "scope");
                let read = match name.as_str() {
                    "media" => media_applies(prelude),
                    "supports" => !value_text(prelude)
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("not"),
                    "layer" => true,
                    _ => false,
                };
                if level >= self.depth() {
                    // Too deep: the block is cut. Its hiding rules at its own level are
                    // counted as skipped.
                    if read {
                        self.depth_hit();
                    }
                    let from = self.s.pos;
                    self.s.skip_to(b"}");
                    let to = self.s.pos.min(self.s.b.len());
                    if self.s.peek(0) == Some(b'}') {
                        self.s.pos += 1;
                    }
                    if read || conditional {
                        let n = hiding_rules_flat(&self.s.b[from..to], self.depth());
                        self.facts.conditional_skipped =
                            self.facts.conditional_skipped.saturating_add(n);
                    }
                } else if read {
                    self.rules(level + 1);
                } else if conditional {
                    // Read the rules of a skipped conditional block only to count the
                    // hiding ones.
                    self.skipping += 1;
                    self.rules(level + 1);
                    self.skipping -= 1;
                } else {
                    self.s.skip_to(b"}");
                    if self.s.peek(0) == Some(b'}') {
                        self.s.pos += 1;
                    }
                }
            }
            Some(b';') => {
                self.s.pos += 1;
                if import_here {
                    self.import(prelude);
                }
            }
            // `}` closes the enclosing block; it is handled by the caller's loop.
            Some(_) | None => {
                if import_here && stop.is_none() {
                    self.import(prelude);
                }
            }
        }
    }

    fn depth_hit(&mut self) {
        let max = self.depth() as u64;
        let at = self.s.pos as u64;
        record_at(
            &mut self.facts.cut,
            "css_depth",
            max + 1,
            max,
            Some(at),
            0,
            0,
            0,
        );
    }

    /// `@import url(x) media;` or `@import "x" media;`.
    fn import(&mut self, prelude: &[u8]) {
        let text = prelude.trim_ascii();
        let (target, rest): (&[u8], &[u8]) =
            if text.len() >= 4 && text[..4].eq_ignore_ascii_case(b"url(") {
                let inner = &text[4..];
                let end = inner.iter().position(|&c| c == b')').unwrap_or(inner.len());
                let t = inner[..end].trim_ascii();
                let t = match t.first() {
                    Some(&q @ (b'"' | b'\'')) if t.len() >= 2 && t.last() == Some(&q) => {
                        &t[1..t.len() - 1]
                    }
                    _ => t,
                };
                (t, inner.get(end + 1..).unwrap_or(&[]))
            } else if let Some(&q @ (b'"' | b'\'')) = text.first() {
                let inner = &text[1..];
                let end = inner.iter().position(|&c| c == q).unwrap_or(inner.len());
                (&inner[..end], inner.get(end + 1..).unwrap_or(&[]))
            } else {
                return;
            };
        if target.is_empty() || target.len() > MAX_IMPORT_BYTES {
            return;
        }
        // What follows names a layer, a `supports()` condition and a media list, in that
        // order. The condition and the list are judged as `@supports` and `@media` are: an
        // import that applies only on some screens or in print is not followed (counted).
        if !import_applies(rest) {
            self.facts.conditional_imports = self.facts.conditional_imports.saturating_add(1);
            return;
        }
        if self.facts.imports.len() >= MAX_IMPORTS {
            record_at(
                &mut self.facts.cut,
                "css_imports",
                self.facts.imports.len() as u64 + 1,
                MAX_IMPORTS as u64,
                Some(self.s.pos as u64),
                0,
                1,
                0,
            );
            return;
        }
        self.facts
            .imports
            .push(String::from_utf8_lossy(target).into_owned());
    }
}

/// The text that closes what one sheet leaves open at its end (an escape, a comment, a string,
/// a bare `url(`, brackets), so that a sheet joined after it is read as its own: in a browser
/// each `style` element is a sheet of its own. `None` when the sheet has a `}` with nothing
/// open (a stray one, which would close a block the sheet is put in, such as an `@media`
/// wrapper) or ends with brackets nested past `caps.max_css_depth` (which no closer can
/// name). A rule the end cuts before its block is closed too, with `;` after an at-rule's
/// prelude and `{}` after a selector: a rule a browser drops, as it drops a rule without a
/// block at the end of a sheet, so it cannot take the next sheet's first rule. The tokens are those of [`style_sheet`]'s scanner, so the two agree on every `}`.
/// Linear in the text.
pub fn sheet_end(css: &str, caps: &Caps) -> Option<String> {
    let b = css.as_bytes();
    let mut s = Scan::new(b, caps.max_css_depth as usize);
    // The top-level rules, read as the sheet scanner reads them: an at-rule's prelude ends at
    // `;` or its block, a qualified rule's at its block, and a block at its `}`. What the end
    // of the text cuts is closed: the open brackets, then the rule start itself.
    let (open, rule_end) = loop {
        s.skip_trivia();
        let Some(first) = s.peek(0) else {
            break (Open::default(), "");
        };
        let at = first == b'@';
        let mut open = Open::default();
        let stops: &[u8] = if at { b";{}" } else { b"{}" };
        match s.skip_to_open(stops, &mut open) {
            None => break (open, if at { ";" } else { "{}" }),
            Some(b'}') => return None,
            Some(b';') => s.pos += 1,
            Some(_) => {
                s.pos += 1;
                let mut block = Open::default();
                if s.skip_to_open(b"}", &mut block).is_none() {
                    break (block, "}");
                }
                s.pos += 1;
            }
        }
    };
    if open.over > 0 {
        return None;
    }
    let mut end = String::new();
    // A backslash at the very end escapes nothing yet; it would take the first closer.
    let backslashes = b.iter().rev().take_while(|&&c| c == b'\\').count();
    if backslashes % 2 == 1 {
        end.push(' ');
    }
    if let Some(t) = s.tail {
        end.push_str(t);
    }
    end.extend(open.stack.iter().rev().map(|&c| char::from(c)));
    end.push_str(rule_end);
    Some(end)
}

/// The text of a style sheet file (a part a `link` or an `@import` resolves to), decoded as
/// CSS Syntax Level 3 says: a byte order mark, else `charset` (the transport's label), else
/// an `@charset "label";` rule at the very start, else `page` (the encoding of the page that
/// refers to it), else UTF-8. A label naming UTF-16 in the
/// `@charset` rule means UTF-8 (the rule is ASCII, so the bytes cannot be UTF-16). Bad
/// sequences become U+FFFD. Linear in the bytes.
pub fn decode_css(bytes: &[u8], charset: Option<&str>, page: Option<&str>) -> String {
    work::add(bytes.len() as u64 / 64 + 1);
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc
            .decode_without_bom_handling(&bytes[bom..])
            .0
            .into_owned();
    }
    let label = charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.trim().as_bytes()))
        .or_else(|| {
            let rest = bytes.strip_prefix(b"@charset \"")?;
            // The rule is short: a label of at most 64 bytes (no real label is longer).
            let end = rest.iter().take(64).position(|&c| c == b'"')?;
            if rest.get(end + 1) != Some(&b';') {
                return None;
            }
            let enc = encoding_rs::Encoding::for_label(&rest[..end])?;
            Some(
                if enc == encoding_rs::UTF_16BE || enc == encoding_rs::UTF_16LE {
                    encoding_rs::UTF_8
                } else {
                    enc
                },
            )
        })
        // The referring page's encoding, as CSS Syntax 3 says when nothing else names one.
        .or_else(|| page.and_then(|p| encoding_rs::Encoding::for_label(p.trim().as_bytes())))
        .unwrap_or(encoding_rs::UTF_8);
    label.decode_without_bom_handling(bytes).0.into_owned()
}

/// Scans a style sheet for hiding rules. Over `caps.max_css_bytes` only the first bytes are
/// read (`css_bytes`); after `caps.max_css_rules` rules the scan stops (`css_rules`); blocks
/// nested deeper than `caps.max_css_depth` are skipped (`css_depth`). The scan never panics and
/// its work is linear in the bytes read.
pub fn style_sheet(css: &str, caps: &Caps) -> (StyleSheet, CssFacts) {
    let mut end = css.len().min(caps.max_css_bytes);
    while !css.is_char_boundary(end) {
        end -= 1;
    }
    let mut sheet = Sheet {
        s: Scan::new(&css.as_bytes()[..end], caps.max_css_depth as usize),
        caps,
        out: StyleSheet::with_limits(caps),
        facts: CssFacts::default(),
        stopped: false,
        skipping: 0,
        imports_open: true,
    };
    if end < css.len() {
        record_at(
            &mut sheet.facts.cut,
            "css_bytes",
            css.len() as u64,
            caps.max_css_bytes as u64,
            Some(end as u64),
            (css.len() - end) as u64,
            0,
            0,
        );
    }
    sheet.rules(0);
    if sheet.s.deepest > caps.max_css_depth as usize {
        record_at(
            &mut sheet.facts.cut,
            "css_depth",
            sheet.s.deepest as u64,
            u64::from(caps.max_css_depth),
            sheet.s.deepest_at.map(|a| a as u64),
            0,
            0,
            0,
        );
    }
    (sheet.out, sheet.facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shapes of the escape bug: one escape of a character that is not a hex digit, many times.
    type Make = Box<dyn Fn(usize) -> String>;

    fn shapes() -> Vec<(&'static str, Make)> {
        vec![
            (
                "selector",
                Box::new(|n| format!(".a{}{{display:none}}", "\\z".repeat(n / 2))),
            ),
            (
                "declaration name",
                Box::new(|n| format!("a{{{}:none}}", "\\z".repeat(n / 2))),
            ),
            (
                "attribute",
                Box::new(|n| format!("[a{}]{{display:none}}", "\\z".repeat(n / 2))),
            ),
            (
                "two-byte",
                Box::new(|n| format!(".a{}{{display:none}}", "\\\u{e9}".repeat(n / 3))),
            ),
            (
                "three-byte",
                Box::new(|n| format!(".a{}{{display:none}}", "\\\u{65e5}".repeat(n / 4))),
            ),
            (
                "four-byte",
                Box::new(|n| format!(".a{}{{display:none}}", "\\\u{1f600}".repeat(n / 5))),
            ),
        ]
    }

    fn largest() -> usize {
        LARGEST_DECODE.with(std::cell::Cell::get)
    }

    #[test]
    fn escapes_are_decoded_from_their_own_bytes_and_counted() {
        for (name, make) in shapes() {
            let (small, big) = (make(128 << 10), make(512 << 10));
            LARGEST_DECODE.with(|l| l.set(0));
            let steps = |css: &str| {
                let before = crate::work_steps();
                let _ = style_sheet(css, &Caps::default());
                before.zip(crate::work_steps()).map(|(a, b)| b - a)
            };
            let (ws, wb) = (steps(&small), steps(&big));
            // The decoder is never handed more than one character.
            #[cfg(debug_assertions)]
            assert!(
                largest() <= 4,
                "{name}: a decode looked at {} bytes",
                largest()
            );
            if let (Some(ws), Some(wb)) = (ws, wb) {
                assert!(
                    wb < 8 * big.len() as u64,
                    "{name}: {wb} steps for {} bytes",
                    big.len()
                );
                assert!(wb <= 5 * ws.max(1), "{name}: {ws} then {wb}");
            }
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_decoder_charges_the_bytes_it_looks_at() {
        let before = crate::work_steps().unwrap();
        assert_eq!(decode_char("\u{65e5}".as_bytes()), Some('\u{65e5}'));
        assert_eq!(crate::work_steps().unwrap() - before, 3);
        let before = crate::work_steps().unwrap();
        assert_eq!(decode_char(b"z"), Some('z'));
        assert_eq!(decode_char(&[0xE6, 0x97]), None);
        assert_eq!(crate::work_steps().unwrap() - before, 3);
        // Work grows with the escapes of a sheet.
        let work = |n: usize| {
            let before = crate::work_steps().unwrap();
            let _ = style_sheet(
                &format!(".a{}{{display:none}}", "\\z".repeat(n)),
                &Caps::default(),
            );
            crate::work_steps().unwrap() - before
        };
        assert!(work(2000) > work(1000) + 1000);
    }
}
