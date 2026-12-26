// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A guard against an answer that repeats itself without an end. It watches the finished lines
//! while the model writes and says when to stop and what to keep.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::parse::image_alt;

/// The guard stops after so many lines in a row that only repeat the lines before them. Most pages
/// stay below: A4 has room for 59 rows of 5 mm, so two full columns of equal rows are 118 lines.
/// Some pages have more, for example a sheet of 65 equal address labels of three lines (195) or
/// three columns of 40 equal check boxes (120). On such pages the model does not stop at the right
/// number anyway: without the guard it repeats until the token limit (checked on three pages). A
/// higher limit would not catch a repeated image link: 185 of them fill the whole output budget.
pub const MAX_REPEATED_LINES: usize = 120;

/// The guard also stops after so many characters that only repeat the text before them. A full A4
/// page of 10 point print has about 5000. Long lines use up the output budget before there are 120
/// of them. White space and the bars of a table do not count.
pub const MAX_REPEATED_CHARS: usize = 6000;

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
            ", so the answer stops there and the repeats are left out"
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
    empty_row: bool,
}

fn is_empty_row(line: &str) -> bool {
    line.starts_with('|') && line.chars().all(|c| c == '|' || c.is_whitespace())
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
    /// The characters in these lines.
    chars: [usize; MAX_GROUP],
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
        let empty_row = is_empty_row(line);
        let read = if empty_row {
            "|"
        } else {
            image_alt(line).map_or(line, str::trim)
        };
        let mut hasher = DefaultHasher::new();
        read.hash(&mut hasher);
        let key = hasher.finish();
        let is_text = |c: &char| *c != '|' && !c.is_whitespace();
        let chars = read.chars().filter(is_text).count();
        for group in 1..=MAX_GROUP.min(self.count) {
            let i = group - 1;
            let before = self.last[(self.count - group) % MAX_GROUP];
            if before.key != key {
                (self.equal[i], self.chars[i]) = (0, 0);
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
            self.chars[i] += chars;
        }
        self.last[self.count % MAX_GROUP] = Line {
            key,
            start,
            end,
            empty_row,
        };
        self.count += 1;
        self.repeat(1)
    }

    /// The shortest group whose repeats reach the limits divided by `part`.
    fn repeat(&self, part: usize) -> Option<Repeat> {
        (1..=MAX_GROUP)
            .find(|group| {
                let equal = self.equal[group - 1];
                // The first group counts as lines too.
                equal > 0 && equal + group >= MAX_REPEATED_LINES / part
                    || self.chars[group - 1] >= MAX_REPEATED_CHARS / part
            })
            .map(|group| Repeat {
                keep: self.keep[group - 1],
                group,
            })
    }

    /// Looks at an answer that the token limit ended, after [`watch`](Self::watch). Half the limits
    /// are enough here: a page with so much text that the budget ran out has no room for more
    /// repeats. The last line may be cut in the middle. When it is not the next line of the
    /// repeat, the repeat was over and nothing is cut.
    pub fn at_token_limit(&self, answer: &[u8]) -> Option<Repeat> {
        let repeat = self.repeat(2)?;
        let next = self.last[(self.count - repeat.group) % MAX_GROUP];
        let whole = String::from_utf8_lossy(&answer[next.start..next.end]);
        // Without a character that is cut in the middle.
        let rest = String::from_utf8_lossy(&answer[self.line_start..]);
        let rest = rest.trim_end_matches('\u{fffd}').trim();
        let goes_on = rest.is_empty()
            || whole.trim().starts_with(rest)
            || next.empty_row && is_empty_row(rest);
        goes_on.then_some(repeat)
    }

    /// Cuts the repeats off an answer that is over, and gives the repeat. `truncated` is false when
    /// the model ended the answer by itself; it then stays as it is. Otherwise
    /// [`watch`](Self::watch) stopped it or the token limit was reached.
    pub fn finish(&self, answer: &mut Vec<u8>, truncated: bool) -> Option<Repeat> {
        if !truncated {
            return None;
        }
        let stopped = self.repeat(1);
        let repeat = stopped.or_else(|| self.at_token_limit(answer))?;
        answer.truncate(repeat.keep);
        Some(repeat)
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
    fn long_lines_count_by_their_text() {
        let line = format!("{}\n", "Wort ".repeat(50));
        let times = MAX_REPEATED_CHARS / 200;
        assert_eq!(write(&line.repeat(times)), None);
        let long = line.repeat(times + 1);
        assert_eq!(write(&long), Some((line.trim_end_matches('\n'), 1)));
        // The bars and spaces of a wide table do not count.
        let row = format!("|{}\n", " 0 |".repeat(50));
        assert_eq!(write(&row.repeat(100)), None);
    }

    #[test]
    fn the_token_limit_in_a_repeat_gives_the_same_cut() {
        let at_limit = |answer: &str| {
            let mut guard = RepeatGuard::default();
            assert_eq!(guard.watch(answer.as_bytes()), None);
            guard.at_token_limit(answer.as_bytes()).map(|r| r.keep)
        };
        let half = MAX_REPEATED_LINES / 2;
        let run = format!("Titel\n{}", "Straße\n".repeat(half));
        let once = Some("Titel\nStraße".len());
        for rest in ["", "Str", "Straße"] {
            assert_eq!(at_limit(&format!("{run}{rest}")), once, "{rest}");
        }
        // The other text after a repeat is never lost.
        assert_eq!(at_limit(&format!("{run}Summe")), None);
        assert_eq!(at_limit(&format!("{run}Summe\n")), None);
        assert_eq!(at_limit(&"Straße\n".repeat(half - 1)), None);
        assert_eq!(at_limit(""), None);
        let rows = format!("Titel\n{}| ", "|  |\n".repeat(half));
        assert_eq!(at_limit(&rows), Some("Titel\n".len()));
        // A character cut in the middle.
        let bytes = [run.as_bytes(), &"Straß".as_bytes()[..5]].concat();
        let mut guard = RepeatGuard::default();
        assert_eq!(guard.watch(&bytes), None);
        assert_eq!(guard.at_token_limit(&bytes).map(|r| r.keep), once);
    }

    /// The answer after [`RepeatGuard::finish`], and whether it was cut.
    fn finish(answer: &str, truncated: bool) -> (String, bool) {
        let mut guard = RepeatGuard::default();
        let mut bytes = answer.as_bytes().to_vec();
        guard.watch(&bytes);
        let repeat = guard.finish(&mut bytes, truncated);
        (String::from_utf8(bytes).unwrap(), repeat.is_some())
    }

    #[test]
    fn an_answer_that_ended_by_itself_is_not_changed() {
        let answer = format!("Titel\n{}", "ja\n".repeat(MAX_REPEATED_LINES - 1));
        assert_eq!(finish(&answer, false), (answer, false));
    }

    #[test]
    fn an_answer_that_the_guard_stopped_is_cut() {
        // The last token can hold the start of another line. The answer is stopped all the same.
        let answer = format!("Titel\n{}Ende", "ja\n".repeat(MAX_REPEATED_LINES));
        assert_eq!(finish(&answer, true), ("Titel\nja".to_string(), true));
    }

    #[test]
    fn an_answer_that_the_token_limit_ended_is_cut_only_in_a_repeat() {
        let rows = "ja\n".repeat(MAX_REPEATED_LINES / 2);
        let cut = finish(&format!("Titel\n{rows}j"), true);
        assert_eq!(cut, ("Titel\nja".to_string(), true));
        let other = format!("Titel\n{rows}Ende");
        assert_eq!(finish(&other, true), (other, false));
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
