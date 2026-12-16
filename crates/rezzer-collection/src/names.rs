// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The output names of the units and levels of one folder level.
//!
//! Crystalline gives every file one permalink, the slug of its path. Two siblings whose leaves
//! share a slug, or a leaf whose slug is one Rezzer writes itself (`_overview.md`, the not-read
//! list), would share a permalink. So the names of one level are planned together: the result
//! depends only on the set of siblings, never on the order they were found in.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;

use rezzer_pipeline::{
    ATTACHMENT_DIR, MAIL_DIR, folder_stem, has_bundle_suffix, main_name, parts_folder,
    with_name_hash, with_name_hash_bytes,
};
use unicode_normalization::UnicodeNormalization;

/// Slugs a level writes itself: `_overview.md` and `_not-read.md` (and `not-read-<digits>`
/// for its continuation files), and the run root's folder of thread overviews `_threads/`. A
/// sibling with one of these slugs always gets the name hash.
pub const RESERVED_IN_LEVEL: &[&str] = &["overview", "not-read", "threads"];

/// Slugs that are not free at the output root. A run folder with one of these slugs always gets
/// the name hash. `mail` and `attachment` belong to the mail design (`<output>/mail/`,
/// `<output>/attachment/`). `assets` is Crystalline's attachment folder (every file under a
/// root folder `assets` is an attachment, never an engram) and `reflections` is its reflection
/// folder (skipped on import when the domain has reflections on).
pub const RESERVED_AT_OUTPUT_ROOT: &[&str] = &[MAIL_DIR, ATTACHMENT_DIR, "assets", "reflections"];

/// How many extra rounds of re-hashing a leaf collision gets before the planner gives up.
/// Each round is an 8-hex hash over the bytes plus one more `\0`; a second round is already a
/// 1 in 2^32 event, so the bound is never reached in practice.
const MAX_REHASH_ROUNDS: usize = 8;

/// The longest leaf, in bytes: the bound [`main_name`] keeps, so the bound the splitter counts
/// with holds for a planned name too.
const LEAF_MAX: usize = rezzer_render::MAIN_NAME_MAX;

/// `-` and 8 hex.
const HASH_LEN: usize = 9;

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
/// Modelled on Crystalline 0.34.1 `address::slugify` for one segment: lowercase, each run of
/// characters outside `[a-z0-9]` becomes one `-`, leading and trailing `-` are trimmed. It is
/// coarser on purpose: Crystalline keeps a literal `-` (so `a--b` stays `a--b`), this folds it
/// into the run (`a-b`). That only ever groups more names, so it never misses a pair that
/// Crystalline would merge. Keep in step with Crystalline's slugify; the test pins its examples.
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
            pending_dash = true;
        }
    }
    slug
}

/// `leaf` cut to at most `max` bytes on a char boundary.
fn cut(leaf: &str, max: usize) -> &str {
    let mut end = leaf.len().min(max);
    while !leaf.is_char_boundary(end) {
        end -= 1;
    }
    &leaf[..end]
}

/// The last path component of `name`.
fn last_component(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// The output leaf of a level (a source folder or an archive): [`main_name`], plus the name
/// hash when the name ends in `.md`, `.json`, `.assets` or `.parts` (any case), so a folder
/// never lands on the files of a unit. The leaf holds one hash and at most `MAIN_NAME_MAX`
/// bytes.
pub fn level_name(source_name: &str) -> String {
    let leaf = main_name(source_name);
    let last = last_component(source_name);
    // `main_name` may have hashed this name already: one hash is enough.
    if has_bundle_suffix(last) && !leaf.ends_with(&with_name_hash("", last)) {
        with_name_hash(cut(&leaf, LEAF_MAX - HASH_LEN), last)
    } else {
        leaf
    }
}

/// `leaf` without the hash [`main_name`] or [`level_name`] added for `lossy_name`, and whether
/// it had one.
fn without_name_hash<'a>(leaf: &'a str, lossy_name: &str) -> (&'a str, bool) {
    let hash = with_name_hash("", last_component(lossy_name));
    match leaf.strip_suffix(hash.as_str()) {
        Some(base) => (base, true),
        None => (leaf, false),
    }
}

/// The slugs of `leaf` as NFC and as NFD. Crystalline does not normalise, so the permalink of a
/// file depends on how its file system stores the name; both forms are keys.
pub(crate) fn keys(leaf: &str) -> Vec<String> {
    let nfc: String = leaf.nfc().collect();
    let nfd: String = leaf.nfd().collect();
    let mut keys = vec![crystalline_slug(&nfc)];
    let other = crystalline_slug(&nfd);
    if other != keys[0] {
        keys.push(other);
    }
    keys
}

/// Whether `slug` is one of `reserved`, or `not-read-<digits>` when `not-read` is reserved.
fn is_reserved(slug: &str, reserved: &[&str]) -> bool {
    reserved.contains(&slug)
        || (reserved.contains(&"not-read")
            && slug
                .strip_prefix("not-read-")
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
}

/// The planner could not give every sibling a name of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    /// After every re-hash round, these names still shared a permalink.
    Unsettled(Vec<OsString>),
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameError::Unsettled(names) => {
                write!(
                    f,
                    "no unique output name found for {} name(s):",
                    names.len()
                )?;
                for name in names.iter().take(5) {
                    write!(f, " {}", name.to_string_lossy())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for NameError {}

/// One sibling while planning.
struct Plan {
    kind: SiblingKind,
    /// The leaf before any hash, cut to leave room for one.
    base: String,
    /// The raw bytes of the original name.
    raw: Vec<u8>,
    /// The original name when it is UTF-8.
    text: Option<String>,
    /// The leaf as planned so far.
    leaf: String,
    /// Whether the leaf holds the name hash.
    hashed: bool,
}

impl Plan {
    /// The base with the hash of the name, plus `extra` `\0` bytes for a re-hash. The hash
    /// replaces any hash `main_name` added.
    fn hashed_leaf(&self, extra: usize) -> String {
        let base = cut(&self.base, LEAF_MAX - HASH_LEN);
        match &self.text {
            Some(text) => {
                let mut original = text.clone();
                original.extend(std::iter::repeat_n('\0', extra));
                with_name_hash(base, &original)
            }
            None => {
                let mut original = self.raw.clone();
                original.extend(std::iter::repeat_n(0u8, extra));
                with_name_hash_bytes(base, &original)
            }
        }
    }

    /// The slugs of the files and folders a unit puts next to its main file: its parts folder.
    fn parts_keys(&self) -> Vec<String> {
        match self.kind {
            SiblingKind::Unit => keys(&parts_folder(&folder_stem(&self.leaf))),
            SiblingKind::Level => Vec::new(),
        }
    }
}

/// Groups of plans that share a permalink, and plans on a reserved slug.
struct Findings {
    /// Each group holds two or more members; a unit and a level of one parts-folder slug too.
    groups: Vec<Vec<usize>>,
    /// Plans with a reserved or an empty slug.
    reserved: BTreeSet<usize>,
}

fn findings(plans: &[Plan], reserved: &[&str]) -> Findings {
    let mut owners: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut level_owners: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut parts_owners: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut flagged = BTreeSet::new();
    for (i, plan) in plans.iter().enumerate() {
        for key in keys(&plan.leaf) {
            debug_assert!(
                !key.is_empty(),
                "main_name leaves have a slug: {}",
                plan.leaf
            );
            if key.is_empty() || is_reserved(&key, reserved) {
                flagged.insert(i);
            }
            if plan.kind == SiblingKind::Level {
                level_owners.entry(key.clone()).or_default().push(i);
            }
            owners.entry(key).or_default().push(i);
        }
        for key in plan.parts_keys() {
            parts_owners.entry(key).or_default().push(i);
        }
    }
    let mut groups: Vec<Vec<usize>> = owners.into_values().filter(|m| m.len() >= 2).collect();
    // A unit's parts folder `<stem>.parts/` holds files whose permalinks start with its slug;
    // a level of the same slug would hold files with the same permalinks.
    for (key, units) in &parts_owners {
        if let Some(levels) = level_owners.get(key) {
            let mut group = units.clone();
            group.extend(levels);
            groups.push(group);
        }
    }
    Findings {
        groups,
        reserved: flagged,
    }
}

/// The output leaf of each sibling, in input order.
///
/// Unit leaves come from [`main_name`], level leaves from [`level_name`]. Siblings are grouped
/// by [`crystalline_slug`] of the leaf, both as NFC and as NFD: every member of a group of two or
/// more gets the name hash, as does a leaf whose slug is in `reserved` (see [`RESERVED_IN_LEVEL`]
/// and [`RESERVED_AT_OUTPUT_ROOT`]) or is empty. A level whose slug is the slug of a unit's
/// parts folder `<stem>.parts` is hashed with that unit. A unit and a level of the same slug are
/// hashed too, although Crystalline would keep `x` and `x/...` apart: that costs a hash, never a
/// wrong permalink. A name that is not UTF-8 is read lossily and always gets a hash of its raw
/// bytes. The hash replaces the one `main_name` added, so a leaf holds one hash and at most
/// `MAIN_NAME_MAX` bytes. If hashed leaves still share a slug, the one that sorts first by the
/// raw bytes of its original name keeps its leaf and the others get a second hash over the bytes
/// plus `\0`, and so on; if that does not settle in a few rounds the result is an error.
pub fn plan_names(siblings: &[Sibling], reserved: &[&str]) -> Result<Vec<String>, NameError> {
    plan_names_with(siblings, reserved, MAX_REHASH_ROUNDS)
}

fn plan_names_with(
    siblings: &[Sibling],
    reserved: &[&str],
    max_rounds: usize,
) -> Result<Vec<String>, NameError> {
    let mut plans: Vec<Plan> = siblings
        .iter()
        .map(|s| {
            let raw = s.name.as_encoded_bytes().to_vec();
            let text = s.name.to_str().map(str::to_owned);
            let lossy = s.name.to_string_lossy();
            let leaf = match s.kind {
                SiblingKind::Unit => main_name(&lossy),
                SiblingKind::Level => level_name(&lossy),
            };
            let (base, had_hash) = without_name_hash(&leaf, &lossy);
            let mut plan = Plan {
                kind: s.kind,
                base: base.to_owned(),
                raw,
                text,
                leaf: leaf.clone(),
                hashed: had_hash,
            };
            if !had_hash {
                plan.base = leaf;
            }
            if plan.text.is_none() || plan.hashed {
                plan.leaf = plan.hashed_leaf(0);
                plan.hashed = true;
            }
            plan
        })
        .collect();

    let first = findings(&plans, reserved);
    let mut to_hash: BTreeSet<usize> = first.reserved;
    to_hash.extend(first.groups.into_iter().flatten());
    for i in to_hash {
        if !plans[i].hashed {
            plans[i].leaf = plans[i].hashed_leaf(0);
            plans[i].hashed = true;
        }
    }

    // A hash collision, or a hashed leaf that lands on a reserved slug or on an untouched leaf:
    // an untouched leaf keeps its name, else the first by raw bytes does, the others re-hash.
    let mut round = 0;
    loop {
        let found = findings(&plans, reserved);
        let mut bad: BTreeSet<usize> = found.reserved;
        for members in &found.groups {
            let mut order = members.clone();
            order.sort_by(|&a, &b| {
                (plans[a].hashed, &plans[a].raw, a).cmp(&(plans[b].hashed, &plans[b].raw, b))
            });
            bad.extend(&order[1..]);
        }
        if bad.is_empty() {
            break;
        }
        if round == max_rounds || bad.iter().all(|&i| !plans[i].hashed) {
            return Err(NameError::Unsettled(
                bad.into_iter().map(|i| siblings[i].name.clone()).collect(),
            ));
        }
        round += 1;
        for i in bad {
            if plans[i].hashed {
                plans[i].leaf = plans[i].hashed_leaf(round);
            }
        }
    }
    Ok(plans.into_iter().map(|p| p.leaf).collect())
}

/// The run folder leaf for `leaf` (planned by [`plan_names`] from the source name `name`) next
/// to the entries already in the output root, `existing`.
///
/// Two run folders must never share a Crystalline permalink, and on a file system that folds
/// case or Unicode forms they would even share a folder. So an entry whose NFC form differs
/// from the leaf's but that shares a slug key with it (see [`keys`]: case, NFC and NFD, and
/// punctuation) is a clash, and the leaf gets the name hash, then re-hashes with `\0` like
/// [`plan_names`]. An entry with the leaf's own NFC form is this run's folder (or another
/// source's, which the run file tells). Dot entries are left out: Crystalline skips them.
/// The result depends on the set of existing names, never on their order.
pub(crate) fn settle_run_leaf(
    leaf: String,
    name: &std::ffi::OsStr,
    existing: &[OsString],
) -> Result<String, NameError> {
    let others: Vec<(String, Vec<String>)> = existing
        .iter()
        .filter(|e| e.as_encoded_bytes().first() != Some(&b'.'))
        .map(|e| {
            let nfc: String = e.to_string_lossy().nfc().collect();
            let k = keys(&nfc);
            (nfc, k)
        })
        .collect();
    let clashes = |candidate: &str| {
        let nfc: String = candidate.nfc().collect();
        let mine = keys(&nfc);
        others
            .iter()
            .any(|(other, k)| *other != nfc && k.iter().any(|key| mine.contains(key)))
    };
    if !clashes(&leaf) {
        return Ok(leaf);
    }
    let plan = Plan {
        kind: SiblingKind::Level,
        base: without_name_hash(&leaf, &name.to_string_lossy())
            .0
            .to_string(),
        raw: name.as_encoded_bytes().to_vec(),
        text: name.to_str().map(str::to_owned),
        leaf: leaf.clone(),
        hashed: true,
    };
    for round in 0..=MAX_REHASH_ROUNDS {
        let candidate = plan.hashed_leaf(round);
        if !clashes(&candidate) {
            return Ok(candidate);
        }
    }
    Err(NameError::Unsettled(vec![name.to_os_string()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_out_of_rounds_is_an_error_not_a_collision() {
        let names: Vec<Sibling> = ["Mu\u{308}ller.txt", "M\u{fc}ller.txt"]
            .iter()
            .map(|n| Sibling {
                name: OsString::from(n),
                kind: SiblingKind::Unit,
            })
            .collect();
        assert!(matches!(
            plan_names_with(&names, RESERVED_IN_LEVEL, 0),
            Err(NameError::Unsettled(_))
        ));
        let ok = plan_names_with(&names, RESERVED_IN_LEVEL, 1).unwrap();
        assert_ne!(ok[0], ok[1]);
    }

    fn os(names: &[&str]) -> Vec<OsString> {
        names.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_run_leaf_that_clashes_with_an_existing_folder_gets_the_hash() {
        let name = OsString::from("docs");
        let settled = settle_run_leaf("docs".into(), &name, &os(&["Docs"])).unwrap();
        assert!(settled.starts_with("docs-"), "{settled}");
        // The hashed folder is there too on the next run: the same leaf again.
        let again =
            settle_run_leaf("docs".into(), &name, &os(&["Docs", settled.as_str()])).unwrap();
        assert_eq!(again, settled);
        // Its own folder is no clash, in either Unicode form, and dot entries never are.
        let m = OsString::from("M\u{fc}ller");
        assert_eq!(
            settle_run_leaf("M\u{fc}ller".into(), &m, &os(&["Mu\u{308}ller", ".docs"])).unwrap(),
            "M\u{fc}ller"
        );
        assert_eq!(
            settle_run_leaf("docs".into(), &name, &os(&[".Docs", "other"])).unwrap(),
            "docs"
        );
        // Punctuation that gives one permalink clashes too.
        assert!(
            settle_run_leaf("a b".into(), &OsString::from("a b"), &os(&["a_b"]))
                .unwrap()
                .starts_with("a b-")
        );
    }
}
