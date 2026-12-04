// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Vision is opt-in. This crate holds what the rest of Rezzer needs to know about it without
//! linking an engine: the `[vision]` settings, the model folder, the install check and the
//! engine types.

#![forbid(unsafe_code)]

mod config;
mod engine;
mod files;

pub use config::{DEFAULT_CALL_TIMEOUT_SECS, VisionConfig, models_dir, models_dir_from};
pub use engine::{EngineLoader, VisionEngine, VisionError};
pub use files::{
    InstallState, MARKER, VerifyError, install_state, licence_list, remove, size_gb, verify,
    verify_files, write_marker,
};

/// What a vision call says when the model is not installed.
pub const NOT_INSTALLED: &str =
    "The vision model is not installed. Run `rezzer model pull` in a terminal.";

/// What a build without the vision engine says when something asks for it.
pub const NO_VISION_BUILD: &str = "This build of Rezzer has no vision.";
