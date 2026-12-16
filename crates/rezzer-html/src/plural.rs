// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one plural helper of the HTML losses: a count with its noun and the words that agree
//! with it, so a count of one is never said in the plural (`1 frame is`, not `1 frames
//! are`). The MHTML reader uses it too.

/// True for every count but one; a count past `u64` (never on a real machine) is many.
fn many(n: impl TryInto<u64>) -> bool {
    n.try_into().ok() != Some(1)
}

/// `one` for a count of one, else `many`: `pick(n, "is", "are")`, `pick(n, "its", "their")`.
pub fn pick<'a>(n: impl TryInto<u64>, one: &'a str, many_word: &'a str) -> &'a str {
    if many(n) { many_word } else { one }
}

/// The count with its noun: `1 picture`, `3 pictures`, `0 pictures`.
pub fn count<N: TryInto<u64> + std::fmt::Display + Copy>(n: N, one: &str, many: &str) -> String {
    format!("{n} {}", pick(n, one, many))
}

/// `is` or `are`.
pub fn is(n: impl TryInto<u64>) -> &'static str {
    pick(n, "is", "are")
}

/// `was` or `were`.
pub fn was(n: impl TryInto<u64>) -> &'static str {
    pick(n, "was", "were")
}

/// `has` or `have`.
pub fn has(n: impl TryInto<u64>) -> &'static str {
    pick(n, "has", "have")
}

/// `its` or `their`.
pub fn its(n: impl TryInto<u64>) -> &'static str {
    pick(n, "its", "their")
}

/// `it` or `they`.
pub fn they(n: impl TryInto<u64>) -> &'static str {
    pick(n, "it", "they")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_is_singular_and_every_other_count_plural() {
        assert_eq!(count(1usize, "frame", "frames"), "1 frame");
        assert_eq!(count(0u32, "frame", "frames"), "0 frames");
        assert_eq!(count(2u64, "frame", "frames"), "2 frames");
        assert_eq!(is(1u8), "is");
        assert_eq!(is(2u8), "are");
        assert_eq!(was(1usize), "was");
        assert_eq!(has(3usize), "have");
        assert_eq!(its(1u32), "its");
        assert_eq!(they(5u32), "they");
        assert_eq!(pick(u128::MAX, "one", "many"), "many");
    }
}
