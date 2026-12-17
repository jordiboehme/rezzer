// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Vision is opt-in. This crate holds what the rest of Rezzer needs to know about it without
//! linking an engine: the `[vision]` settings, the model folder, the install check, the engine
//! types, the selection of targets, the vision step and how its readings go into the document.
//! Only the `engine` feature links one.

// The one exception is the memory check on macOS (`memory::mem_size`).
#![deny(unsafe_code)]

mod cache;
mod clock;
mod config;
mod engine;
#[cfg(feature = "fake")]
mod fake;
mod files;
mod memory;
mod merge;
mod pipetable;
#[cfg(feature = "pull")]
mod pull;
#[cfg(feature = "engine")]
mod real;
mod select;
mod service;
mod step;
mod tiles;

pub use cache::{VISION_DIR, VisionCache};
pub use clock::{ManualHandle, VisionClock};
#[cfg(feature = "fake")]
pub use fake::{FAKE_MODEL, FakeAnswer, FakeCall, FakeEngine, paragraph};
pub use memory::{WORK_ROOM_BYTES, available_memory, check_memory, mem_available, model_need};
pub use merge::{CERTAINTY_FLOOR, PDF_ONLY, apply, note_unreachable, pdf_shaped};
#[cfg(feature = "pull")]
pub use pull::{
    CONNECT_TIMEOUT, PULL_TRIES, PullError, PullTimeouts, READ_TIMEOUT, download, download_with,
    pull, pull_with,
};
#[cfg(feature = "engine")]
pub use real::load_engine;
pub use select::{IN_SCAN, Selected, select};
pub use service::{IDLE_UNLOAD, MemoryProbe, VisionService, WAITING};
pub use step::{
    ProgressFn, READ_DONE, StepOptions, StepReport, TargetFailure, TargetOutcome, VisionProgress,
    run_step,
};
pub use tiles::{
    MIN_BAND_ROWS, SEAM_UNSURE, SIDE_BY_SIDE, TILE_MAX_TOKENS, TILE_OVERLAP_SHARE, tiles,
    tiles_with,
};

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
