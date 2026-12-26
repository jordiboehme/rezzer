// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The page handle (feature `engine`): the detectors for the regions, Qwen for their content.
//! Qwen reads the text and the diagrams from the whole page and describes sketches from their
//! crops.

use std::sync::{Mutex, PoisonError};

use image::RgbImage;
use sha2::{Digest, Sha256};

use crate::assemble::{RegionAnswer, assemble};
use crate::detect::Detectors;
use crate::error::PageError;
use crate::llama::{Generation, RunOptions, VisionModel};
use crate::model::{ModelFiles, OwnFiles, QWEN35_4B};
use crate::parse::{
    DrawingClass, assign_blocks, close_fences, drop_cut_section, drop_page_text_description,
    mermaid_sections, parse_class, split_text, without_image_links,
};
use crate::prepare::{
    LARGE_WRITING_PIXELS, Prepared, blank_boxes, decode_on_white, grid_to_px, page_scale,
    prepare_crop, prepare_page,
};
use crate::prompts;
use crate::stop::StopHook;
use crate::textdet::TextLine;
pub use crate::textpass::POSSIBLE_TEXT_NOTE;
use crate::textpass::{TextScope, plan_text, visible_heights};
use crate::types::{Fingerprint, PageResult, Region, RegionKind, Regions, Stats};

/// The output budget of the classifier: one word.
const CLASSIFY_MAX_TOKENS: u32 = 4;

/// The two detectors and the vision model, loaded once and used for many pages.
#[derive(Debug)]
pub struct PageVision {
    detectors: Detectors,
    model: VisionModel,
    /// The text lines of the last page, with the SHA-256 of its PNG: `regions` finds them, and
    /// the read of the same page needs them again for its size.
    last_lines: Mutex<Option<([u8; 32], Vec<TextLine>)>>,
}

fn add_stats(sum: &mut Stats, s: &Stats) {
    sum.prompt_tokens += s.prompt_tokens;
    sum.image_tokens += s.image_tokens;
    sum.output_tokens += s.output_tokens;
    sum.encode_ms += s.encode_ms;
    sum.decode_ms += s.decode_ms;
}

/// The answer to use: without an open fence when the guard cut it.
fn closed(g: &Generation) -> String {
    if g.repeat.is_some() {
        close_fences(&g.text)
    } else {
        g.text.clone()
    }
}

/// The factor for a whole-page read ([`page_scale`]) from the text lines that `writing` finds.
/// `writing` can take seconds, so it runs only when the page is large enough to be read smaller
/// and the hook does not stop the read. The size only saves time: when `writing` fails, the page
/// keeps its own size and the read goes on.
fn scale_from_writing(
    (width, height): (u32, u32),
    blanked_px: &[[u32; 4]],
    stop: &StopHook,
    log: &mut String,
    writing: impl FnOnce() -> Result<Vec<TextLine>, PageError>,
) -> Result<f64, PageError> {
    if f64::from(width) * f64::from(height) <= LARGE_WRITING_PIXELS {
        return Ok(1.);
    }
    if let Some(reason) = stop.check() {
        return Err(PageError::Stopped(reason));
    }
    match writing() {
        Ok(lines) => Ok(page_scale(
            width,
            height,
            &visible_heights(&lines, blanked_px),
        )),
        Err(e) => {
            log.push_str(&format!(
                "--- no text lines, the page keeps its size: {e}\n"
            ));
            Ok(1.)
        }
    }
}

impl PageVision {
    /// Loads the four model files. A missing file is `PageError::ModelMissing` with its path; a file
    /// of another size than the pinned one is `PageError::ModelSize`.
    pub fn load(files: &ModelFiles, opts: RunOptions) -> Result<Self, PageError> {
        Self::load_with(files, OwnFiles::default(), opts)
    }

    /// [`load`](Self::load), but the files named in `own` may have any size. The template, the
    /// prompts and the image rules stay those of the pinned model, so an own file has to be a Qwen
    /// of the same kind, for example another quantization. [`fingerprint`](Self::fingerprint) still
    /// names the pinned files.
    pub fn load_with(
        files: &ModelFiles,
        own: OwnFiles,
        opts: RunOptions,
    ) -> Result<Self, PageError> {
        files.check_sizes_with(own)?;
        Ok(Self {
            detectors: Detectors::load(&files.layout, &files.text_det)?,
            model: VisionModel::load_paths(&QWEN35_4B, &files.model, &files.mmproj, opts)?,
            last_lines: Mutex::new(None),
        })
    }

    /// The regions of a PNG page, in reading order.
    pub fn regions(&self, png: &[u8]) -> Result<Regions, PageError> {
        let (regions, lines) = self.detectors.regions_and_writing(png)?;
        self.keep_lines(Sha256::digest(png).into(), lines);
        Ok(regions)
    }

    fn keep_lines(&self, page: [u8; 32], lines: Vec<TextLine>) {
        *self
            .last_lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((page, lines));
    }

    /// The factor for a read of the whole page with the given pixel boxes blanked
    /// ([`scale_from_writing`]), from the text lines of the page.
    fn read_scale(
        &self,
        png: &[u8],
        page: &RgbImage,
        blanked_px: &[[u32; 4]],
        stop: &StopHook,
        log: &mut String,
    ) -> Result<f64, PageError> {
        scale_from_writing(page.dimensions(), blanked_px, stop, log, || {
            let hash: [u8; 32] = Sha256::digest(png).into();
            let known = self
                .last_lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .filter(|(page, _)| *page == hash)
                .map(|(_, lines)| lines.clone());
            if let Some(lines) = known {
                return Ok(lines);
            }
            let lines = self.detectors.writing(png)?;
            self.keep_lines(hash, lines.clone());
            Ok(lines)
        })
    }

    /// Reads the given regions of a PNG page:
    /// - each drawn region is classified from its crop (one call of at most 4 tokens); a sketch
    ///   is described from its crop (`SKETCH`);
    /// - if any region is a diagram, one pass over the whole page with the sketches blanked
    ///   (`PAGE`) gives the Mermaid blocks, which go to the diagram regions in reading order
    ///   ([`assign_blocks`]: a block with unconnected parts may fill the regions left); its text
    ///   and any extra block are dropped, and a diagram region without a block becomes a picture
    ///   that says so;
    /// - if any region is text, one pass over a page that shows only the given text regions, with
    ///   the drawings blanked (`PAGE_TEXT`), gives the text, split over the text regions in
    ///   reading order by their height ([`split_text`]). Ink outside the given text regions is
    ///   never read as text. [`read_page`](Self::read_page) reads the whole page instead.
    ///
    /// A diagram without a checked Mermaid block stays as a picture with the reason, and the text
    /// pass, when there is one, reads its labels as a text region with the same box
    /// ([`plan_text`]).
    ///
    /// A diagram description that only repeats the page's own text (the text pass) is dropped
    /// ([`drop_page_text_description`]).
    ///
    /// An answer that repeats itself without an end is cut ([`crate::repeat`]) and counts as
    /// truncated. A diagram that was cut inside its block counts as failed.
    ///
    /// A failed call gives no block for its regions and marks the page truncated. The
    /// classifier's own token limit never marks the page.
    pub fn read(&mut self, png: &[u8], regions: &[Region]) -> Result<PageResult, PageError> {
        self.read_stoppable(png, regions, &StopHook::never())
    }

    /// [`read`](Self::read) with a stop hook. When the hook stops a call, the read ends at once
    /// with `PageError::Stopped`; no partial result is returned.
    pub fn read_stoppable(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        self.read_with(png, regions, TextScope::Regions, stop)
    }

    fn read_with(
        &mut self,
        png: &[u8],
        regions: &[Region],
        scope: TextScope,
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        let (raw, width, height) = decode_on_white(png)?;
        let page = RgbImage::from_raw(width, height, raw)
            .expect("decode_on_white returns width * height * 3 bytes");
        let max_tokens = self.model.options().max_tokens;
        let mut stats = Stats::default();
        let mut log = String::new();
        let mut answers: Vec<RegionAnswer> =
            regions.iter().cloned().map(RegionAnswer::new).collect();

        // Drawn regions: the class from the crop, and the description of a sketch.
        let mut sketch_px = Vec::new();
        for a in answers.iter_mut() {
            if a.region.kind != RegionKind::Drawing {
                continue;
            }
            let px = grid_to_px(a.region.bbox, width, height);
            let crop = prepare_crop(&page, px, &QWEN35_4B.image);
            match self.call(
                &crop,
                prompts::CLASSIFY,
                CLASSIFY_MAX_TOKENS,
                &mut stats,
                &mut log,
                stop,
            ) {
                Ok(g) => {
                    let (class, _) = parse_class(&g.text);
                    a.class = Some(class);
                    a.class_answer = Some(g.text);
                }
                Err(e @ PageError::Stopped(_)) => return Err(e),
                Err(e) => {
                    a.failed = Some(format!("classifier: {e}"));
                    continue;
                }
            }
            if a.class == Some(DrawingClass::Sketch) {
                sketch_px.push(px);
                match self.call(
                    &crop,
                    prompts::SKETCH,
                    max_tokens,
                    &mut stats,
                    &mut log,
                    stop,
                ) {
                    Ok(g) => {
                        a.text = closed(&g);
                        a.truncated = g.truncated;
                    }
                    Err(e @ PageError::Stopped(_)) => return Err(e),
                    Err(e) => a.failed = Some(e.to_string()),
                }
            }
        }

        // Diagrams: the Mermaid blocks of one whole-page read, in reading order.
        let diagrams: Vec<usize> = (0..answers.len())
            .filter(|&i| answers[i].class == Some(DrawingClass::Diagram))
            .collect();
        if !diagrams.is_empty() {
            // Sketches are blanked, so the model cannot draw Mermaid for them here.
            let scale = self.read_scale(png, &page, &sketch_px, stop, &mut log)?;
            let image = prepare_page(&blank_boxes(&page, &sketch_px), scale, &QWEN35_4B.image);
            match self.call(
                &image,
                prompts::PAGE,
                max_tokens,
                &mut stats,
                &mut log,
                stop,
            ) {
                Ok(g) => {
                    let mut found = mermaid_sections(&g.text);
                    if g.repeat.is_some() {
                        drop_cut_section(&mut found);
                    }
                    let count = found.len();
                    let sections = assign_blocks(found, diagrams.len());
                    log.push_str(&format!(
                        "--- page read: {count} mermaid blocks for {} diagram regions, {} after splitting\n{}\n",
                        diagrams.len(),
                        sections.len(),
                        g.text
                    ));
                    let mut sections = sections.into_iter();
                    for &i in &diagrams {
                        if let Some(a) = sections.next() {
                            answers[i].text = a.section;
                            answers[i].description_removed = a.description_removed;
                        }
                        answers[i].truncated = g.truncated;
                    }
                }
                Err(e @ PageError::Stopped(_)) => return Err(e),
                Err(e) => {
                    for &i in &diagrams {
                        answers[i].failed = Some(format!("page read: {e}"));
                    }
                }
            }
        }

        // Text: one read, split over the text regions in reading order.
        let pass = plan_text(&page, scope, &mut answers);
        let mut page_text = String::new();
        let texts: Vec<usize> = (0..answers.len())
            .filter(|&i| answers[i].region.kind == RegionKind::Text)
            .collect();
        if let Some((image, blanked_px)) = pass {
            let scale = self.read_scale(png, &page, &blanked_px, stop, &mut log)?;
            let image = prepare_page(&image, scale, &QWEN35_4B.image);
            match self.call(
                &image,
                prompts::PAGE_TEXT,
                max_tokens,
                &mut stats,
                &mut log,
                stop,
            ) {
                Ok(g) => {
                    log.push_str(&format!("--- text read\n{}\n", g.text));
                    page_text = without_image_links(&closed(&g));
                    let heights: Vec<u32> = texts
                        .iter()
                        .map(|&i| {
                            let b = answers[i].region.bbox;
                            u32::from(b.y1.saturating_sub(b.y0))
                        })
                        .collect();
                    for (&i, part) in texts.iter().zip(split_text(&page_text, &heights)) {
                        answers[i].text = part;
                        answers[i].truncated = g.truncated;
                    }
                }
                Err(e @ PageError::Stopped(_)) => return Err(e),
                Err(e) => {
                    for &i in &texts {
                        answers[i].failed = Some(format!("text read: {e}"));
                    }
                }
            }
        }

        // A diagram description that only repeats the page's own text is not a description.
        for a in answers
            .iter_mut()
            .filter(|a| a.class == Some(DrawingClass::Diagram) && !a.text.is_empty())
        {
            let kept = drop_page_text_description(&a.text, &page_text);
            if kept != a.text {
                log.push_str("--- a diagram description repeated the page text: dropped\n");
                a.text = kept;
                a.description_removed = true;
            }
        }

        let mut result = assemble(width, height, answers, self.fingerprint(), stats)?;
        if self.model.options().keep_raw {
            result.raw = Some(format!("{}{log}", result.raw.unwrap_or_default()));
        } else {
            result.raw = None;
        }
        Ok(result)
    }

    fn call(
        &mut self,
        image: &Prepared,
        prompt: &str,
        max_tokens: u32,
        stats: &mut Stats,
        log: &mut String,
        stop: &StopHook,
    ) -> Result<Generation, PageError> {
        let g = self
            .model
            .generate_stoppable(image, prompt, max_tokens, stop)?;
        add_stats(stats, &g.stats);
        if let Some(repeat) = &g.repeat {
            log.push_str(&format!("--- the answer was cut: {repeat}\n"));
        }
        Ok(g)
    }

    /// The regions of a PNG page, then read as [`read`](Self::read) does, except for the text:
    /// the text pass sees the whole page with only the drawings blanked, so no text is dropped.
    /// Text outside every text region goes to a neighbouring text region in reading order
    /// ([`split_text`] keeps every line). On a page without a text region, content outside
    /// every drawing ([`crate::prepare::content_box`]) becomes a text region with the note
    /// [`POSSIBLE_TEXT_NOTE`] and a certainty of 0.5.
    pub fn read_page(&mut self, png: &[u8]) -> Result<PageResult, PageError> {
        let regions = self.regions(png)?;
        self.read_page_with(png, &regions)
    }

    /// [`read_page`](Self::read_page) with the regions [`regions`](Self::regions) already gave
    /// for this page, so a caller can keep them (the eval runner records both).
    pub fn read_page_with(
        &mut self,
        png: &[u8],
        regions: &Regions,
    ) -> Result<PageResult, PageError> {
        self.read_with(png, &regions.regions, TextScope::Page, &StopHook::never())
    }

    /// The versions and hashes a result depends on: the Qwen files, the four prompts (joined by
    /// "\n\0\n"), the preprocessing, the detectors, the rules and the ink.
    pub fn fingerprint(&self) -> Fingerprint {
        crate::model::fingerprint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::StopReason;
    use std::path::Path;

    const LARGE_PAGE: (u32, u32) = (1404, 1872);

    fn large_line() -> Vec<TextLine> {
        vec![TextLine {
            bbox: [100., 100., 900., 180.],
            height: 80.,
        }]
    }

    #[test]
    fn a_detector_error_keeps_the_page_size() {
        let mut log = String::new();
        let never = StopHook::never();
        let scale = scale_from_writing(LARGE_PAGE, &[], &never, &mut log, || Ok(large_line()));
        assert!(scale.unwrap() < 1.);
        assert_eq!(log, "");
        let scale = scale_from_writing(LARGE_PAGE, &[], &never, &mut log, || {
            Err(PageError::Engine("forced".into()))
        });
        assert_eq!(scale.unwrap(), 1.);
        assert!(log.contains("forced"), "{log}");
    }

    #[test]
    fn a_stopped_read_does_not_look_for_text_lines() {
        let stop = StopHook::new(|| Some(StopReason::Cancelled));
        let scale = scale_from_writing(LARGE_PAGE, &[], &stop, &mut String::new(), || {
            panic!("the detector ran")
        });
        assert!(matches!(scale, Err(PageError::Stopped(_))));
        // A page that keeps its size anyway needs no text lines.
        let small = scale_from_writing(
            (1000, 1700),
            &[],
            &StopHook::never(),
            &mut String::new(),
            || panic!("the detector ran"),
        );
        assert_eq!(small.unwrap(), 1.);
    }

    #[test]
    fn load_names_the_first_missing_file() {
        let files = ModelFiles::in_dir(Path::new("/nonexistent"));
        match PageVision::load(&files, RunOptions::default()) {
            Err(PageError::ModelMissing { path }) => assert_eq!(path, files.model),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    #[cfg(unix)] // sparse files at the pinned sizes; Windows would allocate them
    fn load_with_reads_an_own_file_of_another_size() {
        let dir = tempfile::tempdir().unwrap();
        let files = ModelFiles::in_dir(dir.path());
        let paths = [&files.model, &files.mmproj, &files.layout, &files.text_det];
        for (path, spec) in paths.into_iter().zip(crate::model::ALL_FILES) {
            let size = if path == &files.model { 5 } else { spec.size };
            std::fs::File::create(path).unwrap().set_len(size).unwrap();
        }
        let load = |own| PageVision::load_with(&files, own, RunOptions::default());
        let size_error = |e: &PageError| matches!(e, PageError::ModelSize { .. });
        assert!(size_error(&load(OwnFiles::default()).unwrap_err()));
        // The empty detector files cannot be read, but the size is no reason any more.
        let own = OwnFiles {
            model: true,
            mmproj: false,
        };
        assert!(!size_error(&load(own).unwrap_err()));
    }
}
