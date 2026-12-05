// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vision step: each selected target through the engine, one call at a time.

use std::fmt;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use image::{ImageFormat, RgbImage};
use pagevision::model::QWEN35_4B;
use pagevision::prepare::{CROP_MARGIN, decode_on_white};
use pagevision::{
    BBox, Fingerprint, PageError, PageResult, Region, RegionKind, StopHook, StopReason,
};
use rezzer_limits::CancelToken;
use rezzer_model::{TargetKind, VisionTarget};

use crate::tiles::{SEAM_UNSURE, SIDE_BY_SIDE, join_tiles, pieces, tiles};
use crate::{Selected, VisionCache, VisionClock, VisionEngine};

/// How the step runs.
#[derive(Debug, Clone)]
pub struct StepOptions {
    /// How long one engine call may run before the watchdog stops it.
    pub call_timeout: Duration,
    pub clock: VisionClock,
    pub cancel: CancelToken,
}

/// One progress report: `progress` of `total` targets, and what happens.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionProgress {
    pub progress: f64,
    pub total: usize,
    pub message: String,
}

/// What the first progress report of a vision run says: the file was read and the model calls
/// begin. Its progress is 0 and its total the number of targets.
pub const READ_DONE: &str = "read done";

/// Where progress goes.
pub type ProgressFn = Arc<dyn Fn(VisionProgress) + Send + Sync>;

/// Why a target has no reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetFailure {
    /// The watchdog stopped a call that ran past the call timeout.
    Watchdog,
    /// The job was cancelled.
    Cancelled,
    /// The model cannot take the picture at this size.
    RefusedSize(String),
    /// The engine failed.
    Model(String),
    /// The model gave no text.
    Empty,
}

impl fmt::Display for TargetFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TargetFailure::Watchdog => {
                f.write_str("the model call ran past its time limit and was stopped")
            }
            TargetFailure::Cancelled => f.write_str("the vision job was cancelled"),
            TargetFailure::RefusedSize(e) => {
                write!(f, "the model cannot take the picture at this size: {e}")
            }
            TargetFailure::Model(e) => write!(f, "the model failed: {e}"),
            TargetFailure::Empty => f.write_str("the model gave no text"),
        }
    }
}

/// What came of one target.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetOutcome {
    pub target: VisionTarget,
    pub result: Result<PageResult, TargetFailure>,
    /// What a reader of the result must know about how it was read, for example that the
    /// picture was read in side-by-side pieces whose lines are not joined.
    pub notes: Vec<String>,
}

/// What the step did: the outcomes in the order read, and what the selection left out.
#[derive(Debug, Clone, PartialEq)]
pub struct StepReport {
    /// The engine's model id.
    pub model: String,
    pub outcomes: Vec<TargetOutcome>,
    pub skipped: Vec<(String, String)>,
    pub unknown: Vec<String>,
    /// Every target of the file that needs vision, as `(id, part)` ([`Selected::needed`]).
    pub needed: Vec<(String, String)>,
}

/// Reads each selected target with `engine`, in order, one call at a time.
///
/// - A scan page: the detectors propose its regions (`regions`), then `read` gets them.
/// - Any other target: its box grown by pagevision's `CROP_MARGIN` is cut from the render and
///   sent as the page, with one region over all of it (a drawing for a picture or diagram, text
///   for a table or region), so no call sees more than the target. A crop over
///   [`crate::TILE_MAX_TOKENS`] is read in overlapping tiles ([`tiles`]) whose readings are
///   joined.
///
/// Each call has its own watchdog: its stop hook says `Deadline` once the clock passes the
/// call's start plus `call_timeout`, and `Cancelled` once the job is cancelled. The job goes on
/// after a watchdog stop; after a cancel every target left is `Cancelled` without a call.
///
/// With a `cache`, each call (a tile is a call) first looks up its exact input, and a reading
/// with text is stored after the call. A failure is never stored.
pub fn run_step(
    selected: Selected,
    engine: &mut dyn VisionEngine,
    opts: &StepOptions,
    cache: Option<&VisionCache>,
    progress: &ProgressFn,
) -> StepReport {
    let model = engine.model_id().to_string();
    let cache = cache.map(|cache| Cached {
        cache,
        fingerprint: engine.fingerprint(),
    });
    let cache = cache.as_ref();
    let total = selected.read.len();
    let mut outcomes = Vec::with_capacity(total);
    let mut cancelled = false;
    for (i, target) in selected.read.into_iter().enumerate() {
        cancelled |= opts.cancel.is_cancelled();
        if cancelled {
            outcomes.push(TargetOutcome {
                target,
                result: Err(TargetFailure::Cancelled),
                notes: Vec::new(),
            });
            continue;
        }
        let head = format!("vision {} of {total}: {}", i + 1, target.part);
        tell(progress, i as f64 + 0.5, total, head.clone());
        let mut notes = Vec::new();
        let result = read_target(&target, engine, opts, cache, &mut notes);
        let message = match &result {
            Ok(_) => format!("{head} done"),
            Err(why) => format!("{head} failed: {why}"),
        };
        tell(progress, (i + 1) as f64, total, message);
        cancelled |= result == Err(TargetFailure::Cancelled);
        outcomes.push(TargetOutcome {
            target,
            result,
            notes,
        });
    }
    StepReport {
        model,
        outcomes,
        skipped: selected.skipped,
        unknown: selected.unknown,
        needed: selected.needed,
    }
}

fn tell(progress: &ProgressFn, at: f64, total: usize, message: String) {
    progress(VisionProgress {
        progress: at,
        total,
        message,
    });
}

/// What an engine error means for the target.
fn failure(e: PageError) -> TargetFailure {
    match e {
        PageError::Stopped(StopReason::Deadline) => TargetFailure::Watchdog,
        PageError::Stopped(StopReason::Cancelled) => TargetFailure::Cancelled,
        e @ (PageError::UnknownImageSize { .. } | PageError::ImageTokens { .. }) => {
            TargetFailure::RefusedSize(e.to_string())
        }
        // pagevision says so when no region gave a block: the model gave no text.
        PageError::Unreadable { .. } => TargetFailure::Empty,
        e => TargetFailure::Model(e.to_string()),
    }
}

/// The cache of a step and the fingerprint its keys are made with.
struct Cached<'a> {
    cache: &'a VisionCache,
    fingerprint: Fingerprint,
}

/// One engine call under its own watchdog, after a look into the cache.
fn call(
    engine: &mut dyn VisionEngine,
    png: &[u8],
    regions: &[Region],
    opts: &StepOptions,
    cache: Option<&Cached<'_>>,
) -> Result<PageResult, TargetFailure> {
    if opts.cancel.is_cancelled() {
        return Err(TargetFailure::Cancelled);
    }
    let key = cache.map(|c| VisionCache::key(png, regions, &c.fingerprint));
    if let (Some(c), Some(key)) = (cache, &key)
        && let Some(hit) = c.cache.get(key)
    {
        return Ok(hit);
    }
    let deadline = opts.clock.now().saturating_add(opts.call_timeout);
    let (clock, cancel) = (opts.clock.clone(), opts.cancel.clone());
    let stop = StopHook::new(move || {
        if cancel.is_cancelled() {
            Some(StopReason::Cancelled)
        } else if clock.now() > deadline {
            Some(StopReason::Deadline)
        } else {
            None
        }
    });
    let result = engine.read(png, regions, &stop).map_err(failure)?;
    // Only a reading with text is kept: a reading with none is no reading, and a failure
    // returned above.
    if let (Some(c), Some(key)) = (cache, &key)
        && has_text(&result)
    {
        c.cache.put(key, &result);
    }
    Ok(result)
}

/// A reading with no text is no reading.
fn has_text(r: &PageResult) -> bool {
    r.blocks.iter().any(|b| !b.markdown.trim().is_empty())
}

fn read_target(
    target: &VisionTarget,
    engine: &mut dyn VisionEngine,
    opts: &StepOptions,
    cache: Option<&Cached<'_>>,
    notes: &mut Vec<String>,
) -> Result<PageResult, TargetFailure> {
    let kind = match target.kind {
        TargetKind::ScanPage => None,
        TargetKind::Picture | TargetKind::Diagram => Some(RegionKind::Drawing),
        TargetKind::Table | TargetKind::Region => Some(RegionKind::Text),
    };
    let result = match (kind, target.bbox_px) {
        (None, None) => scan(engine, &target.render.0, opts, cache),
        (None, Some(b)) => {
            let crop = cut(&target.render.0, Some(b))?;
            scan(engine, &encode(&crop)?, opts, cache)
        }
        (Some(kind), b) => read_crop(engine, &cut(&target.render.0, b)?, kind, opts, cache, notes),
    }?;
    if has_text(&result) {
        Ok(result)
    } else {
        Err(TargetFailure::Empty)
    }
}

/// A page Rezzer cannot read: the detectors find the regions, the model reads only those.
fn scan(
    engine: &mut dyn VisionEngine,
    png: &[u8],
    opts: &StepOptions,
    cache: Option<&Cached<'_>>,
) -> Result<PageResult, TargetFailure> {
    let regions = engine.regions(png).map_err(failure)?;
    call(engine, png, &regions.regions, opts, cache)
}

/// The render, or its box grown by `CROP_MARGIN` and clipped to the render, as pagevision
/// grows a region crop.
fn cut(png: &[u8], bbox: Option<[u32; 4]>) -> Result<RgbImage, TargetFailure> {
    let (raw, w, h) = decode_on_white(png).map_err(failure)?;
    let page = RgbImage::from_raw(w, h, raw)
        .ok_or_else(|| TargetFailure::Model("the render did not decode".to_string()))?;
    let Some(b) = bbox else {
        return Ok(page);
    };
    let x0 = b[0].min(w.saturating_sub(1)).saturating_sub(CROP_MARGIN);
    let y0 = b[1].min(h.saturating_sub(1)).saturating_sub(CROP_MARGIN);
    let x1 = b[2].saturating_add(CROP_MARGIN).min(w).max(x0 + 1);
    let y1 = b[3].saturating_add(CROP_MARGIN).min(h).max(y0 + 1);
    Ok(image::imageops::crop_imm(&page, x0, y0, x1 - x0, y1 - y0).to_image())
}

fn encode(img: &RgbImage) -> Result<Vec<u8>, TargetFailure> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| TargetFailure::Model(format!("cannot encode the crop: {e}")))?;
    Ok(out)
}

/// A crop read as the page, with one region over all of it; in tiles when it is too large
/// for one call. A tile without text adds nothing; any other failure fails the target. A crop
/// read in side-by-side pieces gets the [`SIDE_BY_SIDE`] note, one with a seam whose text did
/// not match the [`SEAM_UNSURE`] note.
fn read_crop(
    engine: &mut dyn VisionEngine,
    crop: &RgbImage,
    kind: RegionKind,
    opts: &StepOptions,
    cache: Option<&Cached<'_>>,
    notes: &mut Vec<String>,
) -> Result<PageResult, TargetFailure> {
    let region = Region {
        bbox: BBox {
            x0: 0,
            y0: 0,
            x1: 1000,
            y1: 1000,
        },
        kind,
        certainty: 1.0,
        note: None,
    };
    let regions = [region];
    let (w, h) = crop.dimensions();
    let boxes = tiles(w, h, &QWEN35_4B.image);
    if let [_] = boxes[..] {
        return call(engine, &encode(crop)?, &regions, opts, cache);
    }
    let n = pieces(&boxes);
    let mut parts = Vec::with_capacity(boxes.len());
    for b in boxes {
        let tile = image::imageops::crop_imm(crop, b[0], b[1], b[2] - b[0], b[3] - b[1]).to_image();
        match call(engine, &encode(&tile)?, &regions, opts, cache) {
            Ok(r) if has_text(&r) => parts.push((b, r)),
            Ok(_) | Err(TargetFailure::Empty) => {}
            Err(e) => return Err(e),
        }
    }
    let (joined, unsure) = join_tiles(parts, w, h).ok_or(TargetFailure::Empty)?;
    if n > 1 {
        notes.push(SIDE_BY_SIDE.replace("{n}", &n.to_string()));
    }
    if unsure {
        notes.push(SEAM_UNSURE.to_string());
    }
    Ok(joined)
}
