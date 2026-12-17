// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of the `layoutregions_page` target, shared with the stable seed test of
//! layoutregions: the bytes are read as a page (text runs, rules, boxes, pictures and codes
//! with places and sizes of any `f32` bit pattern, given regions over its runs), put in the
//! order of its places as a host does (`RunOrder`), and read by the whole engine as a reader
//! runs it: the facts of the file, the grids of its rules, the segments, the typers, one
//! arbitration and the order of the regions. It must never panic or run without end; every run
//! must stand in exactly one decision or be named by a `Damaged` issue of the segments, and
//! every region must get one place.

use std::collections::BTreeMap;

use layoutregions::file::{FilePage, learn};
use layoutregions::segment::drawn::grids;
use layoutregions::segment::{bounds_of, segment_page_drawn};
use layoutregions::typers::{FileIndex, type_page};
use layoutregions::{
    Bounds, BoxIn, Certainty, CodeIn, FaceIn, FontKind, GivenRegion, IssueKind, Kind, Limits,
    Margins, PageIn, PictureIn, PrimId, Region, RegionId, RuleIn, RunOrder, Score, Shift, TextRun,
    arbitrate, order, work_steps,
};

/// Most runs of a page of the fuzzer: enough for columns, tables and pairs, few enough that a
/// run stays short.
pub const MAX_TEXTS: usize = 40;
/// Most rules of a page.
pub const MAX_RULES: usize = 24;

/// Work steps any read may take beyond the bound per piece, so a page of a few pieces is not
/// judged by its ratio alone.
pub const STEPS_FLOOR: u64 = 10_000;

/// Work steps per piece (run, rule, box, picture, code) of the whole engine but its band
/// searches, set before the first run: the engine's own test of a page of 50,000 runs in 200
/// nested boxes counts about 1,400 per run (69,000,000 steps); this leaves about three times
/// that.
pub const STEPS_PER_PIECE: u64 = 4_000;

/// The most steps one search for a band of white space takes on a set of few pieces: its
/// histogram is at most `BAND_STEPS` (20,000) steps wide plus 2, looked at for
/// the histogram and at least one level. A set spread wide against its text size (the
/// fuzzer's sizes of a few points on places of hundreds) takes all of it. The first bound,
/// without it, failed at 102,441 steps for 21 pieces; such a search can start for each piece
/// the cut parts off, so this is charged per piece.
pub const BAND_SEARCH: u64 = 2 * (layoutregions::segment::cut::BAND_STEPS as u64 + 2);

/// The most steps a read of a page of `pieces` pieces may take.
pub fn steps_bound(pieces: usize) -> u64 {
    STEPS_FLOOR + (STEPS_PER_PIECE + BAND_SEARCH) * pieces as u64
}

/// The decoder's reading of the bytes; past their end every byte reads 0.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn u8(&mut self) -> u8 {
        let b = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }

    /// A length: any bit pattern one time in eight, else a small whole number of points.
    fn num(&mut self) -> f32 {
        match self.u8() % 8 {
            0 => f32::from_bits(self.u32()),
            _ => f32::from(self.u8()) * 3.0,
        }
    }

    fn bounds(&mut self) -> Bounds {
        Bounds {
            x0: self.num(),
            y0: self.num(),
            x1: self.num(),
            y1: self.num(),
        }
    }
}

const WORDS: [&str; 8] = [
    "Vell",
    "Plim:",
    "12,50",
    "1.",
    "Gorm",
    "Zarn",
    "-",
    "Wexdorn 3.400,00",
];

/// The page of `data`.
pub fn decode(data: &[u8]) -> PageIn {
    let mut b = Bytes { data, at: 0 };
    let size = [b.num(), b.num()];
    let n = usize::from(b.u8()) % (MAX_TEXTS + 1);
    let mut line = 0u32;
    let mut texts = Vec::with_capacity(n);
    for _ in 0..n {
        let flags = b.u8();
        line += u32::from(flags & 1);
        let size = b.num();
        texts.push(TextRun {
            text: WORDS[usize::from(b.u8()) % WORDS.len()].to_string(),
            x: b.num(),
            y: b.num(),
            w: b.num(),
            h: size,
            size,
            font: u32::from(b.u8() % 3),
            font_kind: [
                FontKind::Unknown,
                FontKind::Proportional,
                FontKind::Monospace,
            ][usize::from(flags >> 1) % 3],
            bold: flags & 8 != 0,
            italic: false,
            color: None,
            shift: if flags & 16 != 0 {
                Shift::Raised
            } else {
                Shift::Base
            },
            line,
            off_axis: flags & 32 != 0,
            gaps: Vec::new(),
        });
    }
    let rules = (0..usize::from(b.u8()) % (MAX_RULES + 1))
        .map(|_| {
            let flags = b.u8();
            RuleIn {
                x0: b.num(),
                y0: b.num(),
                x1: b.num(),
                y1: b.num(),
                thick: 0.5,
                dashed: flags & 1 != 0,
                rect: flags & 2 != 0,
            }
        })
        .collect();
    let boxes = (0..b.u8() % 6)
        .map(|_| {
            let flags = b.u8();
            BoxIn {
                bounds: b.bounds(),
                filled: flags & 1 != 0,
                stroked: flags & 2 != 0,
                widget: flags & 4 != 0,
            }
        })
        .collect();
    let pictures = (0..b.u8() % 4)
        .map(|_| PictureIn { bounds: b.bounds() })
        .collect();
    let codes = (0..b.u8() % 3)
        .map(|_| CodeIn { bounds: b.bounds() })
        .collect();
    let mut given = Vec::new();
    if n > 0 {
        for k in 0..b.u8() % 4 {
            let kind =
                [Kind::Heading, Kind::Paragraph, Kind::List, Kind::Table][usize::from(b.u8() % 4)];
            let from = usize::from(b.u8()) % n;
            let len = 1 + usize::from(b.u8()) % 4;
            given.push(GivenRegion {
                kind,
                prims: (from..(from + len).min(n))
                    .map(|i| PrimId::Text(i as u32))
                    .collect(),
                order: u32::from(k),
                level: (kind == Kind::Heading).then_some(1),
                role: None,
                group: None,
            });
        }
    }
    PageIn {
        page: 1,
        size,
        turn: 0,
        texts,
        rules,
        boxes,
        pictures,
        codes,
        given,
        face: FaceIn::Unjudged,
    }
}

/// Reads the page of `data` with the whole engine and checks it; returns the work steps of the
/// read (`None` in a build that does not count them).
pub fn run(data: &[u8]) -> Option<u64> {
    let before = work_steps();
    let handed = decode(data);
    let page = RunOrder::of(&handed).map_or(handed, |o| o.page);
    let limits = Limits::default();
    let none = |_: &str| false;
    let facts = learn(&[FilePage::of(&page)], false, &none);
    let index = FileIndex::new(&facts);
    let (segs, drawn) = segment_page_drawn(&page, &grids(&page.rules), &limits, &|| false);
    let (segs, typed) = match drawn {
        Some(d) => type_page(&page, &d, segs, &facts, &index, &none, &limits),
        None => (segs, BTreeMap::new()),
    };
    let decided = arbitrate(&segs, &typed, &Margins::of(&limits));
    let mut seen = vec![0u32; page.texts.len()];
    let regions: Vec<Region> = decided
        .iter()
        .enumerate()
        .map(|(k, d)| {
            let prims = segs.all[d.seg.0 as usize].prims.clone();
            for p in &prims {
                if let PrimId::Text(t) = *p {
                    seen[t as usize] += 1;
                }
            }
            Region {
                id: RegionId(k as u32),
                kind: d.kind,
                bounds: bounds_of(&page, &prims).unwrap_or(Bounds {
                    x0: f32::NAN,
                    y0: f32::NAN,
                    x1: f32::NAN,
                    y1: f32::NAN,
                }),
                prims,
                page: page.page,
                certainty: Certainty::Rule,
                score: Score(0),
                signals: Vec::new(),
                alternatives: Vec::new(),
                parent: None,
                unsure: Vec::new(),
                host: 0,
            }
        })
        .collect();
    // A usable run stands in exactly one decision, an unusable one in none; the one
    // `Damaged` issue counts the unusable pieces.
    for (t, c) in seen.iter().enumerate() {
        let want = u32::from(page.usable(PrimId::Text(t as u32)));
        assert_eq!(*c, want, "run {t} in {c} decisions: {:?}", page.texts[t]);
    }
    let unusable = page.unusable().len();
    let damaged: Vec<&str> = segs
        .issues
        .iter()
        .filter(|i| i.kind == IssueKind::Damaged)
        .map(|i| i.what.as_str())
        .collect();
    if unusable == 0 {
        assert!(damaged.is_empty(), "{damaged:?}");
    } else {
        assert_eq!(damaged.len(), 1, "{damaged:?}");
        assert!(
            damaged[0].starts_with(&format!(
                "{unusable} {} ",
                if unusable == 1 { "piece" } else { "pieces" }
            )),
            "{} unusable: {}",
            unusable,
            damaged[0]
        );
    }
    let placed = order(&page, &regions);
    let mut places = vec![0u32; regions.len()];
    for id in &placed {
        places[id.0 as usize] += 1;
    }
    assert!(places.iter().all(|c| *c == 1), "a region without one place");
    let steps = before.zip(work_steps()).map(|(b, a)| a - b)?;
    let pieces = page.texts.len()
        + page.rules.len()
        + page.boxes.len()
        + page.pictures.len()
        + page.codes.len();
    let bound = steps_bound(pieces);
    assert!(steps <= bound, "{steps} work steps, bound {bound}");
    Some(steps)
}
