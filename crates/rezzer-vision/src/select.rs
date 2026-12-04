// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which targets a vision run reads.

use std::collections::HashSet;

use rezzer_model::{VisionSelection, VisionTarget};

/// The targets a run reads, those it leaves out on purpose and the IDs that name nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selected {
    /// In page order, each `part` once.
    pub read: Vec<VisionTarget>,
    /// The `part` of a target left out and why (`logo`).
    pub skipped: Vec<(String, String)>,
    /// Asked-for IDs no target has, in the order given, each once.
    pub unknown: Vec<String>,
}

/// The page of a page ID: `page-` and digits only, so `page-3-pic-1` is no page ID.
fn page_of(id: &str) -> Option<u32> {
    let digits = id.strip_prefix("page-")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Picks the targets `sel` asks for, in page order, each `part` once:
/// - `Needs`: the targets that need vision;
/// - `All`: every target;
/// - `Ids`: the targets whose `id` is one of the IDs, and for a page ID (`page-3`) every target
///   of that page.
///
/// A target a reader marks to skip is not read; it goes to `skipped` with its reason when the
/// selection reaches it. Only an ID that names it directly (not its page) reads it: the caller
/// asked for that picture.
pub fn select(mut targets: Vec<VisionTarget>, sel: &VisionSelection) -> Selected {
    targets.sort_by_key(|t| t.page);
    let mut out = Selected::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut take = |t: VisionTarget, direct: bool, out: &mut Selected| {
        if !seen.insert(t.part.clone()) {
            return;
        }
        match (&t.skip, direct) {
            (Some(why), false) => out.skipped.push((t.part.clone(), why.clone())),
            _ => out.read.push(t),
        }
    };
    match sel {
        VisionSelection::Needs => {
            for t in targets.into_iter().filter(|t| t.needs_vision) {
                take(t, false, &mut out);
            }
        }
        VisionSelection::All => {
            for t in targets {
                take(t, false, &mut out);
            }
        }
        VisionSelection::Ids(ids) => {
            let pages: Vec<Option<u32>> = ids.iter().map(|id| page_of(id)).collect();
            let mut found = vec![false; ids.len()];
            for t in targets {
                let (mut direct, mut reached) = (false, false);
                for (i, id) in ids.iter().enumerate() {
                    let by_page = pages[i] == Some(t.page);
                    let by_id = pages[i].is_none() && *id == t.id;
                    if by_page || by_id {
                        found[i] = true;
                        reached = true;
                        direct |= by_id;
                    }
                }
                if reached {
                    take(t, direct, &mut out);
                }
            }
            for (id, found) in ids.iter().zip(found) {
                if !found && !out.unknown.contains(id) {
                    out.unknown.push(id.clone());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_id_is_page_and_digits_only() {
        assert_eq!(page_of("page-3"), Some(3));
        assert_eq!(page_of("page-12"), Some(12));
        assert_eq!(page_of("page-3-pic-1"), None);
        assert_eq!(page_of("page-"), None);
        assert_eq!(page_of("page-+3"), None);
        assert_eq!(page_of("pic-3"), None);
    }
}
