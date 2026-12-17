// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The real engine (feature `engine`): pagevision's page handle.

use pagevision::engine::PageVision;
use pagevision::llama::RunOptions;
use pagevision::model::{ModelFiles, QWEN35_4B};
use pagevision::{Fingerprint, PageError, PageResult, Region, Regions, StopHook};

use crate::{VisionConfig, VisionEngine, VisionError};

/// The detectors and Qwen, loaded once.
struct RealEngine {
    pages: PageVision,
}

impl VisionEngine for RealEngine {
    fn model_id(&self) -> &str {
        QWEN35_4B.id
    }

    fn fingerprint(&self) -> Fingerprint {
        self.pages.fingerprint()
    }

    fn regions(&mut self, png: &[u8]) -> Result<Regions, PageError> {
        self.pages.regions(png)
    }

    fn read(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError> {
        self.pages.read_stoppable(png, regions, stop)
    }
}

/// Loads the four model files. A missing file says the model is not installed; any other
/// failure names its cause.
pub fn load_engine(
    files: &ModelFiles,
    _cfg: &VisionConfig,
) -> Result<Box<dyn VisionEngine>, VisionError> {
    match PageVision::load(files, RunOptions::default()) {
        Ok(pages) => Ok(Box::new(RealEngine { pages })),
        Err(PageError::ModelMissing { .. }) => Err(VisionError::NotInstalled),
        Err(e) => Err(VisionError::Load(e.to_string())),
    }
}
