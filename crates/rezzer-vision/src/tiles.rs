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

/// The boxes (`x0, y0, x1, y1` in crop pixels) one call each reads: the whole crop when it
/// fits `max_tokens`, else tiles along the long side over the whole short side. Each tile has
/// as many grid rows as the cap allows; the next starts `overlap_share` of a tile (rounded up
/// to `rule.multiple`) before the end of the last, and the last ends at the crop's end.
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
    let vertical = height >= width;
    let (long, short) = if vertical {
        (height, width)
    } else {
        (width, height)
    };
    let rows = (max_tokens / short.div_ceil(m)).max(1);
    let len = rows.saturating_mul(m).min(long);
    let share = if overlap_share.is_finite() {
        overlap_share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let overlap = ((len as f32 * share) / m as f32).ceil() as u32 * m;
    // At least one grid row forward, so the tiles always reach the end.
    let step = len.saturating_sub(overlap).max(m.min(len));
    let mut out = Vec::new();
    let mut start = 0u32;
    loop {
        let end = start.saturating_add(len).min(long);
        out.push(if vertical {
            [0, start, width, end]
        } else {
            [start, 0, end, height]
        });
        if end >= long {
            return out;
        }
        start += step;
    }
}

/// `next` after `text`, with the lines `next` repeats from the end of `text` once; `None` when
/// they share no line at the seam.
fn join_lines(text: &str, next: &str) -> Option<String> {
    let a: Vec<&str> = text.lines().collect();
    let b: Vec<&str> = next.lines().collect();
    for k in (1..=a.len().min(b.len())).rev() {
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

/// Adds the blocks of the next tile: blocks that repeat the last blocks so far are dropped,
/// and a paragraph cut by the seam is joined with the lines both tiles read once.
fn append(blocks: &mut Vec<Block>, mut next: Vec<Block>) {
    let key = |b: &Block| b.markdown.trim().to_string();
    let repeated = (1..=blocks.len().min(next.len())).rev().find(|&k| {
        let tail = &blocks[blocks.len() - k..];
        tail.iter().zip(&next[..k]).all(|(x, y)| key(x) == key(y))
            && tail.iter().any(|x| !key(x).is_empty())
    });
    if let Some(k) = repeated {
        next.drain(..k);
    }
    if let (Some(last), Some(first)) = (blocks.last_mut(), next.first())
        && let (Content::Paragraph { text: a }, Content::Paragraph { text: b }) =
            (&last.content, &first.content)
        && let Some(joined) = join_lines(a, b)
    {
        last.bbox = union(last.bbox, first.bbox);
        last.certainty = last.certainty.min(first.certainty);
        last.markdown = joined.clone();
        last.content = Content::Paragraph { text: joined };
        next.remove(0);
    }
    blocks.extend(next);
}

/// One reading of a crop from the readings of its tiles (`tile` boxes in crop pixels), in
/// tile order. Tiles without a reading are left out; `None` when none has one.
pub(crate) fn join_tiles(
    parts: Vec<([u32; 4], PageResult)>,
    width: u32,
    height: u32,
) -> Option<PageResult> {
    let mut parts = parts.into_iter();
    let (tile, first) = parts.next()?;
    let mut joined = first;
    for b in &mut joined.blocks {
        b.bbox = on_crop(b.bbox, tile, width, height);
    }
    joined.width_px = width;
    joined.height_px = height;
    for (tile, mut part) in parts {
        for b in &mut part.blocks {
            b.bbox = on_crop(b.bbox, tile, width, height);
        }
        append(&mut joined.blocks, part.blocks);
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
    joined.markdown = joined
        .blocks
        .iter()
        .map(|b| b.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(joined)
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
    fn a_wide_picture_is_cut_across() {
        let boxes = tiles(9000, 400, &RULE);
        assert!(boxes.len() >= 2, "{boxes:?}");
        assert!(boxes.iter().all(|b| b[1] == 0 && b[3] == 400));
        assert_eq!(boxes[0][0], 0);
        assert_eq!(boxes.last().unwrap()[2], 9000);
        assert!(boxes.windows(2).all(|w| w[1][0] < w[0][2]));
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
            assert_eq!(boxes.last().unwrap()[3], h);
        }
    }

    #[test]
    fn seams_join_once() {
        assert_eq!(join_lines("a\nb", "b\nc").as_deref(), Some("a\nb\nc"));
        assert_eq!(
            join_lines("a\nb\nc", "b\nc\nd").as_deref(),
            Some("a\nb\nc\nd")
        );
        assert_eq!(join_lines("a\nb", "c\nd"), None);
        assert_eq!(join_lines("a\n", "\nb"), None);
    }

    #[test]
    fn a_repeated_block_at_the_seam_is_dropped() {
        let block = |content: Content, markdown: &str| Block {
            bbox: BBox {
                x0: 0,
                y0: 0,
                x1: 1000,
                y1: 1000,
            },
            certainty: 0.9,
            content,
            markdown: markdown.to_string(),
        };
        let heading = || {
            block(
                Content::Heading {
                    level: 2,
                    text: "Part".into(),
                },
                "## Part",
            )
        };
        let mut blocks = vec![
            block(Content::Paragraph { text: "x".into() }, "x"),
            heading(),
        ];
        append(
            &mut blocks,
            vec![
                heading(),
                block(Content::Paragraph { text: "y".into() }, "y"),
            ],
        );
        let md: Vec<&str> = blocks.iter().map(|b| b.markdown.as_str()).collect();
        assert_eq!(md, ["x", "## Part", "y"]);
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
}
