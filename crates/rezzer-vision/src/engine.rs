// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine types: what the pipeline asks of a vision engine, and how a build gives one.

use pagevision::model::ModelFiles;
use pagevision::{Fingerprint, PageError, PageResult, Region, Regions, StopHook};

use crate::{NO_VISION_BUILD, NOT_INSTALLED, VisionConfig};

/// A loaded vision engine. One call at a time: the caller serializes.
pub trait VisionEngine: Send {
    /// The id of the model, for the output.
    fn model_id(&self) -> &str;
    /// The versions and hashes a result depends on.
    fn fingerprint(&self) -> Fingerprint;
    /// Proposes the regions of a page given as PNG.
    fn regions(&mut self, png: &[u8]) -> Result<Regions, PageError>;
    /// Reads the page, or only `regions` when it gives some; `stop` ends the call early.
    fn read(
        &mut self,
        png: &[u8],
        regions: &[Region],
        stop: &StopHook,
    ) -> Result<PageResult, PageError>;
}

/// Loads an engine from the model files. A build with vision gives one to the command line;
/// a build without gives none.
pub type EngineLoader =
    fn(&ModelFiles, &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError>;

/// Why vision is not available.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VisionError {
    #[error("{}", NOT_INSTALLED)]
    NotInstalled,
    #[error("{}", NO_VISION_BUILD)]
    NoVisionBuild,
    #[error(
        "Not enough memory for the vision model: it needs {} GB and the check found {} GB (the \
         free memory on Linux, the installed memory on macOS).",
        gb(*need),
        gb(*have)
    )]
    Memory { need: u64, have: u64 },
    #[error("Cannot load the vision model: {0}")]
    Load(String),
    /// The job was cancelled before it got the engine.
    #[error("The vision job was cancelled.")]
    Cancelled,
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_display_the_fixed_texts() {
        assert_eq!(VisionError::NotInstalled.to_string(), NOT_INSTALLED);
        assert_eq!(VisionError::NoVisionBuild.to_string(), NO_VISION_BUILD);
        assert!(
            VisionError::Memory {
                need: 6_000_000_000,
                have: 2_500_000_000
            }
            .to_string()
            .contains("6.0 GB")
        );
        // What the check measures differs by system, and the message says so.
        let memory = VisionError::Memory {
            need: 6_000_000_000,
            have: 2_500_000_000,
        }
        .to_string();
        assert!(memory.contains("free memory on Linux"), "{memory}");
        assert!(memory.contains("installed memory on macOS"), "{memory}");
        assert!(VisionError::Load("x".into()).to_string().ends_with(": x"));
        assert_eq!(
            VisionError::Cancelled.to_string(),
            "The vision job was cancelled."
        );
    }
}
