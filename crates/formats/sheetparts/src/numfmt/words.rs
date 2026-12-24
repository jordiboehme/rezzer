// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Date letters or text: what the unquoted letters of a section with digit places mean.
//!
//! Excel writes units in quotes, other writers often do not: `EUR #,##0.00`, `0.0 m/s`. The same
//! letters are date parts, and a date code can hold digit places too: `ss.000`,
//! `dd/mm/yyyy 00:00`. The words decide, not the digit places.

use super::{Section, Tok, is_currency_symbol};

/// A letter that can stand in a word of a unit. Scripts without case (the `年` in `yyyy年m月`)
/// separate date parts.
pub(super) fn is_letter(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase()
}

/// A section as this module looks at it.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// A run of one date letter.
    Run(char, usize),
    /// Any other letter without quotes.
    Letter(char),
    /// The digit place `0`.
    Zero,
    /// Any other digit place or `General`.
    Number,
    /// Text between date parts: punctuation, blanks, quoted text.
    Sep(String),
    /// What never stands inside a date.
    Break,
}

fn items(section: &Section) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for t in &section.toks {
        let item = match t {
            Tok::Date(c, n) => Item::Run(*c, *n),
            Tok::Digit('0') => Item::Zero,
            Tok::Digit(_) | Tok::General => Item::Number,
            Tok::Point => Item::Sep(".".into()),
            Tok::Comma => Item::Sep(",".into()),
            Tok::Slash => Item::Sep("/".into()),
            Tok::Lit(s, _) if s.chars().any(is_currency_symbol) => Item::Break,
            Tok::Lit(s, true) => Item::Sep(s.clone()),
            Tok::Lit(s, false) => match s.chars().next() {
                Some(c) if is_letter(c) => Item::Letter(c.to_ascii_lowercase()),
                Some(c) if c.is_ascii_digit() => Item::Break,
                _ => Item::Sep(s.clone()),
            },
            _ => Item::Break,
        };
        match (out.last_mut(), item) {
            (Some(Item::Sep(a)), Item::Sep(b)) => a.push_str(&b),
            (_, item) => out.push(item),
        }
    }
    // The `T` and the `Z` of an ISO 8601 time: `yyyy-mm-ddThh:mm:00Z`.
    for i in 1..out.len() {
        let mark = match (&out[i - 1], &out[i], out.get(i + 1)) {
            (Item::Run('d', 2), Item::Letter('t'), Some(Item::Run('h', 2))) => true,
            (Item::Run('h' | 'm' | 's', 2), Item::Letter('z'), next) => {
                !matches!(next, Some(Item::Run(..) | Item::Letter(_)))
            }
            _ => false,
        };
        if mark {
            out[i] = Item::Sep("T".into());
        }
    }
    out
}

/// Which items are runs of a word that holds nothing but date parts. Parts that touch must be
/// two letters or longer (`yyyymmdd`), so `DM`, `ms` and `DEM` are words of other kinds. Only
/// the year of an era is written with one letter after its name (`ggge`).
fn date_runs(items: &[Item]) -> Vec<bool> {
    let mut whole = vec![false; items.len()];
    let mut start = 0;
    while start < items.len() {
        let len = items[start..]
            .iter()
            .take_while(|i| matches!(i, Item::Run(..) | Item::Letter(_)))
            .count();
        let word = &items[start..start + len];
        let fits = |i: usize| match word[i] {
            Item::Run('e', 1) => len == 1 || i > 0 && matches!(word[i - 1], Item::Run('g', _)),
            Item::Run('g', _) => true,
            Item::Run(_, n) => len == 1 || n >= 2,
            _ => false,
        };
        if (0..len).all(fits) {
            whole[start..start + len].fill(true);
        }
        start += len.max(1);
    }
    whole
}

/// Whether two date parts next to each other make a date or a time. Units are built with a
/// slash or a blank from the same letters (`m/s`, `mm/d`, `mm h-1`), so these two need more:
/// parts of two letters, or a year.
fn is_pair((a, la): (char, usize), (b, lb): (char, usize), sep: &str) -> bool {
    let year = |c: char| matches!(c, 'y' | 'e' | 'b');
    let is = |x: char, y: char| (a, b) == (x, y) || (a, b) == (y, x);
    let long = la >= 2 && lb >= 2;
    let unit_like = sep.contains('/') || (!sep.is_empty() && sep.trim().is_empty());
    if is('m', 's') {
        // `m/s`, `m s-1` and `m.s` are units. The colon is a time only.
        return sep.contains(':') || (sep.is_empty() && long);
    }
    if (year(a) && matches!(b, 'm' | 'd')) || (year(b) && matches!(a, 'm' | 'd')) {
        let year_len = if year(a) { la } else { lb };
        return !unit_like || year_len >= 2;
    }
    if is('h', 'm') || is('d', 'h') {
        return !sep.contains('/') && (!unit_like || long);
    }
    is('d', 'm') && (!unit_like || long)
}

/// Whether the letters of a section are text a writer left without quotes, not date parts.
///
/// Only a section with digit places or `General` can have such text. It is a date when its words
/// show one: two parts that belong together (`yyyy-mm`, `hh:mm`), a part no unit is written
/// like (`yyyy`, `mmm`, `dddd`), or a time part at a colon or a fraction next to digit places
/// (`hh:00`, `ss.000`). A single `h` or `mm` next to a number is a unit.
pub(super) fn letters_are_text(section: &Section) -> bool {
    let toks = &section.toks;
    if !toks.iter().any(|t| matches!(t, Tok::Date(..)))
        || toks
            .iter()
            .any(|t| matches!(t, Tok::AmPm { .. } | Tok::Elapsed(..)))
    {
        return false;
    }
    let items = items(section);
    let number = |i: usize| matches!(items.get(i), Some(Item::Zero | Item::Number));
    if !(0..items.len()).any(number) {
        return false;
    }
    let whole = date_runs(&items);
    let run = |i: usize| match items.get(i) {
        Some(Item::Run(c, n)) if whole[i] => Some((*c, *n)),
        _ => None,
    };
    let sep = |i: usize| match items.get(i) {
        Some(Item::Sep(s)) => Some(s.as_str()),
        _ => None,
    };
    let zero = |i: usize| items.get(i) == Some(&Item::Zero);
    // Exactly `00`, with no decimals after it.
    let two_zeros = |i: usize| {
        zero(i)
            && zero(i + 1)
            && !number(i + 2)
            && !(matches!(sep(i + 2), Some("." | ",")) && number(i + 3))
    };
    // Zeros in the place of a time: `0:00`, `00:00`.
    let clock = (0..items.len()).any(|i| number(i) && sep(i + 1) == Some(":") && number(i + 2));
    let shows_a_date = (0..items.len()).any(|i| {
        let Some(part) = run(i) else {
            return false;
        };
        let (next, between) = match sep(i + 1) {
            Some(s) => (run(i + 2), s),
            None => (run(i + 1), ""),
        };
        let paired = next.is_some_and(|n| {
            is_pair(part, n, between) || (clock && matches!((part.0, n.0), ('d', 'm') | ('m', 'd')))
        });
        // Not `aaa` and `bbbb`: ratings and units are written like these.
        let alone = match part {
            ('y', n) => n >= 2,
            ('m' | 'd' | 'g', n) => n >= 3,
            _ => false,
        };
        let at_a_clock = matches!(part.0, 'h' | 'm' | 's')
            && (sep(i + 1) == Some(":") && number(i + 2)
                || i >= 2 && sep(i - 1) == Some(":") && number(i - 2));
        // Full hours: `hh"h"00`, `h.00`, `hh00`, `hh 00`.
        let full_hours = match (part, sep(i + 1)) {
            (('h', _), Some("h" | ".")) => zero(i + 2),
            (('h', 2), Some(" ")) => two_zeros(i + 2),
            (('h', 2), None) => two_zeros(i + 1),
            _ => false,
        };
        let with_fraction = part.0 == 's' && matches!(sep(i + 1), Some("." | ",")) && number(i + 2);
        paired || alone || at_a_clock || full_hours || with_fraction
    });
    !shows_a_date
}
