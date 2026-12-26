// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A guard against an answer that repeats itself without an end. It watches the finished lines
//! while the model writes and says when to stop and what to keep.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::parse::image_alt;

/// So many lines in a row that only repeat the lines before them are not on a page. An A4 page
/// has room for 59 rows of 5 mm, the smallest row people write in, so two full columns of equal
/// rows are 118 lines. Print is smaller (about 85 lines of 8 point), but a page with more than
/// one column of nothing but the same printed line is no real page. A repeated group needs the
/// same room, so its lines count in the same way. More would not catch a repeated image link: 185
/// of them fill the whole output budget.
pub const MAX_REPEATED_LINES: usize = 120;

/// The longest group of lines that is looked for. A model that walks in a circle through a drawing
/// repeats one line for each box, about ten. Each finished line is compared with this many lines.
pub const MAX_GROUP: usize = 16;

/// What the guard found in an answer that it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeat {
    /// The answer is good up to this byte: all text before the repeats and the group once. Empty
    /// table rows say nothing, so none of them is kept.
    pub keep: usize,
    /// The lines of the group.
    pub group: usize,
}

impl std::fmt::Display for Repeat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.group {
            1 => write!(f, "the model wrote the same line again and again")?,
            n => write!(f, "the model wrote the same {n} lines again and again")?,
        }
        write!(
            f,
            ", stopped after {MAX_REPEATED_LINES} lines and the repeats left out"
        )
    }
}

/// One finished line that is not blank.
#[derive(Debug, Clone, Copy, Default)]
struct Line {
    /// The hash of what the reader gets.
    key: u64,
    /// The bytes of the answer before and up to the end of the line.
    start: usize,
    end: usize,
}

/// Watches one answer. Each byte is looked at a fixed number of times, and each line is compared
/// with [`MAX_GROUP`] lines, however long the answer is.
#[derive(Debug, Clone, Default)]
pub struct RepeatGuard {
    /// The bytes that are searched for a line end, and the start of the line they are in.
    seen: usize,
    line_start: usize,
    /// The last lines, line `n` at `n % MAX_GROUP`, and how many there were.
    last: [Line; MAX_GROUP],
    count: usize,
    /// For each group length less one: how many lines in a row equal the line one group before,
    /// and the bytes to keep when this goes on.
    equal: [usize; MAX_GROUP],
    keep: [usize; MAX_GROUP],
    /// Bytes read and lines compared.
    #[cfg(test)]
    steps: usize,
}

impl RepeatGuard {
    /// Looks at the lines that `answer` finished since the last call. `answer` is the whole answer
    /// so far. Gives the repeat when the model has to stop.
    pub fn watch(&mut self, answer: &[u8]) -> Option<Repeat> {
        while let Some(n) = answer[self.seen..].iter().position(|b| *b == b'\n') {
            let (start, end) = (self.line_start, self.seen + n);
            (self.seen, self.line_start) = (end + 1, end + 1);
            let line = String::from_utf8_lossy(&answer[start..end]);
            #[cfg(test)]
            {
                self.steps += line.len() + MAX_GROUP;
            }
            if let Some(found) = self.line(line.trim(), start, end) {
                return Some(found);
            }
        }
        self.seen = answer.len();
        None
    }

    fn line(&mut self, line: &str, start: usize, end: usize) -> Option<Repeat> {
        if line.is_empty() {
            return None;
        }
        let empty_row =
            line.starts_with('|') && line.chars().all(|c| c == '|' || c.is_whitespace());
        let read = if empty_row {
            "|"
        } else {
            image_alt(line).map_or(line, str::trim)
        };
        let mut hasher = DefaultHasher::new();
        read.hash(&mut hasher);
        let key = hasher.finish();
        let mut found = None;
        for group in 1..=MAX_GROUP.min(self.count) {
            let i = group - 1;
            let before = self.last[(self.count - group) % MAX_GROUP];
            if before.key != key {
                self.equal[i] = 0;
                continue;
            }
            if self.equal[i] == 0 {
                self.keep[i] = if group == 1 && empty_row {
                    before.start
                } else {
                    self.last[(self.count - 1) % MAX_GROUP].end
                };
            }
            self.equal[i] += 1;
            // The first group counts too.
            if found.is_none() && self.equal[i] + group >= MAX_REPEATED_LINES {
                found = Some(Repeat {
                    keep: self.keep[i],
                    group,
                });
            }
        }
        self.last[self.count % MAX_GROUP] = Line { key, start, end };
        self.count += 1;
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the answer in pieces of a few bytes, as the model does. Gives what is kept, or None
    /// when the guard did not stop it.
    fn write(answer: &str) -> Option<(&str, usize)> {
        let mut guard = RepeatGuard::default();
        let mut end = 0;
        while end < answer.len() {
            end = (end + 7).min(answer.len());
            if let Some(r) = guard.watch(&answer.as_bytes()[..end]) {
                return Some((&answer[..r.keep], r.group));
            }
        }
        None
    }

    const BEFORE: &str = "# Titel über allem\n\nEin Satz.\n\n";

    #[test]
    fn an_endless_repeat_is_kept_once() {
        // The repeated text, its lines, and what is kept of it.
        for (group, lines, kept) in [
            ("Selm\n", 1, "Selm"),
            // Blank lines do not break the run.
            ("Selm\n\n\n", 1, "Selm"),
            (
                "  a --> b\n b --> c\n\nc --> a\n",
                3,
                "  a --> b\n b --> c\n\nc --> a",
            ),
            ("| ja |\n", 1, "| ja |"),
            // Empty table rows say nothing.
            ("|  |\n", 1, ""),
            ("| | |\n|   ||\n", 1, ""),
        ] {
            let answer = format!("{BEFORE}{}", group.repeat(200));
            let (text, found) = write(&answer).expect(group);
            assert_eq!(text.trim_end(), format!("{BEFORE}{kept}").trim_end());
            assert_eq!(found, lines, "{group}");
        }
    }

    #[test]
    fn image_links_count_as_their_alt_text() {
        let links: String = (0..200)
            .map(|i| format!("![Turm](https://a.b/{i}.png)\n\n"))
            .collect();
        assert_eq!(write(&links), Some(("![Turm](https://a.b/0.png)", 1)));
        let others: String = (0..200).map(|i| format!("![Turm {i}](a.png)\n")).collect();
        assert_eq!(write(&others), None);
    }

    #[test]
    fn the_limit_holds_from_both_sides() {
        for group in ["ja\n", "|  |\n", "a\nb\nc\n"] {
            let lines = group.lines().count();
            let times = MAX_REPEATED_LINES / lines;
            assert!(write(&format!("x\n{}", group.repeat(times))).is_some());
            assert_eq!(write(&format!("x\n{}", group.repeat(times - 1))), None);
        }
        // Something else in between starts the count again.
        let part = "ja\n".repeat(MAX_REPEATED_LINES - 1);
        assert_eq!(write(&format!("{part}nein\n{part}")), None);
        // The longest group and one more.
        for (lines, stopped) in [(MAX_GROUP, true), (MAX_GROUP + 1, false)] {
            let group: String = (0..lines).map(|i| format!("Zeile {i}\n")).collect();
            assert_eq!(write(&group.repeat(20)).is_some(), stopped, "{lines}");
        }
    }

    #[test]
    fn what_a_real_page_holds_is_not_stopped() {
        let form = format!(
            "| Name | Datum |\n| --- | --- |\n{}",
            "|  |  |\n".repeat(59)
        );
        let zeros = format!("| Tag | Fehler |\n|---|---|\n{}", "| 0 | ja |\n".repeat(85));
        // Two columns of tally lines, one after the other.
        let tally = "||||\n".repeat(118);
        let words = "- Lager\n".repeat(85);
        for page in [form, zeros, tally, words] {
            assert_eq!(write(&page), None, "{page}");
        }
        // Rows that differ in one number are no repeat.
        let rows: String = (0..2000).map(|i| format!("| {i} | 0 |\n")).collect();
        assert_eq!(write(&rows), None);
    }

    #[test]
    fn the_work_for_a_token_does_not_grow_with_the_answer() {
        // One token a call, 20 000 lines.
        let answer: String = (0..20_000).map(|i| format!("Zeile {i}\n")).collect();
        let mut guard = RepeatGuard::default();
        for end in (0..=answer.len()).step_by(3) {
            assert_eq!(guard.watch(&answer.as_bytes()[..end]), None);
        }
        assert!(guard.steps <= answer.len() + 20_000 * MAX_GROUP);
        // One line that never ends is searched once.
        let mut guard = RepeatGuard::default();
        let line = "1.".repeat(50_000);
        for end in (0..=line.len()).step_by(2) {
            guard.watch(&line.as_bytes()[..end]);
            assert_eq!(guard.seen, end);
        }
        assert_eq!(guard.steps, 0);
    }
}
