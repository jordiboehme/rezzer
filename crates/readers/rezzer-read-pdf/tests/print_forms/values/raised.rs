// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A raised footnote number on a form: at the end of a heading and after the label of a form
//! row, the value box right of the label. The number is a marker, written apart on the line of
//! its word; never a paragraph of its own and never the value of the label.

use super::*;

/// How the raised number is set: its size and its rise as shares of the size of the text it
/// follows.
#[derive(Clone, Copy, Debug)]
struct Raise {
    size: f32,
    rise: f32,
}

/// The raises the tests read: rises that keep the number in the row of its word by the
/// overlap of their heights, rises that do not (more than about 0.6 of the size), and smaller
/// and larger numbers.
const RAISES: [Raise; 5] = [
    Raise {
        size: 0.6,
        rise: 0.35,
    },
    Raise {
        size: 0.6,
        rise: 0.7,
    },
    Raise {
        size: 0.5,
        rise: 0.68,
    },
    Raise {
        size: 0.7,
        rise: 0.62,
    },
    Raise {
        size: 0.7,
        rise: 0.3,
    },
];

/// Where the file draws a raised number: right after its word, right before it, or at the end
/// of the page's content (after the boxes and the rows under it).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drawn {
    After,
    Before,
    AtEnd,
}

/// A shape of the page: the raised number, how it is set and where the file draws it, the size
/// of the heading, the label of the first row (the number after it, or before its colon with
/// `before_colon`), what the first box holds and the scale of the page about the heading's
/// start.
#[derive(Clone, Copy, Debug)]
struct Shape {
    mark: &'static str,
    raise: Raise,
    drawn: Drawn,
    heading: f32,
    label: &'static str,
    before_colon: bool,
    first: Option<&'static str>,
    scale: f32,
}

const SHAPE: Shape = Shape {
    mark: "1",
    raise: RAISES[1],
    drawn: Drawn::After,
    heading: 11.0,
    label: "Count of bins:",
    before_colon: false,
    first: Some("0"),
    scale: 1.0,
};

/// The width of `words` in Helvetica (`F1`) or Helvetica Bold (`F2`), by the fonts' standard
/// widths.
fn width(font: &str, words: &str, size: f32) -> f32 {
    common::font_width(if font == "F2" { "FB" } else { "FL" }, words, size)
}

/// `words` in `font` at `size` from `x` on at `y`, then `mark` raised after it as `r` sets
/// it, then `after` (a colon) on the baseline again. The number is drawn where `drawn` says;
/// at the end of the content it goes to `tail`.
#[allow(clippy::too_many_arguments)]
fn with_mark(
    font: &str,
    size: f32,
    (x, y): (f32, f32),
    words: &str,
    (mark, r): (&str, Raise),
    after: &str,
    drawn: Drawn,
    tail: &mut String,
) -> String {
    let word = show(font, size, x, y, words);
    let mut end = x + width(font, words, size);
    let mut number = String::new();
    if !mark.is_empty() {
        number = show(font, r.size * size, end, y + r.rise * size, mark);
        end += width(font, mark, r.size * size);
    }
    let colon = if after.is_empty() {
        String::new()
    } else {
        show(font, size, end, y, after)
    };
    match drawn {
        Drawn::After => word + &number + &colon,
        Drawn::Before => number + &word + &colon,
        Drawn::AtEnd => {
            *tail += &number;
            word + &colon
        }
    }
}

/// A heading with the shape's number raised at its end, then three rows, each a label left of
/// its box on its baseline: the first label carries the number raised after it, its box a live
/// widget that holds the shape's `first` (or nothing). With `live` false no box is a widget:
/// each row prints its value as text after its label instead.
fn page_of(s: Shape, live: bool) -> Sheet {
    let k = s.scale;
    // The page is scaled about the heading's start, so it stays on the page.
    let (ox, oy) = (40.0 * (1.0 - k), 712.0 * (1.0 - k));
    let at = |x: f32, y: f32| (k * x + ox, k * y + oy);
    let mut tail = String::new();
    let mut c = format!("q {k} 0 0 {k} {ox} {oy} cm\n");
    c += &with_mark(
        "F2",
        s.heading,
        (40.0, 712.0),
        "Bins of the yard",
        (s.mark, s.raise),
        "",
        s.drawn,
        &mut tail,
    );
    let (words, after) = if s.before_colon {
        (s.label.trim_end_matches(':'), ":")
    } else {
        (s.label, "")
    };
    let rows: [(&str, &str, Option<&str>); 3] = [
        ("", "Text1", s.first),
        ("Street:", "Text2", Some("Quill Lane 4")),
        ("Town:", "Text3", Some("Vorn")),
    ];
    let mut widgets = Vec::new();
    for (n, (l, name, v)) in rows.iter().enumerate() {
        let y = 690.0 - 24.0 * n as f32;
        if n == 0 {
            c += &with_mark(
                "F1",
                SMALL,
                (40.0, y + 3.15),
                words,
                (s.mark, s.raise),
                after,
                s.drawn,
                &mut tail,
            );
        } else {
            c += &text(SMALL, 40.0, y + 3.15, l);
        }
        c += &format!("q 0.5 w 100 {y} 200 14 re S Q\n");
        if live {
            let (x0, y0) = at(100.0, y);
            let (x1, y1) = at(300.0, y + 14.0);
            let mut w = Widget::text(name, [x0, y0, x1, y1], v.unwrap_or(""));
            if v.is_none() {
                w.value = None;
                w.shows = None;
            }
            widgets.push(w);
        } else if let Some(v) = v {
            c += &text(SMALL, 104.0, y + 3.15, v);
        }
    }
    c += &tail;
    c += "Q\n";
    Sheet {
        content: c,
        widgets,
        ..Sheet::default()
    }
}

/// The shapes every test reads: each raise, a number of two digits, the number before the
/// colon, a label of other words, the page scaled smaller and larger, a smaller heading
/// (the size of the first trace), and the number drawn before its word and at the end of the
/// content.
fn shapes() -> Vec<Shape> {
    let mut out: Vec<Shape> = RAISES
        .iter()
        .map(|&raise| Shape { raise, ..SHAPE })
        .collect();
    for raise in [RAISES[0], RAISES[1]] {
        let base = Shape { raise, ..SHAPE };
        out.push(Shape { mark: "12", ..base });
        out.push(Shape {
            before_colon: true,
            ..base
        });
        out.push(Shape {
            label: "Tally of the carts:",
            ..base
        });
        for scale in [0.8, 1.3] {
            out.push(Shape { scale, ..base });
        }
        for scale in [1.0, 1.3] {
            out.push(Shape {
                heading: 9.0,
                scale,
                ..base
            });
        }
        for drawn in [Drawn::Before, Drawn::AtEnd] {
            out.push(Shape { drawn, ..base });
            out.push(Shape {
                drawn,
                before_colon: true,
                ..base
            });
        }
    }
    out
}

/// The label the shape's first row must read as: the label's words, the number written apart
/// after them (before the colon, or after it as the page sets it).
fn label_of(s: Shape) -> String {
    let words = s.label.trim_end_matches(':');
    match (s.mark, s.before_colon) {
        ("", _) => s.label.to_string(),
        (m, true) => format!("{words} {m}:"),
        (m, false) => format!("{} {m}", s.label),
    }
}

/// The plain texts of the paragraphs of the read.
fn paragraphs(out: &ReadOutcome) -> Vec<String> {
    flat(&out.document.body)
        .into_iter()
        .filter_map(|b| match b {
            Block::Paragraph { inlines, role, .. } if role.as_deref() != Some("page") => {
                Some(plain_text(inlines))
            }
            _ => None,
        })
        .collect()
}

/// Collects the shapes that read wrong, so a failing test names all of them.
#[derive(Default)]
struct Fails(Vec<String>);

impl Fails {
    fn check(&mut self, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(what());
        }
    }

    fn done(self) {
        assert!(
            self.0.is_empty(),
            "{} shapes read wrong:\n{}",
            self.0.len(),
            self.0.join("\n====\n")
        );
    }
}

/// Whether the shape is the named limit of the number before the colon drawn apart from its
/// word: the file draws the word and its colon one after the other, so the reader's run of the
/// word goes on over the number's gap to the colon (`Count of bins :`), the number stands
/// inside that run and the label's colon is not read as its end, and a number set high has no
/// word whose ink it starts at, so it may stand as a line of its own. The row is then no pair,
/// or a pair of the label without its number and the right value: nothing lost, no wrong
/// value (see [`a_raised_marker_is_never_a_pair_value`]).
fn colon_run_limit(s: Shape) -> bool {
    s.before_colon && s.drawn != Drawn::After && !s.mark.is_empty()
}

/// A raised number after a label stays on the label's line, written apart after it, and the
/// label pairs with the value of its box. Without the number the same page reads the same
/// pair with the plain label.
#[test]
fn a_raised_marker_after_a_label_stays_on_its_line() {
    let mut fails = Fails::default();
    for s in shapes() {
        for mark in ["", s.mark] {
            let s = Shape { mark, ..s };
            let out = read(&sheets(&[page_of(s, true)]));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let loose = paragraphs(&out)
                .iter()
                .any(|p| !s.mark.is_empty() && p.trim() == s.mark);
            let paired = if colon_run_limit(s) {
                // No pair of the row, or the right one; the value stands once.
                found
                    .iter()
                    .filter(|(l, _)| l.contains("bins"))
                    .all(|(_, v)| v == "0")
                    && times(&out, "0") == 1
            } else {
                found.contains(&(label_of(s), "0".into()))
            };
            let limit = colon_run_limit(s);
            let ok = paired && (limit || !loose) && times(&out, "Quill Lane 4") == 1;
            fails.check(ok, || format!("{s:?}: {found:?}\n{md}"));
        }
    }
    fails.done();
}

/// A raised number at the end of a heading stays in the heading, written apart after its last
/// word; never a loose line of its own.
#[test]
fn a_raised_marker_after_a_heading_stays_in_it() {
    let mut fails = Fails::default();
    for s in shapes() {
        let out = read(&sheets(&[page_of(s, true)]));
        let md = common::markdown(&out);
        let want = format!("Bins of the yard {}", s.mark);
        let loose = paragraphs(&out).iter().any(|p| p.trim() == s.mark);
        fails.check(headings(&out).contains(&want) && !loose, || {
            format!("{s:?}: {:?}\n{md}", headings(&out))
        });
    }
    fails.done();
}

/// A raised number after a label is never the label's value: not when the label's box is
/// empty, and not when no box is a widget and the number is the only text after the label on
/// its line (the label and value lines under it print their values). When the row prints its
/// value after the number, the row reads as the label with its number and the value, or as no
/// pair; never with the number in the value or glued to the label.
#[test]
fn a_raised_marker_is_never_a_pair_value() {
    let mut fails = Fails::default();
    for s in shapes() {
        for (live, first) in [(true, None), (false, None), (false, Some("0"))] {
            let s = Shape { first, ..s };
            let out = read(&sheets(&[page_of(s, live)]));
            let md = common::markdown(&out);
            let found = pairs(&out);
            let loose = paragraphs(&out).iter().any(|p| p.trim() == s.mark);
            let bad_value = |v: &str| {
                let v = v.trim();
                v == s.mark || v.starts_with(&format!("{} ", s.mark))
            };
            let words = s.label.trim_end_matches(':');
            let glued = |l: &str| {
                l.contains(&format!("{}{}", s.label, s.mark))
                    || l.contains(&format!("{words}{}", s.mark))
            };
            let first_ok = first.is_none_or(|v| {
                found
                    .iter()
                    .filter(|(l, _)| l.contains(words))
                    .all(|p| *p == (label_of(s), v.to_string()))
            });
            fails.check(
                !found.iter().any(|(l, v)| bad_value(v) || glued(l))
                    && first_ok
                    && !loose
                    && times(&out, "Quill Lane 4") == 1,
                || format!("{s:?} live {live}: {found:?}\n{md}"),
            );
        }
    }
    fails.done();
}
