// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Glyphs to runs in reading order: runs per style and baseline, lines by vertical overlap,
//! columns by white space gutters, right-to-left lines in logical order and vertical writing
//! column by column. Nothing here reads the file; the glyphs come from the text device.

use std::collections::HashMap;
use std::rc::Rc;

use unicode_bidi::{BidiClass, Level, ParagraphBidiInfo, bidi_class};

use layoutregions::segment::cut;
pub(crate) use layoutregions::segment::cut::SIZE_STEP;
use layoutregions::{Bounds, Limits};

use crate::layout::{Gap, Gaps, Run};
use crate::tables::Rule;
use crate::text::{Gl, Link, Texts, is_monospaced};

/// A gap wider than this many font sizes between two glyphs of a line separates two words.
const WORD_GAP: f32 = 0.15;

/// A glyph whose baseline is at most this share of the larger size off the baseline of a
/// fragment goes on that fragment's line (a quarter size: raised or lowered marks stay, the
/// next line never comes this near).
const ON_LINE: f32 = 0.25;

/// A gap wider than this many font sizes splits a line into pieces, which may stand in
/// different columns (see `layoutregions::line::PIECE_GAP`).
pub(crate) use layoutregions::line::PIECE_GAP;

/// A show is printed over a blank when its first glyph starts where the blank starts, within
/// this share of the blank's own advance to either side (see [`covered_blanks`]). A file
/// that sets a show back over a blank moves the pen back by the blank's advance, so the two
/// starts are the same number; what is left between them is the rounding of the positions
/// and of the widths summed along the show (a few hundredths of a blank). A tenth holds
/// that with room and stays far from every start that leaves white: a show that starts a
/// fifth into the blank shows a gap on the page, and the blank parts two words or two
/// amounts. A share of the blank's advance, so the bound is the same at every size and in
/// every font.
const AT_START: f32 = 0.1;

/// A row of text shows is set back over its blanks when it has at least this many places
/// where a show follows a blank, and at every one of them the show is printed over the blank
/// (see [`covered_blanks`]). One such place is one measurement: a line number kerned against
/// its text, or dot leaders set flush right that happen to start in a blank. Two that agree
/// with none against are how the row was written.
const SET_BACK: usize = 2;

/// The blanks of `glyphs` that are no gap on the page, as one flag per glyph (empty when
/// there is none): `fragments` leaves them out.
///
/// A file may show a line show by show, each ending in a blank and the next one set back by
/// that blank: the next glyph is printed where the blank is, and the page shows no gap there
/// (`<1234>ABCD*EF` shown as `<1234>ABCD ` and `*EF`). A blank is printed over when the first
/// glyph of the next show starts where that blank starts ([`AT_START`]), and with it the
/// blanks of the show after it; the blanks before it stay. A show that starts inside a
/// blank leaves white before it, however little, and takes no blank: a tight row of amounts
/// keeps every amount apart. Neither does a show that starts over the ink before the
/// blanks, which is printed over that text. A blank without an advance is one the reader
/// put in.
///
/// One show printed over a blank proves nothing: tight lines are set with words that start
/// inside the blank before them, and their gaps are small but there. So the blanks go only in
/// a row (glyphs that follow each other on one baseline in one style, without a piece gap,
/// in whatever marked-content parts they stand) where every show that follows a blank is
/// printed over it, at [`SET_BACK`] places or more. Glyphs inside one show follow the pen and
/// are never looked at, so word and character spacing take no blank.
fn covered_blanks(glyphs: &[Gl], text: &Texts<'_>, turn: Turn) -> Vec<bool> {
    let is_blank = |g: &Gl| {
        let t = text.of(g);
        !t.is_empty() && t.chars().all(is_pad)
    };
    let mut flags: Vec<bool> = Vec::new();
    // The row being walked: the shows after a blank, how many of them are printed over it,
    // and the blanks they cover; whether the row has ink yet.
    let (mut places, mut over) = (0usize, 0usize);
    let mut blanks: Vec<usize> = Vec::new();
    let mut inked = false;
    let mut close = |places: usize, over: usize, blanks: &mut Vec<usize>| {
        if places >= SET_BACK && over == places {
            if flags.is_empty() {
                flags = vec![false; glyphs.len()];
            }
            for &b in blanks.iter() {
                flags[b] = true;
            }
        }
        blanks.clear();
    };
    for (i, g) in glyphs.iter().enumerate() {
        let (x, y) = turn.apply(g.x, g.y);
        let size = g.size.max(0.1);
        let blank = is_blank(g);
        let follows = i.checked_sub(1).is_some_and(|p| {
            let p = &glyphs[p];
            let (px, py) = turn.apply(p.x, p.y);
            let gap = x - (px + p.adv.unwrap_or(p.size * 0.5));
            // A new marked-content part ends no row: a tagged file writes every show as a
            // part of its own, and the page prints them as one line all the same.
            p.bold == g.bold
                && p.italic == g.italic
                && is_monospaced(p.family) == is_monospaced(g.family)
                && p.link == g.link
                && (p.size - size).abs() <= 0.05 * p.size.max(size)
                && (y - py).abs() <= 0.25 * p.size.max(size)
                && gap >= -0.5 * size
                && gap <= PIECE_GAP * size
        });
        if !follows {
            close(places, over, &mut blanks);
            (places, over, inked) = (0, 0, false);
        }
        if blank {
            continue;
        }
        if follows && g.head && inked && is_blank(&glyphs[i - 1]) {
            places += 1;
            // The blanks the row ends in so far, from the last one back to the one the
            // show starts at. Without such a blank the show takes none.
            let before = blanks.len();
            let mut at_start = false;
            let mut b = i;
            while b > 0 && is_blank(&glyphs[b - 1]) {
                let p = &glyphs[b - 1];
                let from = turn.apply(p.x, p.y).0;
                let adv = p.adv.unwrap_or(0.0);
                if adv <= 0.0 || x > from + AT_START * adv {
                    break;
                }
                blanks.push(b - 1);
                if x >= from - AT_START * adv {
                    at_start = true;
                    break;
                }
                b -= 1;
            }
            if at_start {
                over += 1;
            } else {
                blanks.truncate(before);
            }
        }
        inked = true;
    }
    close(places, over, &mut blanks);
    flags
}

/// Text that reads from right to left (Hebrew, Arabic and the like).
fn is_rtl(c: char) -> bool {
    matches!(bidi_class(c), BidiClass::R | BidiClass::AL)
}

/// White space that pads text: a space, a tab, the no-break spaces, the typographic spaces
/// and the ideographic space.
fn is_pad(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{3000}'
    )
}

/// A run being built: glyphs of one style next to each other on one baseline.
#[derive(Debug, Clone)]
struct Frag {
    text: String,
    /// Start on the baseline in the frame the run reads along +x: where its first glyph
    /// with ink starts, so white space the run starts with (padding) is not where it
    /// stands. A run of white space only starts at its first glyph.
    x: f32,
    y: f32,
    /// The same start in the page's frame.
    ox: f32,
    oy: f32,
    /// Where the first glyph starts, white space too: the end of the run before it when the
    /// run goes on it (see [`chain_heads`]).
    pen0: f32,
    /// The end of the last glyph with ink along the baseline: white space does not move
    /// it, so padding made of spaces leaves a gap.
    end: f32,
    /// The end of the last glyph, white space too.
    pen: f32,
    /// Whether a glyph with ink is in the run yet: white space before the first one joins
    /// it whatever the gap.
    inked: bool,
    /// Where a gap after the ink starts to count: the end of the first white space glyph
    /// after the last ink, or the ink end when none follows it yet. One space between words
    /// is never a gap, however wide the word spacing.
    free: f32,
    /// White space follows the last ink.
    padded: bool,
    /// The advance of the white space glyph the run starts with (0 when it starts with ink).
    lead: f32,
    size: f32,
    bold: bool,
    italic: bool,
    /// The family of the font of its first glyph (see [`crate::text::family_of`]).
    family: u32,
    mcid: Option<u32>,
    /// Its place in the order of the file's tags, when they state one (see [`Told`]).
    told: Option<u32>,
    /// The URI link over the glyphs, an index into the page's links.
    link: Option<u32>,
    /// The drawn box the run's middle lies in, the innermost one, as an index into the
    /// page's boxes: a reading region.
    region: Option<u32>,
    /// The characters of the text from the first ink to the last, word spaces inside
    /// counted, padding before and after not: what [`gutter`] weighs as prose.
    chars: usize,
    /// Where the text of each glyph (and each space put in) starts in `text`: the units
    /// right-to-left reordering moves as a whole.
    units: Vec<u32>,
    /// The white space between words: where in `text` the word after it starts, the end of
    /// the ink before it and the start of the ink after it.
    gaps: Vec<(u32, f32, f32)>,
    /// A glyph that reads as a soft hyphen and takes room on the line (a hyphen the file
    /// calls soft) is in the fragment: see [`crate::soft::drawn_hyphens`].
    soft_drawn: bool,
}

/// A frame that turns glyph positions so their text reads along +x.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Turn {
    #[default]
    None,
    /// Text that reads upward (rotated 90 degrees counterclockwise).
    Up,
    /// Text upside down.
    Half,
    /// Text that reads downward.
    Down,
}

impl Turn {
    /// The direction class of a unit vector, `None` when it is not near a quarter turn.
    pub(crate) fn of(dx: f32, dy: f32) -> Option<Turn> {
        const NEAR: f32 = 0.985;
        if dx >= NEAR {
            Some(Turn::None)
        } else if dy >= NEAR {
            Some(Turn::Up)
        } else if dx <= -NEAR {
            Some(Turn::Half)
        } else if dy <= -NEAR {
            Some(Turn::Down)
        } else {
            None
        }
    }

    /// How far the turned frame of a page `w` wide and `h` high moves so the page lies in
    /// `[0, w']` by `[0, h']` again, `w'` and `h'` its size in that frame.
    pub(crate) fn shift(self, w: f32, h: f32) -> (f32, f32) {
        match self {
            Turn::None => (0.0, 0.0),
            Turn::Up => (0.0, w),
            Turn::Half => (w, h),
            Turn::Down => (h, 0.0),
        }
    }

    /// The width and height of a page `w` wide and `h` high in the turned frame.
    pub(crate) fn size(self, w: f32, h: f32) -> (f32, f32) {
        match self {
            Turn::None | Turn::Half => (w, h),
            Turn::Up | Turn::Down => (h, w),
        }
    }

    /// A box (x0, y0, x1, y1) of a page `w` wide and `h` high, in the turned frame moved by
    /// [`Turn::shift`].
    pub(crate) fn place_box(self, b: [f32; 4], w: f32, h: f32) -> [f32; 4] {
        let (sx, sy) = self.shift(w, h);
        let (a, c) = (self.apply(b[0], b[1]), self.apply(b[2], b[3]));
        [
            a.0.min(c.0) + sx,
            a.1.min(c.1) + sy,
            a.0.max(c.0) + sx,
            a.1.max(c.1) + sy,
        ]
    }

    /// A box (x0, y0, x1, y1) of the turned frame of a page `w` wide and `h` high (as
    /// [`Turn::place_box`] gives it) back in the page's own frame.
    pub(crate) fn unplace_box(self, b: [f32; 4], w: f32, h: f32) -> [f32; 4] {
        let (sx, sy) = self.shift(w, h);
        let back = match self {
            Turn::None => Turn::None,
            Turn::Up => Turn::Down,
            Turn::Half => Turn::Half,
            Turn::Down => Turn::Up,
        };
        let (a, c) = (
            back.apply(b[0] - sx, b[1] - sy),
            back.apply(b[2] - sx, b[3] - sy),
        );
        [a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1)]
    }

    /// A point or a direction in the turned frame (directions are never moved).
    pub(crate) fn apply(self, x: f32, y: f32) -> (f32, f32) {
        match self {
            Turn::None => (x, y),
            Turn::Up => (y, -x),
            Turn::Half => (-x, -y),
            Turn::Down => (-y, x),
        }
    }
}

/// A show tells its letter spacing by at least this many pairs of glyphs with ink that follow
/// each other on its line (see [`letter_spacing`]): three pairs are a word of four letters,
/// so one wide gap (two words set apart in one show, a table row of two cells) never is one.
const SPACING_PAIRS: usize = 3;

/// Letter spacing is narrower than this share of the size: a quarter em, about the narrowest
/// space of a text face (Times 0.25 em, Helvetica 0.278 em). Spacing as wide as a space would
/// part every word inside as widely as between words, so no producer sets it to justify a
/// line, while glyphs set apart by a space or more are words of their own.
const SPACING_MOST: f32 = 0.25;

/// The letter spacing of the show each of `glyphs` stands in, as one value per glyph (empty
/// when no show has one): the room a show sets between every two glyphs of it (character
/// spacing, `Tc`, as a line set full by its letters has), which is no word gap. It is the
/// median of the gaps between the glyphs with ink of the show that follow each other on its
/// line, when it is above 0 and at least two thirds of those gaps are within half a
/// [`WORD_GAP`] of it: the letters of a word stand that evenly, while the gaps of words set
/// apart in one show differ. Half a word gap, so the spacing never takes a word gap of its own
/// away. The spacing is under [`SPACING_MOST`] of the size: single glyphs set apart by equal
/// offsets (a scale of 1 to 5, a row of letters) stand that far apart or further, as words do.
/// A show with fewer than [`SPACING_PAIRS`] such pairs has none. Glyphs without an advance say
/// nothing of their gap.
fn letter_spacing(glyphs: &[Gl], text: &Texts<'_>, turn: Turn) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::new();
    let mut start = 0;
    while start < glyphs.len() {
        let end = glyphs[start + 1..]
            .iter()
            .position(|g| g.head)
            .map_or(glyphs.len(), |k| start + 1 + k);
        let show = &glyphs[start..end];
        crate::work::add(show.len() as u64);
        let inked = |g: &Gl| {
            let t = text.of(g);
            !t.is_empty() && !t.chars().all(is_pad)
        };
        let mut gaps: Vec<f32> = show
            .windows(2)
            .filter(|w| inked(&w[0]) && inked(&w[1]))
            .filter_map(|w| {
                let (ax, ay) = turn.apply(w[0].x, w[0].y);
                let (bx, by) = turn.apply(w[1].x, w[1].y);
                let size = w[0].size.max(0.1);
                ((by - ay).abs() <= ON_LINE * size)
                    .then_some(w[0].adv.map(|a| bx - (ax + a)))
                    .flatten()
            })
            .filter(|g| g.is_finite())
            .collect();
        if gaps.len() >= SPACING_PAIRS {
            gaps.sort_by(f32::total_cmp);
            let m = gaps[gaps.len() / 2];
            let size = show[0].size.max(0.1);
            let near = gaps
                .iter()
                .filter(|g| (*g - m).abs() <= 0.5 * WORD_GAP * size)
                .count();
            if m > 0.0 && m < SPACING_MOST * size && 3 * near >= 2 * gaps.len() {
                if out.is_empty() {
                    out = vec![0.0; glyphs.len()];
                }
                out[start..end].fill(m);
            }
        }
        start = end;
    }
    out
}

/// Builds the runs of a set of glyphs that all read along +x in the frame `turn`, in content
/// order: a new run at a change of style, line or a jump; a space inside a run at a word gap.
/// Each run also keeps where it starts in the frame `page` the page is read in.
fn fragments(glyphs: &[Gl], text: &Texts<'_>, turn: Turn, page: Turn) -> Vec<Frag> {
    // Sized once: a list grown step by step leaves blocks the allocator does not hand out
    // again for the next page.
    let mut out: Vec<Frag> = Vec::with_capacity(glyphs.len());
    // Blanks the next show is printed over are no gap and no text.
    let covered = covered_blanks(glyphs, text, turn);
    // The letter spacing of each show, which is no word gap.
    let spacing = letter_spacing(glyphs, text, turn);
    for (i, g) in glyphs.iter().enumerate() {
        if covered.get(i) == Some(&true) {
            continue;
        }
        let (x, y) = turn.apply(g.x, g.y);
        let t = text.of(g);
        // An ActualText word that ends in a soft hyphen: the glyphs of the span draw it (see
        // [`crate::soft::drawn_at_end`]).
        let at_end = g.actual.and_then(|_| crate::soft::drawn_at_end(t, None));
        let t = at_end.as_deref().unwrap_or(t);
        let size = g.size.max(0.1);
        let adv = g.adv.unwrap_or(size * 0.5);
        // A soft hyphen that takes room on its line is seen: the next glyph on its baseline
        // (by the bound a glyph joins a fragment with, below) starts more than a word gap
        // after it. Its advance cannot say it: a font gives a glyph of no width no advance,
        // and then the advance is guessed. With no glyph after it on its line, its own
        // advance says it. A longer text that holds one (an ActualText that says a word)
        // draws no hyphen of it.
        let soft_drawn = at_end.is_some()
            || crate::soft::only_soft(t)
                && match glyphs.get(i + 1).map(|n| turn.apply(n.x, n.y)) {
                    Some((nx, ny)) if (ny - y).abs() <= ON_LINE * size => nx - x > WORD_GAP * size,
                    _ => g.adv.is_some_and(|a| a > 0.0),
                };
        if let Some(f) = out.last_mut() {
            // A monospaced face starts a run of its own: code set in a line of text.
            let same_style = f.bold == g.bold
                && f.italic == g.italic
                && is_monospaced(f.family) == is_monospaced(g.family)
                && f.mcid == g.mcid
                && f.link == g.link
                && (f.size - size).abs() <= 0.05 * f.size.max(size);
            // White space joins the white space or ink before it; ink joins the ink before
            // it, so a wide stretch of white space between two words splits them.
            let pad = !t.is_empty() && t.chars().all(is_pad);
            let gap = x - if pad || !f.inked { f.pen } else { f.free };
            let on_line = (y - f.y).abs() <= ON_LINE * f.size.max(size);
            // A glyph with no finite place goes on no run: at infinity every distance is within
            // every bound (`inf <= inf`), and it would take the place of the run before it.
            let placed = [x, y, size, adv].iter().all(|v| v.is_finite());
            if placed && same_style && on_line && gap >= -0.5 * size && gap <= PIECE_GAP * size {
                let glued = g.joined
                    || f.text.ends_with(char::is_whitespace)
                    || t.starts_with(char::is_whitespace);
                // Inside a show the letter spacing it sets is no part of a word gap.
                let spread = if g.head {
                    0.0
                } else {
                    spacing.get(i).copied().unwrap_or(0.0)
                };
                let spaced = gap - spread > WORD_GAP * size && !glued;
                if spaced {
                    f.units.push(f.text.len() as u32);
                    f.text.push(' ');
                }
                // Ink after white space starts a word: the gap before it is kept.
                if !pad && f.inked && (spaced || f.padded || t.starts_with(char::is_whitespace)) {
                    let lead = t.len() - t.trim_start().len();
                    f.gaps.push(((f.text.len() + lead) as u32, f.end, x));
                }
                if !t.is_empty() {
                    f.units.push(f.text.len() as u32);
                }
                f.text.push_str(t);
                f.soft_drawn |= soft_drawn;
                f.pen = f.pen.max(x + adv);
                if pad {
                    if !f.padded {
                        f.free = f.free.max(x + adv);
                        f.padded = true;
                    }
                } else {
                    if !f.inked {
                        // The first ink: the run starts here, not at the white space.
                        f.x = x;
                        (f.ox, f.oy) = page.apply(g.x, g.y);
                    }
                    f.end = if f.inked { f.end.max(x + adv) } else { x + adv };
                    f.inked = true;
                    f.free = f.end;
                    f.padded = false;
                }
                continue;
            }
        }
        let (ox, oy) = page.apply(g.x, g.y);
        let pad = !t.is_empty() && t.chars().all(is_pad);
        out.push(Frag {
            text: t.to_string(),
            x,
            y,
            ox,
            oy,
            pen0: x,
            end: if pad { x } else { x + adv },
            pen: x + adv,
            inked: !pad,
            free: x + adv,
            padded: pad,
            lead: if pad { adv } else { 0.0 },
            size,
            bold: g.bold,
            italic: g.italic,
            family: g.family,
            mcid: g.mcid,
            told: None,
            link: g.link,
            region: None,
            chars: 0,
            units: vec![0],
            gaps: Vec::new(),
            soft_drawn,
        });
    }
    // Padding is no text: only the characters from the first ink to the last count, so a
    // value padded to its place does not read as a line of prose.
    for f in &mut out {
        f.chars = f.text.trim_matches(is_pad).chars().count();
    }
    out
}

/// A row of fragments on one baseline, split where a gap is wide enough to be a column
/// gutter.
#[derive(Debug, Clone)]
struct Piece {
    row: usize,
    /// The start of the piece's first fragment with ink (of its first fragment when it has
    /// no ink).
    x0: f32,
    /// The end of the piece's last glyph, white space too; fragments of white space only
    /// count only in a piece without ink. Two pieces that touch by their blanks (a label
    /// padded up to its value, a field of a print run padded up to the next one) leave no
    /// band of white space between them.
    x1: f32,
    /// The end of the piece's last glyph with ink: where the piece stands at a gutter is
    /// asked of its ink, not of the blanks after it (see `cut::Piece::trail`). For a piece
    /// without ink, `x1`.
    ink1: f32,
    /// Where a gap to the next fragment starts to count (see [`Frag::free`]), and whether
    /// white space ends the piece.
    free: f32,
    padded: bool,
    y0: f32,
    y1: f32,
    /// The baseline of the piece's first fragment with ink (of its first fragment when it
    /// has no ink).
    y: f32,
    size: f32,
    /// The characters of its fragments (see [`Frag::chars`]): padding is not counted.
    chars: usize,
    frags: Vec<usize>,
    /// The piece stands in for the text of a drawn box (the index of the box's group), read
    /// whole where the piece is read; its rows are counted in `rows`.
    stand: Option<usize>,
    rows: usize,
    /// A glyph with ink is in the piece: a piece of white space only has no size to align
    /// with the cell beside it.
    inked: bool,
    /// Its text ends with a colon, and its text reads as an amount or a date (see
    /// [`cut::reads_as_value`]): what the cut asks of a row of labels over values.
    colon: bool,
    value: bool,
    /// Its text reads as a date set in figures (see [`cut::reads_as_date`]).
    date: bool,
    /// The whole number its text is (see [`cut::whole_number`]).
    number: Option<u64>,
    /// Every fragment with ink of the piece is bold (false for a piece without ink).
    bold: bool,
}

/// The white space between a run or piece whose gap counts from `free` (`padded` when white
/// space ends it) and the first ink of `f`, less one space: a gap of padding, not of a word
/// space.
fn gap(free: f32, padded: bool, f: &Frag) -> f32 {
    f.x - free - if padded { 0.0 } else { f.lead }
}

/// Whether the place of `f` is no finite number: a damaged file's text has no place to order
/// it by, so [`pieces_in`] keeps such fragments together at the end, in the order the file
/// gives them.
fn placeless(f: &Frag) -> bool {
    !(f.x.is_finite() && f.y.is_finite() && f.size.is_finite())
}

/// The vertical extent of a fragment: a quarter of its size below the baseline, three
/// quarters above.
fn extent(f: &Frag) -> (f32, f32) {
    (f.y - 0.25 * f.size, f.y + 0.75 * f.size)
}

/// For each fragment, the first of the chain it goes on in content order: a fragment that
/// goes on right where the one before it ends, on its baseline in its size and in its box (a
/// run cut at a link's edge or a change of style), moves with it, so other text that shares
/// the row is never put in between. Where it goes on counts from its first glyph, white space
/// too: a run cut at a change of style may start with a word space. A run parted by padding
/// (white space wider than a piece gap, a value padded to its place) starts a chain of its
/// own: a label drawn in that white space stands between the two in the order.
fn chain_heads(frags: &[Frag]) -> Vec<usize> {
    let mut head: Vec<usize> = Vec::with_capacity(frags.len());
    for (i, f) in frags.iter().enumerate() {
        let joins = i > 0 && {
            let p = &frags[i - 1];
            let size = p.size.max(f.size);
            p.region == f.region
                && (f.y - p.y).abs() <= 0.1 * size
                && (f.size - p.size).abs() <= 0.05 * size
                && (f.pen0 - p.pen).abs() <= 0.1 * size
                && !(p.padded && gap(p.free, p.padded, f) > PIECE_GAP * size)
        };
        head.push(if joins { head[i - 1] } else { i });
    }
    head
}

/// Rows of fragments that share a baseline (by vertical overlap), top to bottom, each split
/// into pieces at wide gaps. Fragments drawn twice in one place are dropped.
#[cfg(test)]
fn pieces(frags: &[Frag]) -> Vec<Piece> {
    let all: Vec<usize> = (0..frags.len()).collect();
    pieces_in(frags, &all, &chain_heads(frags), 0).0
}

/// [`pieces`] of the fragments `ids`, rows numbered from `base`, with the number of rows.
fn pieces_in(frags: &[Frag], ids: &[usize], head: &[usize], base: usize) -> (Vec<Piece>, usize) {
    let mut order: Vec<usize> = ids.to_vec();
    // The fragments with no place come last, in the order they were given (a stable sort).
    let by_place = |order: &mut Vec<usize>, y: &dyn Fn(usize) -> f32| {
        order.sort_by(|&a, &b| {
            placeless(&frags[a])
                .cmp(&placeless(&frags[b]))
                .then_with(|| {
                    if placeless(&frags[a]) {
                        std::cmp::Ordering::Equal
                    } else {
                        y(b).total_cmp(&y(a))
                            .then(frags[a].x.total_cmp(&frags[b].x))
                    }
                })
        });
    };
    by_place(&mut order, &|i| frags[i].y);
    // A raised marker stands in the row of the word it is raised after: it is sorted at that
    // word's baseline and weighed by that word's height.
    let host = raised_hosts(frags, &order);
    let stand = |i: usize| host.get(&i).copied().unwrap_or(i);
    if !host.is_empty() {
        by_place(&mut order, &|i| frags[stand(i)].y);
    }
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut core = (0.0f32, 0.0f32);
    for i in order {
        if placeless(&frags[i]) {
            // All of them stand in one row of their own, in the order given.
            match rows.last_mut() {
                Some(row) if placeless(&frags[row[0]]) => row.push(i),
                _ => rows.push(vec![i]),
            }
            continue;
        }
        let (lo, hi) = extent(&frags[stand(i)]);
        if let Some(row) = rows.last_mut() {
            let overlap = hi.min(core.1) - lo.max(core.0);
            let smaller = (hi - lo).min(core.1 - core.0).max(0.01);
            if overlap / smaller >= 0.5 {
                row.push(i);
                continue;
            }
        }
        rows.push(vec![i]);
        core = (lo, hi);
    }
    let count = rows.len();
    let mut out = Vec::new();
    for (r, mut row) in rows.into_iter().enumerate() {
        if !placeless(&frags[row[0]]) {
            row.sort_by(|&a, &b| frags[a].x.total_cmp(&frags[b].x));
        }
        // The same text drawn again on top of itself (a fake bold) is read once: in x order
        // its copies stand next to each other.
        // A copy cut at its start or its end (drawn under a clip, or only its tail drawn
        // again) is the same text: the whole is kept, wherever it comes in x order.
        let mut kept: Vec<usize> = Vec::with_capacity(row.len());
        for i in row {
            let from = kept.len().saturating_sub(TWIN_LOOK);
            if let Some(k) = (from..kept.len()).find(|&k| copy_of(&frags[kept[k]], &frags[i])) {
                // Of two whole copies the one that the tags name stays.
                let first = &frags[kept[k]];
                let named = first.mcid.is_none() && frags[i].mcid.is_some();
                if named && first.text.trim() == frags[i].text.trim() {
                    kept[k] = i;
                }
                continue;
            }
            // Every cut copy kept before the whole goes (a head and a tail both drawn first).
            // Only the last few are looked at, so the work stays linear in the row.
            let mut tail = kept.split_off(from);
            tail.retain(|&j| !copy_of(&frags[i], &frags[j]));
            kept.extend(tail);
            kept.push(i);
        }
        kept.sort_by(|&a, &b| {
            frags[head[a]]
                .x
                .total_cmp(&frags[head[b]].x)
                .then(head[a].cmp(&head[b]))
                .then(a.cmp(&b))
        });
        let mut piece: Option<Piece> = None;
        // How the ink of the open piece reads so far.
        let mut reading: Option<cut::Reading> = None;
        for i in kept {
            let f = &frags[i];
            let (lo, hi) = extent(f);
            if let Some(p) = piece.as_mut() {
                if gap(p.free, p.padded, f) <= PIECE_GAP * f.size.max(p.size) {
                    // A piece stands where its ink stands: a string of white space under the
                    // text (a field a print run blanks before it writes the value) or after
                    // it does not widen it, and white space before it does not give it its
                    // baseline.
                    if f.inked && !p.inked {
                        (p.x0, p.x1, p.ink1) = (f.x, f.pen.max(f.x), f.end.max(f.x));
                        p.y = f.y;
                    } else if f.inked {
                        p.x1 = p.x1.max(f.pen);
                        p.ink1 = p.ink1.max(f.end);
                    } else if !p.inked {
                        p.x1 = p.x1.max(f.pen);
                        p.ink1 = p.x1;
                    }
                    if f.inked {
                        (p.free, p.padded) = (f.free, f.padded);
                    } else if !p.padded {
                        (p.free, p.padded) = (f.free, true);
                    }
                    p.y0 = p.y0.min(lo);
                    p.y1 = p.y1.max(hi);
                    p.size = p.size.max(f.size);
                    p.chars += f.chars;
                    if f.inked {
                        p.bold = f.bold && (p.bold || !p.inked);
                        p.colon = f.text.trim_end().ends_with(':');
                        // The piece reads the same in one fragment and in several, by
                        // the reading the engine's own pieces have: a currency and its
                        // figures in two fragments are an amount, a number goes on with
                        // its digits.
                        let value = reads_as_value(&f.text);
                        let r = reading.map_or(cut::Reading::of(&f.text, value), |r| {
                            r.goes_on(&f.text, value)
                        });
                        (p.value, p.number, p.date) = (r.value, r.number, r.date());
                        reading = Some(r);
                    }
                    p.inked |= f.inked;
                    p.frags.push(i);
                    continue;
                }
                out.push(piece.take().expect("a piece"));
            }
            reading = f
                .inked
                .then(|| cut::Reading::of(&f.text, reads_as_value(&f.text)));
            piece = Some(Piece {
                row: base + r,
                x0: f.x,
                x1: f.pen.max(f.x),
                ink1: if f.inked { f.end } else { f.pen }.max(f.x),
                free: f.free,
                padded: f.padded,
                y0: lo,
                y1: hi,
                y: f.y,
                size: f.size,
                chars: f.chars,
                frags: vec![i],
                stand: None,
                rows: 1,
                inked: f.inked,
                bold: f.inked && f.bold,
                colon: f.inked && f.text.trim_end().ends_with(':'),
                value: f.inked && reads_as_value(&f.text),
                date: reading.is_some_and(cut::Reading::date),
                number: f.inked.then(|| cut::whole_number(&f.text)).flatten(),
            });
        }
        out.extend(piece);
    }
    (out, count)
}

/// The most a raised marker's baseline stands over the baseline of the word it follows, as a
/// share of that word's size: the top of the word's height in [`extent`] (three quarters of
/// the size over the baseline). A small number whose baseline stands higher than the top of
/// the word under it is set over that word, a line of its own, not raised after it.
pub(crate) const RAISED_TOP: f32 = 0.75;

/// The smallest share of its word's size a raised marker is set in: a footnote number at 0.4
/// of a 10 point word is 4 points, about the least print shows as a number. It bounds where the
/// word of a marker is looked for: within [`layoutregions::line::TOUCH`] of the word's size,
/// so within `TOUCH / RAISED_SMALLEST` of the marker's own size. A smaller run keeps the row
/// its height gives it.
pub(crate) const RAISED_SMALLEST: f32 = 0.4;

/// The most words a marker is weighed against: the words whose ink ends within its reach,
/// nearest first. Words of other lines end there too when a page sets its labels flush right,
/// one a line, and a page holds fewer lines than this at any size that is read. It bounds the
/// work of a page of many small runs (a grid of digits) to a fixed number of looks for each.
pub(crate) const HOST_LOOKS: usize = 128;

/// The word each raised marker among the fragments `ids` is raised after (see
/// [`raised_after`]), by fragment: of the words whose ink ends near where the marker starts
/// (by the marker's own size, see [`RAISED_SMALLEST`]), the one whose end is nearest. A
/// footnote number set high enough that its height overlaps its word's by less than half (a
/// number of 0.6 of the size raised more than 0.6 of it) would else be a row of its own, read
/// before its word, or join the row of a larger text beside its word (a value in a box right of
/// a label) and stand apart from its word. Where the file draws the marker (right after its
/// word, or elsewhere) does not matter.
fn raised_hosts(frags: &[Frag], ids: &[usize]) -> std::collections::HashMap<usize, usize> {
    use layoutregions::extract::pairs::marker_text;
    let mut host = std::collections::HashMap::new();
    let candidate = |f: &Frag| !placeless(f) && f.inked && marker_text(&f.text);
    if !ids.iter().any(|&i| candidate(&frags[i])) {
        return host;
    }
    let mut ends: Vec<(f32, usize)> = ids
        .iter()
        .filter(|&&i| !placeless(&frags[i]) && frags[i].inked)
        .map(|&i| (frags[i].end, i))
        .collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    crate::work::add(ends.len() as u64 * (usize::BITS - ends.len().leading_zeros()) as u64);
    for &m in ids {
        let f = &frags[m];
        if !candidate(f) {
            continue;
        }
        let reach = layoutregions::line::TOUCH * f.size / RAISED_SMALLEST;
        let from = ends.partition_point(|e| e.0 < f.x - reach);
        let to = ends.partition_point(|e| e.0 <= f.x + reach);
        // Nearest end first, out from where the marker starts.
        let at = ends[from..to].partition_point(|e| e.0 < f.x) + from;
        let (mut left, mut right) = (at, at);
        let mut best: Option<(f32, usize)> = None;
        let mut looks = 0;
        while looks < HOST_LOOKS && (left > from || right < to) {
            let take_left =
                right >= to || (left > from && f.x - ends[left - 1].0 <= ends[right].0 - f.x);
            let (end, w) = if take_left {
                left -= 1;
                ends[left]
            } else {
                right += 1;
                ends[right - 1]
            };
            looks += 1;
            let g = &frags[w];
            if w != m && f.size >= RAISED_SMALLEST * g.size && raised_after(f, g) {
                let d = (f.x - end).abs();
                if best.is_none_or(|(e, _)| d < e) {
                    best = Some((d, w));
                }
            }
        }
        crate::work::add(looks as u64 + 1);
        if let Some((_, w)) = best {
            host.insert(m, w);
        }
    }
    host
}

/// Whether the fragment `m` is a raised marker of the word that `w` ends with: its text reads
/// as a marker and its place is raised against `w` (the engine's test,
/// [`layoutregions::extract::pairs::raised_place`]), its baseline under the top of `w` (see
/// [`RAISED_TOP`]), and it starts where the ink of `w` ends, closer than a space
/// ([`layoutregions::line::TOUCH`] of the size of `w`, either way).
fn raised_after(m: &Frag, w: &Frag) -> bool {
    use layoutregions::extract::pairs::{marker_text, raised_place};
    !placeless(m)
        && !placeless(w)
        && m.inked
        && w.inked
        && m.region == w.region
        && marker_text(&m.text)
        && raised_place(m.size, m.y, w.size, w.y)
        && m.y - w.y <= RAISED_TOP * w.size
        && m.x > w.x
        && (m.x - w.end).abs() <= layoutregions::line::TOUCH * w.size
}

/// Pieces in reading order, and where the second side of a column gutter starts.
#[derive(Debug, Default)]
struct Order {
    ids: Vec<usize>,
    /// The places in `ids`, ascending, where a piece starts a line even when it shares the
    /// row of the piece before it (see `Cut::sides` and `Cut::breaks`): the right side of a
    /// gutter of a lone row (a title beside the first line of a field list), a piece that
    /// went to a side with the ink of its row.
    sides: Vec<usize>,
    /// The places where the words fit two orders (see `Cut::ties`), and those where columns
    /// are read on past a rule (see `Cut::joined`).
    ties: usize,
    joined: usize,
}

impl Order {
    /// Whether the piece at place `k` starts the side of a gutter.
    fn starts_side(&self, k: usize) -> bool {
        self.sides.binary_search(&k).is_ok()
    }

    /// Puts `other` (an order of its own) at the end, its places of sides moved along.
    fn append(&mut self, other: Order) {
        let at = self.ids.len();
        self.sides.extend(other.sides.iter().map(|k| k + at));
        self.ids.extend(other.ids);
        self.ties += other.ties;
        self.joined += other.joined;
    }
}

/// Whether the text of a fragment reads as an amount or a date (see
/// [`cut::reads_as_value`]). A separator a drawn mark puts between two digits (the decimal
/// mark of a boxed amount, the dots of a boxed date: [`crate::marks::SEP`]) is a sign of the
/// value as a typed one is; a mark that is not read as a separator is none.
fn reads_as_value(text: &str) -> bool {
    if text.contains(crate::marks::SEP) {
        cut::reads_as_value(&text.replace(crate::marks::SEP, "."))
    } else {
        cut::reads_as_value(text)
    }
}

/// The piece as the cut sees it.
fn cut_piece(frags: &[Frag], p: &Piece) -> cut::Piece {
    let mut end = f32::MAX;
    let wording = cut::Wording::of(p.frags.iter().map(|&i| {
        let f = &frags[i];
        let apart = f.x - end > WORD_GAP * f.size;
        end = f.end;
        (f.text.as_str(), apart)
    }));
    let told = p
        .frags
        .iter()
        .map(|&i| &frags[i])
        .filter(|f| f.inked)
        .try_fold((u32::MAX, 0), |(lo, hi), f| {
            f.told.map(|t| (t.min(lo), t.max(hi)))
        })
        .filter(|t| t.0 <= t.1);
    cut::Piece {
        bounds: Bounds {
            x0: p.x0,
            y0: p.y0,
            x1: p.x1,
            y1: p.y1,
        },
        line: p.row as u32,
        baseline: p.y,
        size: p.size,
        bold: p.bold,
        inked: p.inked,
        chars: p.chars,
        // The text pass counts its regions in pieces.
        runs: 1,
        colon: p.colon,
        value: p.value,
        date: p.date,
        number: p.number,
        wording,
        told,
        boxed: p.stand,
        rows: p.rows,
        trail: (p.x1 - p.ink1).max(0.0),
    }
}

/// No rules on the page.
const NO_RULES: cut::Ruled<'static> = cut::Ruled {
    rules: &[],
    joined: &[],
    joints: &[],
};

/// The pieces `ids` of `pieces` in reading order: columns one after the other, with the
/// pieces that cross the gutter (titles, notes across the columns) splitting the columns into
/// bands. The cut itself is the engine's ([`cut::xy_cut`]).
fn reading_order(frags: &[Frag], pieces: &[Piece], ids: &[usize], rules: &cut::Ruled<'_>) -> Order {
    let cutting: Vec<cut::Piece> = ids.iter().map(|&i| cut_piece(frags, &pieces[i])).collect();
    // The text pass orders a page before the layout has a budget at hand; of the limits the
    // cut reads only `max_cut_depth`, which `rezzer_layout::pdf::engine_limits` keeps at its
    // default for every budget, so the defaults are the read's limits here too.
    // The rules are sorted by height (see `runs_in`), and a page with boxes is cut once for
    // each box: each cut gets the rules at its own heights.
    let rules = &cut::Ruled {
        rules: cut::at_heights(rules.rules, &cutting),
        joined: cut::at_heights(rules.joined, &cutting),
        joints: rules.joints,
    };
    let mut found = cut::xy_cut_ruled(&cutting, rules, &Limits::default(), &|| false);
    // A piece far right of a name over its address is no part of the address.
    let text = |k: usize| {
        let words: Vec<&str> = pieces[ids[k]]
            .frags
            .iter()
            .map(|&f| frags[f].text.trim())
            .filter(|t| !t.is_empty())
            .collect();
        words.join(" ")
    };
    cut::part_far_pieces(&mut found, &cutting, &text);
    let mut out = Order {
        ids: Vec::with_capacity(ids.len()),
        sides: Vec::new(),
        ties: found.ties,
        joined: found.joined,
    };
    for (g, group) in found.groups.iter().enumerate() {
        if found.sides.binary_search(&g).is_ok() {
            out.sides.push(out.ids.len());
        }
        // A piece that is a line of its own: it starts a line, and so does the piece after
        // it.
        for (at, k) in group.iter().enumerate() {
            if found.breaks.binary_search(k).is_ok() {
                out.sides
                    .extend([out.ids.len() + at, out.ids.len() + at + 1]);
            }
        }
        out.ids.extend(group.iter().map(|&k| ids[k]));
    }
    out.sides.sort_unstable();
    out.sides.dedup();
    out
}

/// Lines of fragments in reading order, as lists of fragment indices.
#[cfg(test)]
fn lines_of(frags: &[Frag], columns: bool) -> Vec<Vec<usize>> {
    lines_in(frags, columns, &[], &NO_RULES).0
}

/// Lines of fragments in reading order, as lists of fragment indices. A fragment tagged with
/// one of `boxes` (in the frame of the fragments) is read with the rest of its box: the box
/// stands as one piece among the others, ordered as they are, and its text is read whole
/// where it stands. With the lines come the numbers of the places where their words fit two
/// orders and where columns are read on past a rule (see `Cut::ties` and `Cut::joined`).
fn lines_in(
    frags: &[Frag],
    columns: bool,
    boxes: &[[f32; 4]],
    rules: &cut::Ruled<'_>,
) -> (Vec<Vec<usize>>, (usize, usize)) {
    let head = chain_heads(frags);
    let boxed = columns && frags.iter().any(|f| f.region.is_some());
    let order: Order;
    let ps: Vec<Piece>;
    if !boxed {
        let all: Vec<usize> = (0..frags.len()).collect();
        ps = pieces_in(frags, &all, &head, 0).0;
        order = if columns {
            reading_order(frags, &ps, &(0..ps.len()).collect::<Vec<_>>(), rules)
        } else {
            let mut o: Vec<usize> = (0..ps.len()).collect();
            o.sort_by(|&a, &b| {
                ps[a]
                    .row
                    .cmp(&ps[b].row)
                    .then(ps[a].x0.total_cmp(&ps[b].x0))
            });
            Order {
                ids: o,
                sides: Vec::new(),
                ties: 0,
                joined: 0,
            }
        };
    } else {
        (ps, order) = boxed_order(frags, &head, boxes, rules);
    }
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut last_row = None;
    for (k, &i) in order.ids.iter().enumerate() {
        let p = &ps[i];
        // Two pieces of a row on the two sides of a gutter are two lines.
        if last_row == Some(p.row)
            && !order.starts_side(k)
            && let Some(l) = lines.last_mut()
        {
            l.extend(p.frags.iter().copied());
        } else {
            lines.push(p.frags.clone());
        }
        last_row = Some(p.row);
    }
    (lines, (order.ties, order.joined))
}

/// The pieces of a page with drawn boxes, and their reading order. The pieces outside any
/// box and one stand-in piece for each box (its extent, its characters summed) are ordered as
/// a page without boxes is; each stand-in is then replaced by the pieces of its box in their
/// own reading order. Rows never join fragments of different boxes.
fn boxed_order(
    frags: &[Frag],
    head: &[usize],
    boxes: &[[f32; 4]],
    rules: &cut::Ruled<'_>,
) -> (Vec<Piece>, Order) {
    // Free text first, then the fragments of each box, in the order the boxes are first met.
    let mut group_of: Vec<Option<usize>> = vec![None; boxes.len()];
    let mut groups: Vec<(u32, Vec<usize>)> = Vec::new();
    let mut free: Vec<usize> = Vec::new();
    for (i, f) in frags.iter().enumerate() {
        match f.region.filter(|&b| (b as usize) < boxes.len()) {
            Some(b) => {
                let g = *group_of[b as usize].get_or_insert_with(|| {
                    groups.push((b, Vec::new()));
                    groups.len() - 1
                });
                groups[g].1.push(i);
            }
            None => free.push(i),
        }
    }
    let (mut ps, free_rows) = pieces_in(frags, &free, head, 0);
    // The rows of the free text, top to bottom: their baselines and vertical extents.
    let mut bands: Vec<(f32, f32, f32)> = vec![(f32::MAX, f32::MAX, f32::MIN); free_rows];
    for p in &ps {
        let b = &mut bands[p.row];
        if b.0 == f32::MAX {
            b.0 = p.y;
        }
        b.1 = b.1.min(p.y0);
        b.2 = b.2.max(p.y1);
    }
    // The pieces of each box, rows numbered after all others for now; and its stand-in.
    let mut inner: Vec<std::ops::Range<usize>> = Vec::with_capacity(groups.len());
    let mut stands: Vec<Piece> = Vec::with_capacity(groups.len());
    let mut next = free_rows;
    for (g, (b, ids)) in groups.iter().enumerate() {
        let (list, rows) = pieces_in(frags, ids, head, next);
        let at = ps.len();
        let first = list.iter().filter(|p| p.row == next).collect::<Vec<_>>();
        let (lo, hi) = first.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p.y0), hi.max(p.y1))
        });
        let y = first.first().map_or(0.0, |p| p.y);
        let mut sizes: Vec<f32> = list.iter().map(|p| p.size).collect();
        sizes.sort_by(f32::total_cmp);
        let bx = boxes[*b as usize];
        stands.push(Piece {
            row: 0,
            x0: bx[0],
            x1: bx[2],
            ink1: bx[2],
            free: bx[2],
            padded: false,
            // The first row's extent decides which row the stand-in shares; the box's own
            // extent is set once rows are numbered.
            y0: lo,
            y1: hi,
            y,
            size: sizes.get(sizes.len() / 2).copied().unwrap_or(1.0),
            chars: list.iter().map(|p| p.chars).sum(),
            frags: Vec::new(),
            stand: Some(g),
            rows,
            inked: true,
            bold: false,
            colon: false,
            // A box of one row whose pieces all read as values stands in for a value: the
            // digits of an amount or a date set one by one in the boxes of a field.
            value: rows == 1
                && list.iter().any(|p| p.inked)
                && list
                    .iter()
                    .filter(|p| p.inked)
                    .all(|p| p.value || p.number.is_some()),
            // The digits of a box are not read as one text here: no date is known.
            date: false,
            number: None,
        });
        ps.extend(list);
        inner.push(at..ps.len());
        next += rows;
    }
    // Rows of free text and stand-ins, top to bottom: a stand-in shares the row of free text
    // (or of another stand-in) its first row overlaps by half, else it has a row of its own.
    // Free rows keep their order.
    let shares = |a: (f32, f32), b: (f32, f32)| {
        let overlap = a.1.min(b.1) - a.0.max(b.0);
        let smaller = (a.1 - a.0).min(b.1 - b.0).max(0.01);
        overlap / smaller >= 0.5
    };
    let mut by_y: Vec<usize> = (0..stands.len()).collect();
    by_y.sort_by(|&a, &b| stands[b].y.total_cmp(&stands[a].y));
    // Each stand-in's place: after how many free rows, and the free row it shares if any.
    let mut place: Vec<(usize, Option<usize>)> = vec![(0, None); stands.len()];
    for &k in &by_y {
        let st = &stands[k];
        let at = bands.partition_point(|b| b.0 > st.y);
        let shared = [at.checked_sub(1), Some(at)]
            .into_iter()
            .flatten()
            .find(|&r| r < bands.len() && shares((bands[r].1, bands[r].2), (st.y0, st.y1)));
        place[k] = (at, shared);
    }
    // Number the rows: free rows in order, with the stand-ins that have rows of their own
    // put in before the free row they stand above.
    let mut row_of_free: Vec<usize> = Vec::with_capacity(free_rows);
    let mut stand_row: Vec<usize> = vec![0; stands.len()];
    let mut own: Vec<usize> = by_y
        .iter()
        .copied()
        .filter(|&k| place[k].1.is_none())
        .collect();
    own.sort_by(|&a, &b| {
        place[a]
            .0
            .cmp(&place[b].0)
            .then(stands[b].y.total_cmp(&stands[a].y))
    });
    let mut n = 0usize;
    let mut o = 0usize;
    // The band of the last row given out to a stand-in of its own, to let the next one share it.
    let mut last_own: Option<(usize, f32, f32)> = None;
    for r in 0..=free_rows {
        while o < own.len() && place[own[o]].0 == r {
            let st = &stands[own[o]];
            match last_own {
                Some((row, lo, hi)) if shares((lo, hi), (st.y0, st.y1)) => {
                    stand_row[own[o]] = row;
                }
                _ => {
                    stand_row[own[o]] = n;
                    last_own = Some((n, st.y0, st.y1));
                    n += 1;
                }
            }
            o += 1;
        }
        if r < free_rows {
            row_of_free.push(n);
            last_own = None;
            n += 1;
        }
    }
    for (k, pl) in place.iter().enumerate() {
        if let Some(r) = pl.1 {
            stand_row[k] = row_of_free[r];
        }
    }
    let base = n;
    let free_end = inner.first().map_or(ps.len(), |r| r.start);
    for p in &mut ps[..free_end] {
        p.row = row_of_free[p.row];
    }
    for (k, range) in inner.iter().enumerate() {
        let one_row = stands[k].rows == 1;
        for p in &mut ps[range.clone()] {
            // A box of one row reads in the row it shares: its text stays on that line.
            p.row = if one_row {
                stand_row[k]
            } else {
                base + p.row - free_rows
            };
        }
    }
    let first_stand = ps.len();
    for (k, mut st) in stands.into_iter().enumerate() {
        let bx = boxes[groups[k].0 as usize];
        (st.row, st.y0, st.y1) = (stand_row[k], bx[1], bx[3]);
        ps.push(st);
    }
    let top: Vec<usize> = (0..free_end.min(first_stand))
        .chain(first_stand..ps.len())
        .collect();
    let out = reading_order(frags, &ps, &top, rules);
    let mut order = Order {
        ids: Vec::with_capacity(ps.len()),
        sides: Vec::new(),
        ties: out.ties,
        joined: out.joined,
    };
    for (k, &id) in out.ids.iter().enumerate() {
        if out.starts_side(k) {
            order.sides.push(order.ids.len());
        }
        match ps[id].stand {
            Some(g) => {
                let members: Vec<usize> = inner[g].clone().collect();
                order.append(reading_order(frags, &ps, &members, rules));
            }
            None => order.ids.push(id),
        }
    }
    (ps, order)
}

/// The fragments of a line from the first one with ink on: runs of white space only before
/// it are padding, not text. A line without ink stays whole. The padding inside the first
/// fragment with ink is trimmed in [`line_runs`].
fn from_first_ink<'a>(frags: &[Frag], ids: &'a [usize]) -> &'a [usize] {
    let first = ids.iter().position(|&i| frags[i].inked).unwrap_or(0);
    &ids[first..]
}

/// The runs of one line, numbered `line`. A run that starts a new word gets a leading space;
/// white space at the start of the line is dropped; a line with right-to-left text becomes
/// one run in logical order. A run's link is the one of `links` its glyphs lie in.
fn line_runs(page: u32, frags: &[Frag], ids: &[usize], line: u32, links: &[Link]) -> Vec<Run> {
    let n = ids.len();
    // For each fragment: the part of its text that is kept, whether its padding is written as
    // one space after it, and whether a space is put in before it.
    let mut keep: Vec<(usize, usize)> = ids.iter().map(|&i| (0, frags[i].text.len())).collect();
    let mut pad_after = vec![false; n];
    let mut spaced = vec![false; n];
    // White space at the start of a line (a value padded into its place) is not text: the
    // line starts at its first ink (see [`from_first_ink`]).
    if let Some(&first) = ids.first()
        && frags[first].inked
    {
        let t = &frags[first].text;
        keep[0].0 = t.len() - t.trim_start_matches(is_pad).len();
    }
    let rtl = ids.iter().any(|&i| frags[i].text.chars().any(is_rtl));
    for pos in 1..n {
        let (p, f) = (&frags[ids[pos - 1]], &frags[ids[pos]]);
        // White space that opens a piece gap is padding: it is written as one space.
        if gap(p.free, p.padded, f) > PIECE_GAP * f.size.max(p.size) {
            let lead = f.text.len() - f.text.trim_start_matches(is_pad).len();
            let trail = p.text.trim_end_matches(is_pad).len().max(keep[pos - 1].0);
            if lead > 0 || trail < keep[pos - 1].1 {
                keep[pos - 1].1 = trail.min(keep[pos - 1].1);
                pad_after[pos - 1] = true;
                keep[pos].0 = lead;
            }
        }
        let glued = pad_after[pos - 1]
            || p.text.ends_with(char::is_whitespace)
            || f.text[keep[pos].0..].starts_with(char::is_whitespace);
        // A gap after the run before is a word space. So is a run that stands wholly left of
        // where the run before starts: a run that moves with the chain of the run before it
        // (cut at a change of style or a link's edge, see [`chain_heads`]) is put before text
        // drawn over it, and that text goes on after it, never as one word with it. A run
        // parted by padding starts a chain of its own and stands in its place. A run over the
        // start of the run before (an accent drawn on its own over a first letter) joins it. A
        // line with right-to-left text keeps its visual order here, so only the gap counts
        // there.
        let size = f.size.max(p.size);
        let before = f.x < p.x && f.end <= p.x + WORD_GAP * size;
        if !glued && (f.x - p.end > WORD_GAP * size || (!rtl && before)) {
            spaced[pos] = true;
        }
    }
    // Padding at the end of a line (a label whose value is empty) opens a gap to nothing: it
    // is dropped. One space there stays as drawn.
    if let Some(&last) = ids.last() {
        let t = &frags[last].text;
        let (a, b) = keep[n - 1];
        let kept = t[..b].trim_end_matches(is_pad).len().max(a);
        if t[kept..b].chars().count() > 1 {
            keep[n - 1].1 = kept;
        }
    }
    let uri = |f: &Frag| {
        f.link
            .and_then(|k| links.get(k as usize))
            .map(|(_, u)| u.clone())
    };
    let run_of = |f: &Frag, text: String| Run {
        page,
        text,
        x: f.x,
        y: f.y,
        w: (f.end - f.x).max(0.0),
        h: f.size,
        size: f.size,
        bold: f.bold,
        italic: f.italic,
        family: f.family,
        mcid: crate::layout::kept_mcid(f.mcid),
        uri: uri(f),
        line,
        off_axis: false,
        note: false,
        gaps: Gaps::default(),
    };
    if !rtl {
        return (0..n)
            .map(|pos| {
                let f = &frags[ids[pos]];
                let (a, b) = keep[pos];
                let mut text = String::with_capacity(b.saturating_sub(a) + 2);
                if spaced[pos] {
                    text.push(' ');
                }
                text.push_str(&f.text[a..b.max(a)]);
                if pad_after[pos] {
                    text.push(' ');
                }
                // The gaps inside the kept text, by the words before each.
                let kept = &f.text[a..b.max(a)];
                let gaps = Gaps::new(
                    f.gaps
                        .iter()
                        .filter(|g| (g.0 as usize) > a && (g.0 as usize) < b)
                        .map(|&(at, from, to)| Gap {
                            words: kept[..at as usize - a].split_whitespace().count() as u32,
                            from,
                            to,
                        })
                        .collect(),
                );
                Run {
                    gaps,
                    ..run_of(f, text)
                }
            })
            .collect();
    }
    // The glyphs stand in visual order. Reordering a visual line by the bidi rules gives the
    // logical order back; the text of one glyph (a ligature mapped to several characters)
    // moves as a whole. Each unit keeps the fragment it comes from, so the runs of the line
    // are cut where its link changes, in logical order.
    let mut units: Vec<(&str, usize)> = Vec::new();
    for pos in 0..n {
        let f = &frags[ids[pos]];
        let (a, b) = keep[pos];
        if spaced[pos] {
            units.push((" ", pos));
        }
        let mut starts: Vec<usize> = f.units.iter().map(|&u| u as usize).collect();
        starts.push(f.text.len());
        for w in starts.windows(2) {
            let (u0, u1) = (w[0].max(a), w[1].min(b));
            if u1 > u0 {
                units.push((&f.text[u0..u1], pos));
            }
        }
        if pad_after[pos] {
            units.push((" ", pos));
        }
    }
    let texts: Vec<&str> = units.iter().map(|u| u.0).collect();
    let mut out: Vec<Run> = Vec::new();
    // The fragments of the run being built, for its extent.
    let mut span: (f32, f32) = (f32::MAX, f32::MIN);
    for k in logical_indices(&texts) {
        let (t, pos) = units[k];
        let f = &frags[ids[pos]];
        match out.last_mut() {
            Some(r) if r.uri.as_ref().map(Rc::as_ptr) == uri(f).as_ref().map(Rc::as_ptr) => {
                r.text.push_str(t);
            }
            _ => {
                if let Some(r) = out.last_mut() {
                    (r.x, r.w) = (span.0, span.1 - span.0);
                }
                span = (f32::MAX, f32::MIN);
                out.push(run_of(f, t.to_string()));
            }
        }
        span = (span.0.min(f.x), span.1.max(f.end));
    }
    if let Some(r) = out.last_mut() {
        (r.x, r.w) = (span.0, span.1 - span.0);
    }
    out
}

/// The units of a visual line in logical order. In the bidi algorithm each unit stands for
/// its first strongly directed character; a unit with text of both directions is already in
/// logical order inside and stands for a space, taking the direction around it.
#[cfg(test)]
fn logical_order(units: &[&str]) -> String {
    logical_indices(units)
        .into_iter()
        .filter_map(|i| units.get(i).copied())
        .collect()
}

/// The indices of `units`, a visual line, in logical order (see [`logical_order`]).
fn logical_indices(units: &[&str]) -> Vec<usize> {
    let stand_in: String = units
        .iter()
        .map(|u| {
            let rtl = u.chars().any(is_rtl);
            let ltr = u.chars().any(|c| bidi_class(c) == BidiClass::L);
            if rtl && ltr {
                return ' ';
            }
            u.chars()
                .find(|&c| matches!(bidi_class(c), BidiClass::L | BidiClass::R | BidiClass::AL))
                .or_else(|| u.chars().next())
                .unwrap_or(' ')
        })
        .collect();
    let rtl = stand_in.chars().filter(|&c| is_rtl(c)).count();
    let ltr = stand_in
        .chars()
        .filter(|&c| bidi_class(c) == BidiClass::L)
        .count();
    let level = if rtl > ltr {
        Level::rtl()
    } else {
        Level::ltr()
    };
    let info = ParagraphBidiInfo::new(&stand_in, Some(level));
    let levels = info.reordered_levels_per_char(0..stand_in.len());
    ParagraphBidiInfo::reorder_visual(&levels)
        .into_iter()
        .filter(|&i| i < units.len())
        .collect()
}

/// Of the word gaps of the runs `sparse` of `runs` (runs with gaps that no rule crosses and
/// that stand on no line with a sentence gap), keeps those that end where two other runs of
/// the page or more start, within the share of the text size a label and its value are cut
/// by (`layoutregions::extract::table::grid::VALUE_EDGE`): a word that starts at the left
/// edge of a column of other lines may be a value a word space after its label, and the cut,
/// which asks for two values at that edge, needs the place of that word from the glyphs.
/// Every other gap of these runs is dropped, as before: the kept text of a file stays
/// bounded by its runs, and no reader of gaps sees more of them than the cut asks for.
fn keep_gaps_at_starts(runs: &mut [Run], sparse: &[usize]) {
    if sparse.is_empty() {
        return;
    }
    let mut starts: Vec<f32> = runs
        .iter()
        .filter(|r| !r.text.trim().is_empty())
        .map(|r| r.x)
        .collect();
    starts.sort_by(f32::total_cmp);
    crate::work::add((runs.len() + sparse.len()) as u64);
    for &i in sparse {
        let tol = layoutregions::extract::table::grid::VALUE_EDGE * runs[i].size.max(1.0);
        let kept: Vec<Gap> = runs[i]
            .gaps
            .iter()
            .copied()
            .filter(|g| {
                let k = starts.partition_point(|x| *x < g.to - tol);
                starts.get(k + 1).is_some_and(|x| *x <= g.to + tol)
            })
            .collect();
        crate::work::add(runs[i].gaps.len() as u64);
        runs[i].gaps = Gaps::new(kept);
    }
}

/// Vertical writing: one run per column, glyphs top to bottom, columns from right to left.
fn vertical_runs(
    page: u32,
    glyphs: &[Gl],
    text: &Texts<'_>,
    turn: Turn,
    first_line: u32,
) -> Vec<Run> {
    let mut cols: Vec<(Run, f32)> = Vec::new();
    for g in glyphs {
        let t = text.of(g);
        let size = g.size.max(0.1);
        let (x, y) = turn.apply(g.x, g.y);
        if let Some((c, bottom)) = cols.last_mut()
            && (x - c.x).abs() <= 0.5 * size
            && y <= *bottom + 0.1 * size
            && *bottom - y <= 2.0 * size
        {
            c.text.push_str(t);
            *bottom = y;
            c.h = c.h.max(size);
            continue;
        }
        cols.push((
            Run {
                page,
                text: t.to_string(),
                x,
                y,
                w: size,
                h: size,
                size,
                bold: g.bold,
                italic: g.italic,
                family: g.family,
                mcid: crate::layout::kept_mcid(g.mcid),
                uri: None,
                line: 0,
                off_axis: true,
                note: false,
                gaps: Gaps::default(),
            },
            y,
        ));
    }
    let mut runs: Vec<Run> = cols.into_iter().map(|(r, _)| r).collect();
    runs.sort_by(|a, b| b.x.total_cmp(&a.x).then(b.y.total_cmp(&a.y)));
    for (k, r) in runs.iter_mut().enumerate() {
        r.line = first_line + k as u32;
    }
    runs
}

/// Runs in reading order for one set of glyphs (visible or invisible), with the frame turn
/// used: the main text along +x first, then text in other directions, then vertical writing.
pub(crate) fn runs_of(
    page: u32,
    glyphs: &[Gl],
    text: &Texts<'_>,
    turn: Turn,
    links: &[Link],
) -> Vec<Run> {
    runs_in(page, glyphs, text, turn, links, &[], &[], &Told::new()).runs
}

/// The runs of a page in reading order, with what its order says of itself.
pub(crate) struct Ordered {
    pub runs: Vec<Run>,
    /// Why the drawn boxes were not used, when a bound kept them out.
    pub boxes_unused: Option<String>,
    /// The places of the main text where the words fit two orders (see `Cut::ties`), and
    /// those where columns are read on past a rule (see `Cut::joined`).
    pub ties: usize,
    pub joined: usize,
}

/// The place of the marked content ids of a page in the order the file's tags state. Empty
/// when the file states none.
pub(crate) type Told = HashMap<u32, u32>;

/// [`runs_of`], with the drawn boxes of the page (in the frame of the page box) as reading
/// regions for the main text: the text of a box is read whole. A run keeps its [`Gaps`] only
/// where an end or side of one of the page's drawn `rules` lies inside it along the main text:
/// only a column rule may cut a run. `told` is asked where only the words of two columns could
/// say how they go on past a rule.
#[allow(clippy::too_many_arguments)]
pub(crate) fn runs_in(
    page: u32,
    glyphs: &[Gl],
    text: &Texts<'_>,
    turn: Turn,
    links: &[Link],
    boxes: &[[f32; 4]],
    rules: &[Rule],
    told: &Told,
) -> Ordered {
    let mut main = Vec::with_capacity(glyphs.len());
    let mut vertical = Vec::new();
    let mut others: Vec<(Turn, Vec<Gl>)> = Vec::new();
    for g in glyphs {
        if g.vertical {
            vertical.push(*g);
            continue;
        }
        let (dx, dy) = turn.apply(g.dx, g.dy);
        match Turn::of(dx, dy) {
            Some(Turn::None) => main.push(*g),
            dir => {
                // Glyphs at an odd angle read in the frame of the nearest quarter turn.
                let t = dir.unwrap_or(if dx.abs() >= dy.abs() {
                    if dx >= 0.0 { Turn::None } else { Turn::Half }
                } else if dy >= 0.0 {
                    Turn::Up
                } else {
                    Turn::Down
                });
                if t == Turn::None {
                    main.push(*g);
                } else if let Some((_, list)) = others.iter_mut().find(|(d, _)| *d == t) {
                    list.push(*g);
                } else {
                    others.push((t, vec![*g]));
                }
            }
        }
    }
    let mut runs = Vec::with_capacity(main.len());
    let mut line = 0u32;
    let mut frags = fragments(&main, text, turn, turn);
    let turned: Vec<[f32; 4]> = boxes
        .iter()
        .map(|b| {
            let (a, c) = (turn.apply(b[0], b[1]), turn.apply(b[2], b[3]));
            [a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1)]
        })
        .collect();
    let mut columns: Vec<f32> = rules
        .iter()
        .flat_map(|r| [turn.apply(r.x0, r.y0).0, turn.apply(r.x1, r.y1).0])
        .collect();
    columns.sort_by(f32::total_cmp);
    // The rules in the frame of the main text: the flat ones (a rectangle's top and bottom
    // too), which part bands of columns, and the upright ones (a rectangle's sides too), which
    // make a joint of a flat rule the corner of a drawn grid. The engine sorts them, by the
    // rule it sorts its own by: a slanted stroke is neither.
    let (flat, uprights) = cut::flat_and_upright(rules.iter().map(|r| {
        let (a, b) = (turn.apply(r.x0, r.y0), turn.apply(r.x1, r.y1));
        ([a.0, a.1, b.0, b.1], r.kind.rect())
    }));
    // By height, once for the page: each cut of a part of it takes the rules at its own
    // heights (see `reading_order`). The cut sorts the same way and keeps the order of rules
    // at one height.
    let mut across = flat;
    across.sort_by(|a, b| a.at.total_cmp(&b.at));
    let unused = if turned.is_empty() {
        None
    } else {
        tag_regions(&mut frags, &turned).err()
    };
    // The rules drawn in pieces, joined, and their joints, which mark the columns of the
    // rows under such a rule: both are made once for the page.
    let (mut joined, joints) = cut::joined(&across, &uprights);
    joined.sort_by(|a, b| a.at.total_cmp(&b.at));
    crate::work::add((across.len() + joined.len()) as u64);
    let ruled = cut::Ruled {
        rules: &across,
        joined: &joined,
        joints: &joints,
    };
    // The runs no rule crosses that have word gaps: they keep only the gaps that end where
    // another run starts (see `keep_gaps_at_starts`).
    let mut sparse: Vec<usize> = Vec::new();
    // For each run, whether it holds a soft hyphen drawn with an advance: a line with
    // right-to-left text is no run for each fragment, and keeps its soft hyphens.
    let mut drawn: Vec<bool> = Vec::new();
    for f in &mut frags {
        f.told = f.mcid.and_then(|m| told.get(&m).copied());
    }
    let (lines, (ties, joined)) = lines_in(&frags, true, &turned, &ruled);
    for ids in lines {
        let ids = from_first_ink(&frags, &ids);
        let r = line_runs(page, &frags, ids, line, links);
        let rtl = ids.iter().any(|&i| frags[i].text.chars().any(is_rtl));
        drawn.extend((0..r.len()).map(|k| !rtl && frags[ids[k]].soft_drawn));
        // A line with a wide gap after a sentence end keeps its word gaps: they tell whether
        // it is justified prose (see `layoutregions::extract::table::grid::pieces_of`).
        let prose_gap = r.windows(2).any(|w| {
            w[1].x - (w[0].x + w[0].w)
                > layoutregions::extract::table::CELL_GAP * w[1].size.max(1.0)
                && w[0].text.trim_end().ends_with(['.', '?', '!'])
        });
        for (n, run) in r.iter().enumerate() {
            let k = columns.partition_point(|x| *x <= run.x);
            if !prose_gap
                && !columns.get(k).is_some_and(|x| *x < run.x + run.w)
                && !run.gaps.is_empty()
            {
                sparse.push(runs.len() + n);
            }
        }
        runs.extend(r);
        line += 1;
    }
    // The page knows no blocks yet: a soft hyphen at the end of its piece with ink after it
    // on the line is left to the block that joins its lines.
    crate::soft::drawn_hyphens(&mut runs, &drawn, &|_, _| None);
    keep_gaps_at_starts(&mut runs, &sparse);
    for (dir, list) in others {
        // Lines are found in the frame where this text reads along +x; the runs keep the
        // position of their first glyph in the page's frame.
        let frame = compose(turn, dir);
        let frags = fragments(&list, text, frame, turn);
        for ids in lines_in(&frags, false, &[], &NO_RULES).0 {
            let ids = from_first_ink(&frags, &ids);
            let mut r = line_runs(page, &frags, ids, line, links);
            for (run, &i) in r.iter_mut().zip(ids) {
                (run.x, run.y) = (frags[i].ox, frags[i].oy);
                run.off_axis = true;
                run.gaps = Gaps::default();
            }
            runs.extend(r);
            line += 1;
        }
    }
    runs.extend(vertical_runs(page, &vertical, text, turn, line));
    Ordered {
        runs,
        boxes_unused: unused,
        ties,
        joined,
    }
}

/// Fragments drawn before one that are looked at for the copy it may be of.
const TWIN_LOOK: usize = 8;

/// A text drawn again at an offset under this share of its size, across and along its line,
/// is the same text drawn twice (a fake bold by two to four offsets, a shadow, a running title
/// drawn twice a little apart). Lines of text stand at least about one size apart, so two
/// lines never come this close across; along the line the offset must also stay under half
/// the text's own width (see [`copy_of`]), so a word written twice beside itself, a value in
/// two cells and a row of dots each stand their whole width on and stay.
const AGAIN: f32 = 0.3;

/// Whether `b` is a copy of `a` drawn again over it: the same text, or a part of it cut at
/// the start or the end (a copy drawn under a clip), in the same size, at an offset under
/// [`AGAIN`] of the size across the line. A whole copy stands under [`AGAIN`] sizes along the
/// line too, and under half the width of its ink; a cut copy ends where `a` ends (a part cut
/// at the start) or starts where `a` starts (cut at the end), within [`AGAIN`] sizes, so it
/// lies over the same glyphs. A cut copy holds two letters or digits or more: one glyph alone
/// proves no copy. Two different texts, and the same text a word or a cell apart, are never
/// copies.
fn copy_of(a: &Frag, b: &Frag) -> bool {
    let near = AGAIN * a.size.max(b.size);
    if !layoutregions::line::same_size(a.size, b.size) || (a.y - b.y).abs() >= near {
        return false;
    }
    let (whole, part) = (a.text.trim(), b.text.trim());
    if part.is_empty() {
        return false;
    }
    if whole == part {
        let width = (a.end - a.x).max(b.end - b.x).max(0.0);
        return (a.x - b.x).abs() < near.min(0.5 * width);
    }
    if part.len() >= whole.len() || part.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return false;
    }
    (whole.ends_with(part) && (a.end - b.end).abs() < near && b.x > a.x)
        || (whole.starts_with(part) && (a.x - b.x).abs() < near && b.end < a.end)
}

/// Tags each fragment with the innermost of `boxes` its middle lies in (see
/// [`crate::regions::regions_of`]; a middle on a box's edge lies in neither box beside it). Past the bounds no fragment is tagged, and the reason is
/// given.
fn tag_regions(frags: &mut [Frag], boxes: &[[f32; 4]]) -> Result<(), String> {
    // The middle of the ink: padding on either side does not move the run into the box
    // beside it.
    let points: Vec<(f32, f32, f32)> = frags
        .iter()
        .map(|f| ((f.x + f.end.max(f.x)) / 2.0, f.y + 0.25 * f.size, f.size))
        .collect();
    match crate::regions::regions_of(&points, boxes) {
        Ok(regions) => {
            for (f, r) in frags.iter_mut().zip(regions) {
                f.region = r;
            }
            // A copy drawn a little apart (a fake bold) is read with the first copy, in its
            // box, so it is dropped as a copy there even where a box's edge parts the two.
            for k in 1..frags.len() {
                // A cut copy drawn first goes with the whole drawn after it.
                for j in (k.saturating_sub(TWIN_LOOK)..k).rev() {
                    if copy_of(&frags[j], &frags[k]) {
                        frags[k].region = frags[j].region;
                        break;
                    }
                    if copy_of(&frags[k], &frags[j]) {
                        frags[j].region = frags[k].region;
                        break;
                    }
                }
            }
            Ok(())
        }
        Err(why) => {
            frags.iter_mut().for_each(|f| f.region = None);
            Err(why)
        }
    }
}

/// The frame that first turns by `a` and then reads text of direction `b` (in the frame `a`)
/// along +x.
fn compose(a: Turn, b: Turn) -> Turn {
    let q = |t: Turn| match t {
        Turn::None => 0,
        Turn::Up => 1,
        Turn::Half => 2,
        Turn::Down => 3,
    };
    match (q(a) + q(b)) % 4 {
        0 => Turn::None,
        1 => Turn::Up,
        2 => Turn::Half,
        _ => Turn::Down,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_placed_in_a_turned_frame_comes_back() {
        let (w, h) = (595.0, 842.0);
        let b = [72.0, 100.0, 300.0, 112.0];
        for turn in [Turn::None, Turn::Up, Turn::Half, Turn::Down] {
            let placed = turn.place_box(b, w, h);
            let (tw, th) = turn.size(w, h);
            assert!(
                placed[0] >= 0.0 && placed[2] <= tw && placed[1] >= 0.0 && placed[3] <= th,
                "{turn:?}: {placed:?}"
            );
            assert_eq!(turn.unplace_box(placed, w, h), b, "{turn:?}");
        }
    }

    #[test]
    fn right_to_left_line_keeps_ligature_glyphs_whole() {
        // "salam" drawn from right to left, with lam and alef in one ligature glyph whose
        // text is already in logical order.
        let visual = ["\u{645}", "\u{644}\u{627}", "\u{633}"];
        assert_eq!(logical_order(&visual), "\u{633}\u{644}\u{627}\u{645}");
        // A Latin word next to it keeps its own order.
        let visual = ["a", "b", " ", "\u{645}", "\u{633}"];
        assert_eq!(logical_order(&visual), "ab \u{633}\u{645}");
    }

    fn frag(text: &str, x: f32, y: f32) -> Frag {
        Frag {
            text: text.into(),
            x,
            y,
            ox: x,
            oy: y,
            pen0: x,
            end: x + 6.0 * text.chars().count() as f32,
            pen: x + 6.0 * text.chars().count() as f32,
            inked: true,
            free: x + 6.0 * text.chars().count() as f32,
            padded: false,
            lead: 0.0,
            size: 10.0,
            bold: false,
            italic: false,
            family: 0,
            mcid: None,
            told: None,
            link: None,
            region: None,
            chars: text.chars().count(),
            units: vec![0],
            gaps: Vec::new(),
            soft_drawn: false,
        }
    }

    /// The texts of the rows of `frags`, top to bottom.
    fn rows_in(frags: &[Frag]) -> Vec<Vec<String>> {
        let ps = pieces(frags);
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut last = None;
        for p in &ps {
            let texts = p.frags.iter().map(|&i| frags[i].text.clone());
            if last == Some(p.row) {
                rows.last_mut().expect("a row").extend(texts);
            } else {
                rows.push(texts.collect());
            }
            last = Some(p.row);
        }
        rows
    }

    /// A word of 10 points, a marker of `size` raised `rise` (both shares of 10 points)
    /// starting `gap` points after the word's ink, and a larger value 40 points right of the
    /// word on its baseline, drawn in the order `drawn` (indices of word, marker, value).
    fn drawn_in(size: f32, rise: f32, gap: f32, drawn: [usize; 3]) -> Vec<Frag> {
        let word = frag("Tally", 40.0, 700.0);
        let mut mark = frag("1", word.end + gap, 700.0 + rise * 10.0);
        mark.size = size * 10.0;
        let mut value = frag("Quill", word.end + 40.0, 699.0);
        value.size = 14.0;
        let all = [word, mark, value];
        drawn.iter().map(|&k| all[k].clone()).collect()
    }

    /// The rows of [`drawn_in`] in the order word, marker, value.
    fn rows_of(size: f32, rise: f32, gap: f32) -> Vec<Vec<String>> {
        rows_in(&drawn_in(size, rise, gap, [0, 1, 2]))
    }

    /// A raised marker stands in the row of the word it is raised after, also raised so high
    /// that its height shares less than half of the word's, and beside a larger value whose
    /// height it shares more of; in whatever order the file draws the three.
    #[test]
    fn a_raised_marker_stands_in_the_row_of_its_word() {
        for (size, rise) in [(0.6, 0.35), (0.6, 0.7), (0.5, 0.7), (0.7, 0.62)] {
            for drawn in [[0, 1, 2], [1, 0, 2], [0, 2, 1], [2, 1, 0]] {
                assert_eq!(
                    rows_in(&drawn_in(size, rise, 0.0, drawn)),
                    [["Tally", "1", "Quill"]],
                    "{size} {rise} {drawn:?}"
                );
            }
        }
    }

    /// [`RAISED_TOP`] both ways: a marker whose baseline stands at the top of its word's
    /// height joins its row; one that stands higher than that top is set over the word, a row
    /// of its own.
    #[test]
    fn a_marker_over_the_top_of_its_word_is_a_row_of_its_own() {
        let top = RAISED_TOP;
        assert_eq!(rows_of(0.6, top - 0.02, 0.0).len(), 1);
        assert_eq!(rows_of(0.6, top + 0.05, 0.0).len(), 2);
    }

    /// The touch both ways ([`layoutregions::line::TOUCH`] of the word's size): a marker
    /// that starts where its word's ink ends joins the word's row; one a space or more right
    /// of it is no marker of that word.
    #[test]
    fn a_marker_apart_from_its_word_is_no_marker_of_it() {
        let touch = layoutregions::line::TOUCH * 10.0;
        assert_eq!(rows_of(0.6, 0.7, touch - 0.5).len(), 1);
        assert_eq!(rows_of(0.6, 0.7, -(touch - 0.5)).len(), 1);
        assert_eq!(rows_of(0.6, 0.7, touch + 0.5).len(), 2);
    }

    /// [`RAISED_SMALLEST`] both ways: a marker of just over that share of its word's size is
    /// one; a run just under it keeps the row its height gives it.
    #[test]
    fn a_run_far_smaller_than_the_word_is_no_marker_of_it() {
        assert_eq!(rows_of(RAISED_SMALLEST + 0.02, 0.7, 0.0).len(), 1);
        assert_eq!(rows_of(RAISED_SMALLEST - 0.02, 0.7, 0.0).len(), 2);
    }

    /// [`HOST_LOOKS`] both ways: words of other lines that end where a marker starts (labels
    /// set flush right, one a line, far under the marker) are weighed nearest first; with
    /// fewer than the looks the marker's own word is still reached, with more it is not.
    #[test]
    fn the_looks_for_a_markers_word_are_bounded() {
        let rows = |others: usize| {
            // The marker starts half a point after its word's ink; each other word ends right
            // where the marker starts, nearer than its own word, so it is weighed first.
            let mut frags = drawn_in(0.6, 0.7, 0.5, [0, 1, 2]);
            let start = frags[1].x;
            for k in 0..others {
                let mut o = frag("Bran", 0.0, 600.0 - 12.0 * k as f32);
                (o.x, o.end) = (start - 24.0, start);
                frags.push(o);
            }
            rows_in(&frags)
                .into_iter()
                .filter(|r| r.iter().any(|t| t == "Tally" || t == "1"))
                .count()
        };
        assert_eq!(rows(HOST_LOOKS - 1), 1);
        assert_eq!(rows(HOST_LOOKS), 2);
    }

    /// The reader's pieces read as the engine's do
    /// ([`cut::Reading`]), the same in one fragment and in several: a currency before its
    /// figures in a fragment of its own says nothing yet and the next fragment decides, a
    /// whole number goes on with its next digits.
    #[test]
    fn a_piece_reads_the_same_in_one_fragment_and_in_several() {
        // The one piece of `texts`, one fragment after the other with 3 points between
        // them (`touch`: with none): whether it reads as a value, and its whole number.
        let read = |texts: &[&str], touch: bool| {
            let mut x = 40.0;
            let frags: Vec<Frag> = texts
                .iter()
                .map(|t| {
                    let f = frag(t, x, 700.0);
                    x = f.end + if touch { 0.0 } else { 3.0 };
                    f
                })
                .collect();
            let ps = pieces(&frags);
            assert_eq!(ps.len(), 1, "{texts:?}");
            (ps[0].value, ps[0].number)
        };
        for (texts, one, value) in [
            (&["CHF", "80"][..], "CHF 80", true),
            (&["$", "80"], "$ 80", true),
            (&["80", "CHF"], "80 CHF", true),
            (&["CHF", "Total"], "CHF Total", false),
            (&["TEUR", "80"], "TEUR 80", false),
            (&["Total", "80"], "Total 80", false),
        ] {
            assert_eq!(read(texts, false), (value, None), "{texts:?}");
            assert_eq!(read(&[one], false), (value, None), "{one}");
        }
        // M1: the digits of a whole number in two fragments.
        assert_eq!(read(&["20", "24"], true), (true, Some(2024)));
        assert_eq!(read(&["2024"], true), (true, Some(2024)));
        assert_eq!(read(&["20", "2a"], true), (false, None));
        assert_eq!(read(&["$", "2024"], true), (true, None));
    }

    #[test]
    fn two_columns_with_a_title_and_a_footer() {
        let mut frags = vec![frag("A title across both of the columns", 100.0, 800.0)];
        for k in 0..6 {
            let y = 700.0 - 12.0 * k as f32;
            frags.push(frag(&format!("left column line {k} words"), 50.0, y));
            frags.push(frag(&format!("right column line {k} words"), 320.0, y));
        }
        frags.push(frag(
            "A footer note across both of the columns here",
            100.0,
            40.0,
        ));
        let lines = lines_of(&frags, true);
        let text: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|&i| frags[i].text.clone()).collect())
            .collect();
        assert_eq!(text[0], "A title across both of the columns");
        assert_eq!(text[1], "left column line 0 words");
        assert_eq!(text[6], "left column line 5 words");
        assert_eq!(text[7], "right column line 0 words");
        assert_eq!(text[13], "A footer note across both of the columns here");
    }

    /// A letter's head: a name over its street and town, and a date label
    /// with its date far right on the name's baseline. The date pieces are no part of the
    /// name's line: the name, the street and the town are read as lines of their own, and the
    /// label with its date after them. With the street reaching under the date, the row stays
    /// whole.
    #[test]
    fn a_date_far_right_of_a_name_over_its_address_is_read_after_the_address() {
        let head = |street: &str| {
            vec![
                frag("Alma Quintberg", 40.0, 720.0),
                frag("Day", 400.0, 720.0),
                frag("01.02.2026", 440.0, 720.0),
                frag(street, 40.0, 708.0),
                frag("12345 Townly", 40.0, 696.0),
            ]
        };
        assert_eq!(
            lines_of(&head("Lane 1"), true),
            [vec![0], vec![3], vec![4], vec![1, 2]]
        );
        // A street of 62 characters ends at 412, under the date label.
        let long = format!("Lane 1 {}", "x".repeat(55));
        assert_eq!(
            lines_of(&head(&long), true),
            [vec![0, 1, 2], vec![3], vec![4]]
        );
    }

    #[test]
    fn a_run_cut_at_a_link_edge_stays_together_in_its_row() {
        // Small text of a figure shares the row of a caption; both are cut at the edges of a
        // link box. Each text stays whole, in the order of where it starts.
        let part = |text: &str, x: f32, end: f32, y: f32, size: f32, link: Option<u32>| Frag {
            end,
            pen: end,
            free: end,
            size,
            link,
            ..frag(text, x, y)
        };
        let frags = vec![
            part("small text wit", 329.6, 397.0, 415.8, 3.0, Some(0)),
            part("h more", 397.0, 516.9, 415.8, 3.0, None),
            part("Figure 2: (", 108.0, 295.0, 412.6, 10.0, None),
            part("example.org", 295.0, 396.3, 412.6, 10.0, Some(0)),
            part(") left", 396.3, 504.0, 412.6, 10.0, None),
        ];
        let lines = lines_of(&frags, true);
        assert_eq!(lines, [vec![2, 3, 4, 0, 1]]);
    }

    #[test]
    fn a_copy_stands_under_again_sizes_away_both_ways() {
        // Size 10: a copy under 3 points across or along is the same text; at 3 points or
        // more it is another.
        let a = frag("Quill Price List", 100.0, 700.0);
        for (dx, dy, copy) in [
            (0.0, 2.9, true),
            (0.0, 3.1, false),
            (2.9, 0.0, true),
            (3.1, 0.0, false),
            (2.0, -2.0, true),
        ] {
            let b = frag("Quill Price List", 100.0 + dx, 700.0 + dy);
            assert_eq!(copy_of(&a, &b), copy, "{dx} {dy}");
        }
        // Along the line also under half the width of the ink: a short word written again
        // beside itself is another word.
        let dot = |x: f32| Frag {
            end: x + 2.8,
            pen: x + 2.8,
            ..frag(".", x, 700.0)
        };
        assert!(!copy_of(&dot(100.0), &dot(102.8)));
        assert!(copy_of(&dot(100.0), &dot(101.0)));
        // Another size is another text.
        let big = Frag {
            size: 14.0,
            ..frag("Quill Price List", 100.0, 700.0)
        };
        assert!(!copy_of(&a, &big));
    }

    #[test]
    fn a_cut_copy_lies_over_the_same_glyphs() {
        // `frag` sets 6 points a character: `Quill Price List` ends at 196.
        let a = frag("Quill Price List", 100.0, 700.0);
        // The tail, ending where the whole ends: a copy; a little off: still; 3 points or more
        // off: another text.
        let tail = |x: f32| frag("ice List", x, 700.0);
        assert!(copy_of(&a, &tail(148.0)));
        assert!(copy_of(&a, &tail(150.9)));
        assert!(!copy_of(&a, &tail(151.1)));
        assert!(!copy_of(&a, &tail(144.9)));
        // The head, starting where the whole starts.
        assert!(copy_of(&a, &frag("Quill Pri", 100.0, 700.0)));
        assert!(!copy_of(&a, &frag("Quill Pri", 103.1, 700.0)));
        // Never the other way round, never a text that is no part of it, never one glyph.
        assert!(!copy_of(&tail(148.0), &a));
        assert!(!copy_of(&a, &frag("ice Lust", 148.0, 700.0)));
        assert!(!copy_of(&a, &frag("t", 190.0, 700.0)));
    }

    #[test]
    fn a_head_and_a_tail_kept_before_the_whole_are_dropped() {
        // `frag` sets 6 points a character: the head and the tail drawn first, as runs of
        // their own, then the whole.
        let frags = vec![
            frag("Quill Pri", 100.0, 700.0),
            frag("ice List", 148.0, 700.0),
            frag("Quill Price List", 100.0, 700.0),
        ];
        assert_eq!(lines_of(&frags, true), [vec![2]]);
    }

    #[test]
    fn a_line_drawn_twice_in_cut_runs_is_read_once() {
        // Five runs of one line (alternating bold), drawn again 0.2 points to the right as a
        // fake bold: each copy is a chain of its own, and the copy is still dropped.
        let mut frags = Vec::new();
        for shift in [0.0, 0.2] {
            for k in 0..5 {
                let x = 100.0 + 30.0 * k as f32 + shift;
                frags.push(Frag {
                    bold: k % 2 == 0,
                    end: x + 30.0,
                    pen: x + 30.0,
                    free: x + 30.0,
                    ..frag(&format!("part{k}"), x, 700.0)
                });
            }
        }
        let lines = lines_of(&frags, true);
        assert_eq!(lines, [vec![0, 1, 2, 3, 4]]);
    }

    #[test]
    fn padding_splits_pieces_but_not_words() {
        // A label, five no-break spaces of 6 points, a value: the gap counts from the end of
        // the first space, so two pieces, and the padding is written as one space.
        let mut label = frag("Points:", 50.0, 700.0);
        label.text.push_str("\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}");
        (label.pen, label.free, label.padded) = (122.0, 98.0, true);
        let value = frag("1200", 122.0, 700.0);
        let ps = pieces(&[label.clone(), value.clone()]);
        assert_eq!(ps.len(), 2, "{ps:?}");
        // The piece of the label reaches over its padding; its ink ends where the label
        // ends.
        assert_eq!((ps[0].x1, ps[0].ink1), (122.0, 92.0));
        let runs = line_runs(1, &[label, value], &[0, 1], 0, &[]);
        let text: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, ["Points: ", "1200"]);
        // One space and wide word spacing (5 points at 10) is no gap: one piece, and two
        // spaces inside a run stay.
        let mut see = frag("see  ", 50.0, 700.0);
        (see.end, see.free, see.padded) = (68.0, 71.0, true);
        let ps = pieces(&[see.clone(), frag("www", 76.0, 700.0)]);
        assert_eq!(ps.len(), 1, "{ps:?}");
        let runs = line_runs(1, &[see, frag("www", 76.0, 700.0)], &[0, 1], 0, &[]);
        assert_eq!(runs[0].text, "see  ");
        assert!(is_pad('\u{3000}') && is_pad('\u{202f}') && is_pad('\t'));
        // Padding at the end of a line is dropped.
        let runs = line_runs(
            1,
            &[frag("Codes:\u{a0}\u{a0}\u{a0}", 50.0, 700.0)],
            &[0],
            0,
            &[],
        );
        assert_eq!(runs[0].text, "Codes:");
    }

    /// A run put after the run it goes on in reading order gets a word space only when it
    /// starts well left of that run: a label drawn in the padding of a value run that the chain
    /// order puts before it. An accent drawn as a run of its own over the first letter of a
    /// word, a little left of the word's start or inside it, joins the word.
    #[test]
    fn a_run_left_of_the_run_before_is_spaced_only_when_well_left() {
        let text = |a: Frag, b: Frag| -> String {
            line_runs(1, &[a, b], &[0, 1], 0, &[])
                .iter()
                .map(|r| r.text.as_str())
                .collect()
        };
        assert_eq!(
            text(frag("Uber", 100.0, 700.0), frag("\u{a8}", 99.6, 700.0)),
            "Uber\u{a8}"
        );
        assert_eq!(
            text(frag("Uber", 100.0, 700.0), frag("\u{a8}", 101.0, 700.0)),
            "Uber\u{a8}"
        );
        // Ten sizes left: the label `Kranken` in the padding of a run of values.
        assert_eq!(
            text(frag("98,76", 200.0, 700.0), frag("Kranken", 100.0, 700.0)),
            "98,76 Kranken"
        );
    }

    /// Glyphs of `parts` (text, bold) in a fixed-pitch font of `size` with an advance of
    /// `adv`, one glyph per character from `x` on the baseline `y`, and the page text they
    /// point into.
    fn pitched(parts: &[(&str, bool)], x: f32, y: f32, size: f32, adv: f32) -> (String, Vec<Gl>) {
        let mut text = String::new();
        let mut glyphs = Vec::new();
        let mut at = x;
        for &(part, bold) in parts {
            for c in part.chars() {
                glyphs.push(Gl {
                    start: text.len() as u32,
                    len: c.len_utf8() as u32,
                    x: at,
                    y,
                    dx: 1.0,
                    dy: 0.0,
                    size,
                    adv: Some(adv),
                    bold,
                    italic: false,
                    family: 0,
                    mcid: None,
                    invisible: false,
                    layer: None,
                    vertical: false,
                    joined: false,
                    head: false,
                    actual: None,
                    link: None,
                });
                text.push(c);
                at += adv;
            }
        }
        (text, glyphs)
    }

    #[test]
    fn leading_padding_is_not_the_start() {
        // A data line of a print run: six spaces of 5.7 points, then the value. The value
        // starts at its first ink, 40 + 6 * 5.7 points.
        let (text, glyphs) = pitched(&[("      Muster GmbH", false)], 40.0, 700.0, 9.5, 5.7);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let frags = fragments(&glyphs, &texts, Turn::None, Turn::None);
        assert_eq!(frags.len(), 1, "{frags:?}");
        let ps = pieces(&frags);
        assert!((ps[0].x0 - 74.2).abs() < 0.01, "{ps:?}");
        let runs = runs_of(1, &glyphs, &texts, Turn::None, &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].text, "Muster GmbH");
        assert!((runs[0].x - 74.2).abs() < 0.01, "{runs:?}");
        assert!((runs[0].w - 11.0 * 5.7).abs() < 0.01, "{runs:?}");
        // Padding drawn in another style is a run of its own: the line starts after it too.
        let (text, glyphs) = pitched(&[("    ", true), ("Erika", false)], 40.0, 700.0, 9.5, 5.7);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let runs = runs_of(1, &glyphs, &texts, Turn::None, &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].text, "Erika");
        assert!((runs[0].x - 62.8).abs() < 0.01, "{runs:?}");
        // Text that reads upward keeps the start of its ink in the page's frame too.
        let (text, mut glyphs) = pitched(&[("      Muster GmbH", false)], 40.0, 0.0, 9.5, 5.7);
        for g in &mut glyphs {
            (g.x, g.y, g.dx, g.dy) = (100.0, g.x, 0.0, 1.0);
        }
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let runs = runs_of(1, &glyphs, &texts, Turn::None, &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].text, "Muster GmbH");
        assert!(runs[0].off_axis, "{runs:?}");
        assert!((runs[0].x - 100.0).abs() < 0.01, "{runs:?}");
        assert!((runs[0].y - 74.2).abs() < 0.01, "{runs:?}");
    }

    #[test]
    fn padding_is_not_counted_as_text() {
        // A value padded on both sides: only its six characters count as text.
        let (text, glyphs) = pitched(&[("      12.345      ", false)], 40.0, 700.0, 9.5, 5.7);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let frags = fragments(&glyphs, &texts, Turn::None, Turn::None);
        assert_eq!(frags.len(), 1, "{frags:?}");
        assert_eq!(frags[0].chars, 6);
        assert_eq!(pieces(&frags)[0].chars, 6);
    }

    /// Guard: a run cut at a change of style that begins with a word space goes on the run
    /// before it, from where that one's pen ends.
    #[test]
    fn style_change_after_a_space_stays_chained() {
        let (text, glyphs) = pitched(&[("plain", false), (" bold", true)], 40.0, 700.0, 10.0, 6.0);
        let texts = Texts {
            text: &text,
            actuals: &[],
        };
        let frags = fragments(&glyphs, &texts, Turn::None, Turn::None);
        assert_eq!(frags.len(), 2, "{frags:?}");
        assert_eq!(chain_heads(&frags), [0, 0]);
        let runs = runs_of(1, &glyphs, &texts, Turn::None, &[]);
        let line: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(line, "plain bold");
    }

    #[test]
    fn label_value_rows_are_read_row_by_row() {
        let mut frags = Vec::new();
        for (k, (label, value)) in [
            ("Name", "Ann"),
            ("Age", "31"),
            ("Town", "Bern"),
            ("Zip", "3000"),
        ]
        .iter()
        .enumerate()
        {
            let y = 700.0 - 14.0 * k as f32;
            frags.push(frag(label, 50.0, y));
            frags.push(frag(value, 300.0, y));
        }
        let lines = lines_of(&frags, true);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], [0, 1]);
    }

    #[test]
    fn offset_baselines_make_columns() {
        // Two blocks of short lines side by side whose baselines do not line up (an address
        // and a column of document facts): each block reads whole.
        let mut frags = Vec::new();
        for (k, t) in ["Sample Ltd", "Main Road 1", "1000 Town", "Country"]
            .iter()
            .enumerate()
        {
            frags.push(frag(t, 50.0, 700.0 - 14.0 * k as f32));
        }
        for (k, t) in ["Invoice 4711", "Date 2030", "Customer 9", "Page 1", "Euro"]
            .iter()
            .enumerate()
        {
            frags.push(frag(t, 300.0, 703.0 - 11.6 * k as f32));
        }
        let lines = lines_of(&frags, true);
        let want: Vec<Vec<usize>> = (0..9).map(|i| vec![i]).collect();
        assert_eq!(lines, want);
    }

    #[test]
    fn boxes_are_read_whole() {
        // Two boxes side by side whose lines share their baselines, a title above both and a
        // line below them: each box is read whole, left box first.
        let boxes = [[40.0, 600.0, 240.0, 720.0], [290.0, 600.0, 520.0, 720.0]];
        let mut frags = vec![frag("A title over both boxes", 40.0, 760.0)];
        for k in 0..3 {
            let y = 700.0 - 14.0 * k as f32;
            let mut l = frag(&format!("left {k}"), 50.0, y);
            l.region = Some(0);
            frags.push(l);
            let mut r = frag(&format!("right {k}"), 300.0, y);
            r.region = Some(1);
            frags.push(r);
        }
        frags.push(frag("A line under the boxes", 40.0, 560.0));
        let lines = lines_in(&frags, true, &boxes, &NO_RULES).0;
        let text: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|&i| frags[i].text.clone()).collect())
            .collect();
        assert_eq!(
            text,
            [
                "A title over both boxes",
                "left 0",
                "left 1",
                "left 2",
                "right 0",
                "right 1",
                "right 2",
                "A line under the boxes"
            ]
        );
        // Without the boxes, the same lines read row by row.
        frags.iter_mut().for_each(|f| f.region = None);
        assert_eq!(lines_of(&frags, true)[1], [1, 2]);
        // Text beside a box of one line stays on its line.
        let mut frags = vec![frag("Total", 50.0, 700.0), frag("10.00", 300.0, 700.0)];
        frags[1].region = Some(0);
        let lines = lines_in(&frags, true, &[[290.0, 690.0, 400.0, 715.0]], &NO_RULES).0;
        assert_eq!(lines, [vec![0, 1]]);
    }

    #[test]
    fn rows_of_two_sizes_are_read_row_by_row() {
        // Labels of 8 points and values of 12, top-aligned: every value sits 2.9 points
        // below its label's baseline, the shift the sizes explain.
        let mut frags = Vec::new();
        for k in 0..6 {
            let top = 700.0 - 20.0 * k as f32;
            frags.push(Frag {
                size: 8.0,
                ..frag(&format!("Label {k}"), 50.0, top - 8.0 * 0.718)
            });
            frags.push(Frag {
                size: 12.0,
                ..frag(&format!("Value {k}"), 200.0, top - 12.0 * 0.718)
            });
        }
        let lines = lines_of(&frags, true);
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert_eq!(lines[0], [0, 1]);
    }

    /// A title of `size` points (bold when `bold`) at x 40 beside field lines of 6 points at
    /// x 360 (label) and x 440 (value) on the baselines `ys`, the title 1.5 points under the
    /// baseline of field line `at`. The fragments: the title first, then label and value of
    /// each line.
    fn title_beside(size: f32, bold: bool, ys: &[f32], at: usize) -> Vec<Frag> {
        title_dropped(size, bold, ys, at, 1.5)
    }

    /// [`title_beside`] with the title `drop` points under the baseline of field line `at`.
    fn title_dropped(size: f32, bold: bool, ys: &[f32], at: usize, drop: f32) -> Vec<Frag> {
        let small = |t: &str, x: f32, y: f32| Frag {
            size: 6.0,
            end: x + 3.0 * t.chars().count() as f32,
            pen: x + 3.0 * t.chars().count() as f32,
            free: x + 3.0 * t.chars().count() as f32,
            ..frag(t, x, y)
        };
        let mut frags = vec![Frag {
            size,
            bold,
            ..frag("Rechnung", 40.0, ys[at] - drop)
        }];
        for (k, &y) in ys.iter().enumerate() {
            frags.push(small(&format!("Feld {k}"), 360.0, y));
            frags.push(small(&format!("Wert {k}"), 440.0, y));
        }
        frags
    }

    /// The lines of [`lines_of`] in columns, as their texts.
    fn line_texts(frags: &[Frag]) -> Vec<String> {
        lines_of(frags, true)
            .iter()
            .map(|l| {
                l.iter()
                    .map(|&i| frags[i].text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn a_lone_title_beside_a_field_list_is_a_line_of_its_own() {
        let ys = [703.0, 695.0, 687.0, 679.0];
        for (size, bold) in [(9.0, true), (9.0, false), (6.0, true)] {
            for at in 0..ys.len() {
                let lines = line_texts(&title_beside(size, bold, &ys, at));
                let mut want = vec!["Rechnung".to_string()];
                want.extend((0..ys.len()).map(|k| format!("Feld {k} Wert {k}")));
                assert_eq!(lines, want, "{size} pt, bold {bold}, on {at}");
            }
        }
    }

    #[test]
    fn a_lone_title_beside_a_field_list_in_a_box_is_a_line_of_its_own() {
        // The title and the field lines in one drawn box, a line of free text over it: the
        // lines of the box keep the title apart from the field line it shares a row with.
        let mut frags = title_beside(9.0, true, &[703.0, 695.0, 687.0, 679.0], 0);
        frags.iter_mut().for_each(|f| f.region = Some(0));
        frags.push(frag("Muster GmbH", 40.0, 760.0));
        let lines = lines_in(&frags, true, &[[30.0, 670.0, 560.0, 715.0]], &NO_RULES).0;
        let text: Vec<String> = lines
            .iter()
            .map(|l| {
                l.iter()
                    .map(|&i| frags[i].text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let mut want = vec!["Muster GmbH".to_string(), "Rechnung".to_string()];
        want.extend((0..4).map(|k| format!("Feld {k} Wert {k}")));
        assert_eq!(text, want);
    }

    #[test]
    fn a_lone_cell_on_a_baseline_of_the_block_stays_in_its_row() {
        // On the baseline of a field line, or within 0.15 of the smaller size of it, the
        // larger bold cell is a cell of that line's row.
        let ys = [703.0, 695.0, 687.0, 679.0];
        for drop in [0.0, 0.8, -0.8] {
            for at in 0..ys.len() {
                let lines = line_texts(&title_dropped(9.0, true, &ys, at, drop));
                let want = format!("Rechnung Feld {at} Wert {at}");
                assert_eq!(lines.len(), ys.len(), "{drop}, on {at}: {lines:?}");
                assert_eq!(lines[at], want, "{drop}, on {at}: {lines:?}");
            }
        }
    }

    #[test]
    fn lone_side_needs_another_size_or_weight() {
        // A plain title of the size of the fields stands in their row: a cell, no title.
        let lines = line_texts(&title_beside(6.0, false, &[703.0, 695.0, 687.0, 679.0], 0));
        assert_eq!(lines[0], "Rechnung Feld 0 Wert 0", "{lines:?}");
        // Sizes differ from 1.08 times on: 6.5 against 6 does, 6.4 does not.
        let lines = line_texts(&title_beside(6.5, false, &[703.0, 695.0, 687.0, 679.0], 0));
        assert_eq!(lines[0], "Rechnung", "{lines:?}");
        let lines = line_texts(&title_beside(6.4, false, &[703.0, 695.0, 687.0, 679.0], 0));
        assert_eq!(lines[0], "Rechnung Feld 0 Wert 0", "{lines:?}");
    }
}
