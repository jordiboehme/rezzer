// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Long pictures: overlapping tiles along the long side, and their readings joined at the
//! seams.

use pagevision::model::ImageRule;
use pagevision::prepare::expected_image_tokens;
use pagevision::{BBox, Block, Content, PageResult};

/// The most image tokens one call gets: those of a page at the model size 1408 x 1856, the
/// size pagevision was tuned on. With the 4096 output tokens it stays under
/// `pagevision::model::MAX_CONTEXT_TOKENS`.
pub const TILE_MAX_TOKENS: u32 = 2552;

/// The overlap of two tiles as a share of the tile, rounded up to `ImageRule::multiple`: a
/// line one tile cuts is whole in the next.
pub const TILE_OVERLAP_SHARE: f32 = 0.125;

/// The tiles of a `width` x `height` crop with [`TILE_MAX_TOKENS`] and [`TILE_OVERLAP_SHARE`].
pub fn tiles(width: u32, height: u32, rule: &ImageRule) -> Vec<[u32; 4]> {
    tiles_with(width, height, rule, TILE_MAX_TOKENS, TILE_OVERLAP_SHARE)
}

/// Whether one call takes the crop: the size `prepare_crop` gives it (padded to the grid) has
/// at most `max_tokens` image tokens. A crop under `rule.min_tokens` is scaled up to about
/// that many, which is below the cap.
fn fits(width: u32, height: u32, rule: &ImageRule, max_tokens: u32) -> bool {
    let m = rule.multiple.max(1);
    let (pw, ph) = (
        width.div_ceil(m).saturating_mul(m),
        height.div_ceil(m).saturating_mul(m),
    );
    match expected_image_tokens(pw, ph, rule) {
        Some(tokens) => tokens <= max_tokens,
        None => u64::from(pw / m) * u64::from(ph / m) < u64::from(max_tokens),
    }
}

/// The fewest grid rows a band can have: one to move on by and one to overlap the next band.
/// A crop so wide that its full width leaves fewer is cut side by side.
pub const MIN_BAND_ROWS: u32 = 2;

/// The boxes (`x0, y0, x1, y1` in crop pixels) one call each reads: the whole crop when it
/// fits `max_tokens`, else bands over the full width, so each text line stays whole. Each band
/// has as many grid rows as the cap allows; the next starts `overlap_share` of a band (rounded
/// up to `rule.multiple`) before the end of the last, and the last ends at the crop's end.
///
/// Only a crop so wide that a band would have fewer than [`MIN_BAND_ROWS`] rows is cut into
/// side-by-side pieces first (left to right, each with its own bands). Lines that cross such a
/// cut are cut too: the readings of side-by-side pieces are never joined.
pub fn tiles_with(
    width: u32,
    height: u32,
    rule: &ImageRule,
    max_tokens: u32,
    overlap_share: f32,
) -> Vec<[u32; 4]> {
    let (width, height) = (width.max(1), height.max(1));
    if fits(width, height, rule, max_tokens) {
        return vec![[0, 0, width, height]];
    }
    let m = rule.multiple.max(1);
    let max_columns = (max_tokens / MIN_BAND_ROWS).max(1);
    if width.div_ceil(m) <= max_columns {
        return bands(0, width, height, rule, max_tokens, overlap_share);
    }
    let piece = max_columns.saturating_mul(m);
    let mut out = Vec::new();
    let mut x0 = 0;
    while x0 < width {
        let x1 = x0.saturating_add(piece).min(width);
        if fits(x1 - x0, height, rule, max_tokens) {
            out.push([x0, 0, x1, height]);
        } else {
            out.extend(bands(x0, x1, height, rule, max_tokens, overlap_share));
        }
        x0 = x1;
    }
    out
}

/// Overlapping bands over the columns `x0..x1` of a crop `height` tall.
fn bands(
    x0: u32,
    x1: u32,
    height: u32,
    rule: &ImageRule,
    max_tokens: u32,
    overlap_share: f32,
) -> Vec<[u32; 4]> {
    let m = rule.multiple.max(1);
    let rows = (max_tokens / (x1 - x0).div_ceil(m)).max(1);
    let len = rows.saturating_mul(m).min(height);
    let share = if overlap_share.is_finite() {
        overlap_share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let overlap = ((len as f32 * share) / m as f32).ceil() as u32 * m;
    // At least one grid row forward, so the bands always reach the end.
    let step = len.saturating_sub(overlap).max(m.min(len));
    let mut out = Vec::new();
    let mut start = 0u32;
    loop {
        let end = start.saturating_add(len).min(height);
        out.push([x0, start, x1, end]);
        if end >= height {
            return out;
        }
        start += step;
    }
}

/// `next` after `text`, with the lines `next` repeats from the end of `text` once; at most
/// `max` lines count as repeated. `None` when they share no line at the seam.
fn join_lines(text: &str, next: &str, max: usize) -> Option<String> {
    let a: Vec<&str> = text.lines().collect();
    let b: Vec<&str> = next.lines().collect();
    for k in (1..=a.len().min(b.len()).min(max)).rev() {
        let tail = &a[a.len() - k..];
        let same = tail.iter().zip(&b[..k]).all(|(x, y)| x.trim() == y.trim());
        if same && tail.iter().any(|l| !l.trim().is_empty()) {
            let mut lines = a.clone();
            lines.extend_from_slice(&b[k..]);
            return Some(lines.join("\n"));
        }
    }
    None
}

/// A block box on the grid of a tile, on the grid of the whole crop.
fn on_crop(b: BBox, tile: [u32; 4], width: u32, height: u32) -> BBox {
    let map = |v: u16, lo: u32, hi: u32, size: u32| -> u16 {
        let px = u64::from(lo) + u64::from(v) * u64::from(hi - lo) / 1000;
        (px * 1000 / u64::from(size.max(1))).min(1000) as u16
    };
    BBox {
        x0: map(b.x0, tile[0], tile[2], width),
        y0: map(b.y0, tile[1], tile[3], height),
        x1: map(b.x1, tile[0], tile[2], width),
        y1: map(b.y1, tile[1], tile[3], height),
    }
}

fn union(a: BBox, b: BBox) -> BBox {
    BBox {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

/// A block of a band with its rows in crop pixels, `top..bottom`.
struct Placed {
    block: Block,
    top: u64,
    bottom: u64,
}

fn place(block: Block, tile: [u32; 4], width: u32, height: u32) -> Placed {
    let (t0, th) = (u64::from(tile[1]), u64::from(tile[3] - tile[1]));
    let top = t0 + u64::from(block.bbox.y0) * th / 1000;
    let bottom = t0 + (u64::from(block.bbox.y1) * th).div_ceil(1000);
    let block = Block {
        bbox: on_crop(block.bbox, tile, width, height),
        ..block
    };
    Placed { block, top, bottom }
}

/// The rows two bands share, `start..end` in crop pixels.
type Band = (u64, u64);

fn in_band(top: u64, bottom: u64, band: Band) -> bool {
    top < band.1 && bottom > band.0
}

/// How many lines of a paragraph at the end (`from_end`) or the start lie in `band`, with its
/// lines spread evenly over the block's rows: only those can have been read by both bands.
fn lines_in_band(p: &Placed, lines: usize, band: Band, from_end: bool) -> usize {
    let n = lines.max(1) as u64;
    let h = p.bottom.saturating_sub(p.top);
    let line = |i: u64| (p.top + i * h / n, p.top + (i + 1) * h / n);
    let order: Vec<u64> = if from_end {
        (0..n).rev().collect()
    } else {
        (0..n).collect()
    };
    order
        .into_iter()
        .take_while(|&i| {
            let (t, b) = line(i);
            in_band(t, b, band)
        })
        .count()
}

/// Adds the blocks of the next band. Only what lies in the rows both bands share can repeat:
/// blocks at the end of the last band and the start of the next with the same text there are
/// kept once, and a paragraph cut by the seam is joined with the lines it repeats there once.
/// Anything outside the shared rows is kept, even with the same text: a line read twice is
/// better than a value lost.
///
/// Returns true when the seam is unsure: both bands have blocks in the shared rows, but no
/// block and no line there matched, so both copies are kept and a line near the seam may
/// appear twice.
fn append(blocks: &mut Vec<Placed>, mut next: Vec<Placed>, band: Band) -> bool {
    let key = |p: &Placed| p.block.markdown.trim().to_string();
    let tail_in = blocks
        .iter()
        .rev()
        .take_while(|p| in_band(p.top, p.bottom, band))
        .count();
    let head_in = next
        .iter()
        .take_while(|p| in_band(p.top, p.bottom, band))
        .count();
    let repeated = (1..=tail_in.min(head_in)).rev().find(|&k| {
        let tail = &blocks[blocks.len() - k..];
        tail.iter().zip(&next[..k]).all(|(x, y)| key(x) == key(y))
            && tail.iter().any(|x| !key(x).is_empty())
    });
    if let Some(k) = repeated {
        next.drain(..k);
    }
    let mut joined_lines = false;
    if let (Some(last), Some(first)) = (blocks.last_mut(), next.first())
        && let (Content::Paragraph { text: a }, Content::Paragraph { text: b }) =
            (&last.block.content, &first.block.content)
    {
        let max = lines_in_band(last, a.lines().count(), band, true).min(lines_in_band(
            first,
            b.lines().count(),
            band,
            false,
        ));
        if let Some(joined) = join_lines(a, b, max) {
            last.block.bbox = union(last.block.bbox, first.block.bbox);
            last.block.certainty = last.block.certainty.min(first.block.certainty);
            last.block.markdown = joined.clone();
            last.block.content = Content::Paragraph { text: joined };
            last.top = last.top.min(first.top);
            last.bottom = last.bottom.max(first.bottom);
            next.remove(0);
            joined_lines = true;
        }
    }
    blocks.extend(next);
    tail_in > 0 && head_in > 0 && repeated.is_none() && !joined_lines
}

/// One reading of a crop from the readings of its tiles (`tile` boxes in crop pixels), in
/// tile order. Tiles without a reading are left out; `None` when none has one. Bands of the
/// same columns are joined at their seams; side-by-side pieces are kept apart, one after the
/// other, never joined. The flag is true when a seam was unsure (see [`append`]).
pub(crate) fn join_tiles(
    parts: Vec<([u32; 4], PageResult)>,
    width: u32,
    height: u32,
) -> Option<(PageResult, bool)> {
    let mut parts = parts.into_iter();
    let (first_tile, mut joined) = parts.next()?;
    let mut done: Vec<Block> = Vec::new();
    let mut column: Vec<Placed> = std::mem::take(&mut joined.blocks)
        .into_iter()
        .map(|b| place(b, first_tile, width, height))
        .collect();
    let mut last_tile = first_tile;
    let mut unsure = false;
    for (tile, part) in parts {
        let placed: Vec<Placed> = part
            .blocks
            .into_iter()
            .map(|b| place(b, tile, width, height))
            .collect();
        let same_columns = (tile[0], tile[2]) == (last_tile[0], last_tile[2]);
        if same_columns && tile[1] < last_tile[3] {
            unsure |= append(
                &mut column,
                placed,
                (u64::from(tile[1]), u64::from(last_tile[3])),
            );
        } else if same_columns {
            column.extend(placed);
        } else {
            done.extend(column.drain(..).map(|p| p.block));
            column = placed;
        }
        last_tile = tile;
        joined.truncated |= part.truncated;
        let (s, t) = (&mut joined.stats, &part.stats);
        s.prompt_tokens += t.prompt_tokens;
        s.image_tokens += t.image_tokens;
        s.output_tokens += t.output_tokens;
        s.encode_ms += t.encode_ms;
        s.decode_ms += t.decode_ms;
        joined.raw = match (joined.raw.take(), part.raw) {
            (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
            (a, b) => a.or(b),
        };
    }
    done.extend(column.into_iter().map(|p| p.block));
    joined.blocks = done;
    joined.width_px = width;
    joined.height_px = height;
    joined.markdown = joined
        .blocks
        .iter()
        .map(|b| b.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some((joined, unsure))
}

/// The note of a reading whose seam did not join: the text in the rows two pieces share did not
/// match, so both copies were kept.
pub const SEAM_UNSURE: &str = "The picture is too large for one model call, so it was read in overlapping pieces. At a seam the pieces did not match, so both were kept: lines near a seam may appear twice.";

/// The note of a reading from side-by-side pieces; `{n}` is their count.
pub const SIDE_BY_SIDE: &str = "The picture is too wide for one band, so it was read in {n} side-by-side pieces. The text of each piece follows the one before it; lines that cross from one piece to the next are cut and not joined.";

/// The number of side-by-side pieces of the tiles.
pub(crate) fn pieces(boxes: &[[u32; 4]]) -> usize {
    1 + boxes
        .windows(2)
        .filter(|w| (w[0][0], w[0][2]) != (w[1][0], w[1][2]))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pagevision::model::QWEN35_4B;

    const RULE: ImageRule = QWEN35_4B.image;

    fn tokens(b: &[u32; 4]) -> u32 {
        (b[2] - b[0]).div_ceil(32) * (b[3] - b[1]).div_ceil(32)
    }

    #[test]
    fn a_small_crop_is_one_tile() {
        // Under the minimum it is scaled up to about 1024 tokens, which fits.
        assert_eq!(tiles(50, 50, &RULE), [[0, 0, 50, 50]]);
        assert_eq!(tiles(3000, 100, &RULE), [[0, 0, 3000, 100]]);
        assert!(RULE.min_tokens < TILE_MAX_TOKENS as i32);
    }

    #[test]
    fn a_wide_picture_is_cut_in_bands() {
        let boxes = tiles(9000, 400, &RULE);
        assert!(boxes.len() >= 2, "{boxes:?}");
        assert!(boxes.iter().all(|b| b[0] == 0 && b[2] == 9000));
        assert_eq!(boxes[0][1], 0);
        assert_eq!(boxes.last().unwrap()[3], 400);
        assert!(boxes.windows(2).all(|w| w[1][1] < w[0][3]));
        assert_eq!(pieces(&boxes), 1);
    }

    #[test]
    fn every_tile_fits_and_the_tiles_cover_the_crop() {
        for (w, h) in [(400, 30_000), (2000, 2000), (1500, 5000), (33, 100_000)] {
            let boxes = tiles(w, h, &RULE);
            assert!(
                boxes.iter().all(|b| tokens(b) <= TILE_MAX_TOKENS),
                "{w}x{h}"
            );
            assert!(boxes.windows(2).all(|p| p[1][1] < p[0][3]), "{w}x{h}");
            assert!(boxes.iter().all(|b| b[0] == 0 && b[2] == w), "{w}x{h}");
            assert_eq!(boxes.last().unwrap()[3], h);
        }
    }

    #[test]
    fn seams_join_once() {
        assert_eq!(join_lines("a\nb", "b\nc", 9).as_deref(), Some("a\nb\nc"));
        assert_eq!(
            join_lines("a\nb\nc", "b\nc\nd", 9).as_deref(),
            Some("a\nb\nc\nd")
        );
        assert_eq!(join_lines("a\nb\nc", "b\nc\nd", 1), None);
        assert_eq!(join_lines("a\nb", "c\nd", 9), None);
        assert_eq!(join_lines("a\n", "\nb", 9), None);
        assert_eq!(join_lines("a\nb", "b\nc", 0), None);
    }

    #[test]
    fn a_repeated_block_in_the_overlap_is_kept_once() {
        let heading = |y0, y1| Block {
            content: Content::Heading {
                level: 2,
                text: "Part".into(),
            },
            markdown: "## Part".into(),
            ..para("", y0, y1)
        };
        // The heading lies at px 920 to 980, inside the overlap 900 to 1000 of both bands.
        let out = joined(
            vec![
                (
                    [0, 0, 100, 1000],
                    vec![para("x", 0, 900), heading(920, 980)],
                ),
                (
                    [0, 900, 100, 2000],
                    vec![heading(18, 72), para("y", 100, 1000)],
                ),
            ],
            100,
            2000,
        );
        assert_eq!(out, ["x", "## Part", "y"]);
    }

    #[test]
    fn block_boxes_move_to_the_crop_grid() {
        let b = BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 500,
        };
        let moved = on_crop(b, [0, 1000, 400, 2000], 400, 2000);
        assert_eq!(
            (moved.x0, moved.y0, moved.x1, moved.y1),
            (0, 500, 1000, 750)
        );
    }

    fn para(text: &str, y0: u16, y1: u16) -> Block {
        Block {
            bbox: BBox {
                x0: 0,
                y0,
                x1: 1000,
                y1,
            },
            certainty: 0.9,
            content: Content::Paragraph {
                text: text.to_string(),
            },
            markdown: text.to_string(),
        }
    }

    fn reading(blocks: Vec<Block>) -> PageResult {
        PageResult {
            width_px: 0,
            height_px: 0,
            markdown: String::new(),
            blocks,
            truncated: false,
            stats: Default::default(),
            fingerprint: Default::default(),
            raw: None,
        }
    }

    fn joined(parts: Vec<([u32; 4], Vec<Block>)>, w: u32, h: u32) -> Vec<String> {
        let parts = parts.into_iter().map(|(t, b)| (t, reading(b))).collect();
        join_tiles(parts, w, h)
            .unwrap()
            .0
            .blocks
            .iter()
            .map(|b| b.markdown.clone())
            .collect()
    }

    #[test]
    fn the_seam_drops_no_more_than_the_overlap_holds() {
        // Tile 1 reads 12 "Yes" lines over 1000 px, tile 2 starts 100 px before its end and
        // reads 11: only the line in the 100 px overlap is read twice; the longest match
        // (11 lines) would lose 10 values.
        let yes = |n: usize| vec!["Yes"; n].join("\n");
        let out = joined(
            vec![
                ([0, 0, 100, 1000], vec![para(&yes(12), 0, 1000)]),
                ([0, 900, 100, 2000], vec![para(&yes(11), 0, 1000)]),
            ],
            100,
            2000,
        );
        assert_eq!(out, [yes(22)]);
    }

    #[test]
    fn a_repeated_line_outside_the_overlap_stays_twice() {
        // The overlap (px 900 to 1000) holds no text: "Total" printed twice is kept twice.
        let out = joined(
            vec![
                ([0, 0, 100, 1000], vec![para("x\nTotal", 0, 500)]),
                ([0, 900, 100, 2000], vec![para("Total\ny", 500, 1000)]),
            ],
            100,
            2000,
        );
        assert_eq!(out, ["x\nTotal", "Total\ny"]);
        let out = joined(
            vec![
                (
                    [0, 0, 100, 1000],
                    vec![para("x", 0, 400), para("Total", 400, 500)],
                ),
                (
                    [0, 900, 100, 2000],
                    vec![para("Total", 500, 600), para("y", 600, 1000)],
                ),
            ],
            100,
            2000,
        );
        assert_eq!(out, ["x", "Total", "Total", "y"]);
    }

    #[test]
    fn a_landscape_crop_is_cut_in_full_width_bands() {
        let boxes = tiles(3000, 2000, &RULE);
        assert!(boxes.len() >= 2, "{boxes:?}");
        assert!(boxes.iter().all(|b| b[0] == 0 && b[2] == 3000), "{boxes:?}");
        assert!(boxes.iter().all(|b| tokens(b) <= TILE_MAX_TOKENS));
        assert_eq!(boxes.last().unwrap()[3], 2000);
    }

    #[test]
    fn side_by_side_only_when_no_band_fits() {
        // A cap of 12 tokens: 6 columns still give a band of two rows, 7 do not.
        let bands = tiles_with(6 * 32, 320, &RULE, 12, TILE_OVERLAP_SHARE);
        assert!(bands.iter().all(|b| b[0] == 0 && b[2] == 192), "{bands:?}");
        assert_eq!(pieces(&bands), 1);
        let cut = tiles_with(7 * 32, 320, &RULE, 12, TILE_OVERLAP_SHARE);
        assert_eq!(pieces(&cut), 2, "{cut:?}");
        assert!(cut.iter().all(|b| tokens(b) <= 12), "{cut:?}");
        assert_eq!(cut.iter().map(|b| b[2]).max(), Some(224));
        // Each piece is in bands of at least MIN_BAND_ROWS rows, or the rest of the crop.
        assert!(
            cut.iter()
                .all(|b| b[3] - b[1] >= MIN_BAND_ROWS * 32 || b[3] == 320)
        );
    }

    #[test]
    fn side_by_side_pieces_are_not_joined() {
        let out = joined(
            vec![
                ([0, 0, 100, 1000], vec![para("a\nb", 0, 1000)]),
                ([100, 0, 200, 1000], vec![para("b\nc", 0, 1000)]),
            ],
            200,
            1000,
        );
        assert_eq!(out, ["a\nb", "b\nc"]);
    }
}
