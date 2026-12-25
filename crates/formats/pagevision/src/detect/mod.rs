// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The layout and text line detectors on Candle (feature `detect`, CPU only).

use std::path::Path;

use crate::PageError;
use crate::chart::evidence;
use crate::ink::{Gray, flatten, gray_to_rgb, ink_mask};
use crate::regions::regions_from;
use crate::rules::Rect;
use crate::textdet::TextLine;
use crate::textpass::without_arrowheads;
use crate::types::Regions;

/// The `config.json` of PP-DocLayoutV3 at the pinned revision of
/// [`crate::model::LAYOUT_V3`], embedded so the model folder needs no fifth file.
pub const V3_CONFIG_JSON: &[u8] = include_bytes!("v3/config.json");

pub mod v3;
pub mod v6;

pub use v3::LayoutDetector;
pub use v6::TextLineDetector;

/// What the detectors find on a page, in page pixels.
struct Found {
    drawn: Vec<Rect>,
    lines: Vec<TextLine>,
    /// The lines without arrowheads ([`without_arrowheads`]).
    writing: Vec<TextLine>,
}

/// Both detectors, loaded once and used for many pages.
#[derive(Debug)]
pub struct Detectors {
    layout: LayoutDetector,
    text: TextLineDetector,
}

impl Detectors {
    /// Loads the layout detector (`model::LAYOUT_V3`) and the text line detector
    /// (`model::TEXT_DET_V6`). A missing file is `PageError::ModelMissing`.
    pub fn load(layout: &Path, text_det: &Path) -> Result<Self, PageError> {
        Ok(Self {
            layout: LayoutDetector::load(layout)?,
            text: TextLineDetector::load(text_det)?,
        })
    }

    /// The drawn regions and the text lines of the grey detector page, in page pixels.
    pub fn boxes(&self, gray: &Gray) -> Result<(Vec<Rect>, Vec<Rect>), PageError> {
        let found = self.find(gray)?;
        Ok((found.drawn, found.lines.iter().map(|l| l.bbox).collect()))
    }

    /// Runs both detectors. A large image box of a landscape page counts as drawn when its ink is
    /// a chart ([`evidence`]).
    fn find(&self, gray: &Gray) -> Result<Found, PageError> {
        let rgb = gray_to_rgb(gray);
        let lines = self.text.text_lines(&rgb)?;
        let writing = without_arrowheads(&ink_mask(gray), lines.clone());
        let boxes: Vec<Rect> = writing.iter().map(|l| l.bbox).collect();
        let drawn = self
            .layout
            .drawn(&rgb, |image| evidence(gray, image, &boxes).is_chart())?;
        Ok(Found {
            drawn,
            lines,
            writing,
        })
    }

    /// The writing of a PNG page: the lines [`regions_and_writing`](Self::regions_and_writing)
    /// gives, without the layout detector.
    pub fn writing(&self, png: &[u8]) -> Result<Vec<TextLine>, PageError> {
        let gray = flatten(png)?;
        let lines = self.text.text_lines(&gray_to_rgb(&gray))?;
        Ok(without_arrowheads(&ink_mask(&gray), lines))
    }

    /// The regions of a PNG page: the detectors on the grey page, then
    /// [`regions_from`](crate::regions::regions_from).
    pub fn regions(&self, png: &[u8]) -> Result<Regions, PageError> {
        Ok(self.regions_and_writing(png)?.0)
    }

    /// [`regions`](Self::regions) with the text lines they were made from, without arrowheads
    /// ([`without_arrowheads`]).
    pub fn regions_and_writing(&self, png: &[u8]) -> Result<(Regions, Vec<TextLine>), PageError> {
        let gray = flatten(png)?;
        let found = self.find(&gray)?;
        let boxes: Vec<Rect> = found.lines.iter().map(|l| l.bbox).collect();
        Ok((regions_from(&gray, &found.drawn, &boxes), found.writing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_detector_file_is_named() {
        let layout = Path::new("/nonexistent/pp-doclayoutv3.safetensors");
        let text = Path::new("/nonexistent/pp-ocrv6-small-det.onnx");
        match Detectors::load(layout, text) {
            Err(PageError::ModelMissing { path }) => assert_eq!(path, layout),
            other => panic!("{other:?}"),
        }
    }
}
