// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The output names of the units and levels of one folder level.
//!
//! Crystalline gives every file one permalink, the slug of its path. Two siblings whose leaves
//! share a slug, or a leaf whose slug is one Rezzer writes itself (`_overview.md`, the not-read
//! list), would share a permalink. So the names of one level are planned together: the result
//! depends only on the set of siblings, never on the order they were found in.

use std::collections::BTreeMap;
use std::ffi::OsString;

use rezzer_pipeline::{has_bundle_suffix, main_name, with_name_hash, with_name_hash_bytes};

/// Slugs a level writes itself: `_overview.md` and `_not-read.md` (and `not-read-<digits>`
/// for its continuation files). A sibling with one of these slugs always gets the name hash.
pub const RESERVED_IN_LEVEL: &[&str] = &["overview", "not-read"];

/// Slugs the mail design uses at the output root. A run folder with one of these slugs always
/// gets the name hash, so it never lands on `<output>/mail/` or `<output>/attachment/`.
pub const RESERVED_AT_OUTPUT_ROOT: &[&str] = &["mail", "attachment"];

/// How many extra rounds of re-hashing a leaf collision gets before the planner gives up.
/// Each round is an 8-hex hash over the bytes plus one more `\0`; a second round is already a
/// 1 in 2^32 event, so the bound is never reached in practice.
const MAX_REHASH_ROUNDS: usize = 8;

/// What a sibling is: a file that becomes a unit, or a folder (or archive) that becomes a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiblingKind {
    /// A file: its leaf follows [`main_name`].
    Unit,
    /// A folder or archive: its leaf follows [`level_name`].
    Level,
}

/// One entry of a level, by its name in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sibling {
    /// The name as the source has it, raw bytes included.
    pub name: OsString,
    /// Unit or level.
    pub kind: SiblingKind,
}

/// The permalink slug of one path segment.
///
/// A copy of Crystalline 0.35 `address::slugify` for one segment: lowercase, each run of
/// characters outside `[a-z0-9-]` becomes one `-`, leading and trailing `-` are trimmed.
/// Keep in step with Crystalline's slugify; the test pins its examples.
pub fn crystalline_slug(leaf: &str) -> String {
    let mut slug = String::with_capacity(leaf.len());
    let mut pending_dash = false;
    for c in leaf.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.push(c);
        } else {
            // A real `-` and any other character both end a run; one `-` joins them.
            pending_dash = true;
        }
    }
    slug
}

/// The output leaf of a level (a source folder or an archive): [`main_name`], plus the name
/// hash when the name ends in `.md`, `.json`, `.assets` or `.parts` (any case), so a folder
/// never lands on the files of a unit.
pub fn level_name(source_name: &str) -> String {
    let leaf = main_name(source_name);
    let last = source_name.rsplit(['/', '\\']).next().unwrap_or_default();
    // `main_name` may have hashed this name already: one hash is enough.
    if has_bundle_suffix(last) && !leaf.ends_with(&with_name_hash("", last)) {
        with_name_hash(&leaf, last)
    } else {
        leaf
    }
}

/// Whether `leaf` ends in `-` and 8 hex digits.
fn ends_in_hash(leaf: &str) -> bool {
    let bytes = leaf.as_bytes();
    bytes.len() >= 9
        && bytes[bytes.len() - 9] == b'-'
        && bytes[bytes.len() - 8..].iter().all(u8::is_ascii_hexdigit)
}

/// Whether `slug` is one of `reserved`, or `not-read-<digits>` when `not-read` is reserved.
fn is_reserved(slug: &str, reserved: &[&str]) -> bool {
    reserved.contains(&slug)
        || (reserved.contains(&"not-read")
            && slug
                .strip_prefix("not-read-")
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
}

/// One sibling while planning.
struct Plan {
    /// The leaf before any hash this planner adds.
    base: String,
    /// The raw bytes of the original name.
    raw: Vec<u8>,
    /// The original name when it is UTF-8.
    text: Option<String>,
    /// The leaf as planned so far.
    leaf: String,
    /// Whether this planner (or the non-UTF-8 rule) hashed the leaf.
    hashed: bool,
}

impl Plan {
    /// The leaf with the hash of the name, plus `extra` `\0` bytes for a re-hash.
    fn hashed_leaf(&self, extra: usize) -> String {
        match &self.text {
            Some(text) => {
                let mut original = text.clone();
                original.extend(std::iter::repeat_n('\0', extra));
                with_name_hash(&self.base, &original)
            }
            None => {
                let mut original = self.raw.clone();
                original.extend(std::iter::repeat_n(0u8, extra));
                with_name_hash_bytes(&self.base, &original)
            }
        }
    }
}

/// The output leaf of each sibling, in input order.
///
/// Unit leaves come from [`main_name`], level leaves from [`level_name`]. Siblings are grouped
/// by [`crystalline_slug`] of the leaf: every member of a group of two or more gets the name hash,
/// as does a leaf whose slug is in `reserved` (see [`RESERVED_IN_LEVEL`] and
/// [`RESERVED_AT_OUTPUT_ROOT`]) or is empty and not hashed yet. A name that is not UTF-8 is read
/// lossily and always gets a hash of its raw bytes. If hashed leaves still share a slug, the one
/// that sorts first by the raw bytes of its original name keeps its leaf and the others get a
/// second hash over the bytes plus `\0`.
pub fn plan_names(siblings: &[Sibling], reserved: &[&str]) -> Vec<String> {
    let mut plans: Vec<Plan> = siblings
        .iter()
        .map(|s| {
            let raw = s.name.as_encoded_bytes().to_vec();
            let text = s.name.to_str().map(str::to_owned);
            let lossy = s.name.to_string_lossy();
            let base = match s.kind {
                SiblingKind::Unit => main_name(&lossy),
                SiblingKind::Level => level_name(&lossy),
            };
            let mut plan = Plan {
                leaf: base.clone(),
                base,
                raw,
                text,
                hashed: false,
            };
            if plan.text.is_none() {
                plan.leaf = plan.hashed_leaf(0);
                plan.hashed = true;
            }
            plan
        })
        .collect();

    // Group by the slug of the leaf as it stands before the planner hashes anything more.
    let mut groups: BTreeMap<String, usize> = BTreeMap::new();
    for plan in &plans {
        *groups.entry(crystalline_slug(&plan.leaf)).or_default() += 1;
    }
    for plan in &mut plans {
        let slug = crystalline_slug(&plan.leaf);
        let shared = groups[&slug] >= 2;
        // The empty-slug rule is a guard: `main_name` hashes every name with no ASCII letter or
        // digit, so its leaf has a slug already.
        let empty = slug.is_empty() && !ends_in_hash(&plan.leaf);
        if !plan.hashed && (shared || empty || is_reserved(&slug, reserved)) {
            plan.leaf = plan.hashed_leaf(0);
            plan.hashed = true;
        } else if plan.hashed && is_reserved(&crystalline_slug(&plan.leaf), reserved) {
            // Cannot hold: a hashed leaf ends in 8 hex digits. Kept as a guard.
            plan.leaf = plan.hashed_leaf(1);
        }
    }

    // A hash collision, or a hashed leaf equal to an untouched one: settle by raw bytes.
    for round in 1..=MAX_REHASH_ROUNDS {
        let mut by_slug: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, plan) in plans.iter().enumerate() {
            by_slug
                .entry(crystalline_slug(&plan.leaf))
                .or_default()
                .push(i);
        }
        let mut changed = false;
        for members in by_slug.values().filter(|m| m.len() >= 2) {
            // An untouched leaf keeps its name; else the first by raw bytes does.
            let mut order = members.clone();
            order.sort_by(|&a, &b| {
                (plans[a].hashed, &plans[a].raw, a).cmp(&(plans[b].hashed, &plans[b].raw, b))
            });
            for &i in &order[1..] {
                if plans[i].hashed {
                    plans[i].leaf = plans[i].hashed_leaf(round);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    plans.into_iter().map(|p| p.leaf).collect()
}
