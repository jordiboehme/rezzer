// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Collections of files: the names a folder run gives its units and levels, and the run state
//! (run file, lock and journal) in `<run>/.rezzer/`.

#![forbid(unsafe_code)]

mod error;
mod journal;
mod names;
mod state;
mod walk;

pub use error::ConvertError;
pub use journal::{
    Entry, JOURNAL_SYNC_EVERY, JOURNAL_SYNC_LINES, Journal, JournalKind, Loaded, Output, compact,
    load, removals, rewrite,
};
pub use names::{
    NameError, RESERVED_AT_OUTPUT_ROOT, RESERVED_IN_LEVEL, Sibling, SiblingKind, crystalline_slug,
    level_name, plan_names,
};
pub use state::{
    FINGERPRINT_LIMITS, FINGERPRINT_SKIPPED_LIMITS, RunFile, RunLock, RunStatus, STATE_DIR,
    SourceKind, Summary, settings_fingerprint,
};
pub use walk::{
    At, ContainerReader, LevelItem, UnitItem, WalkLoss, WalkOptions, Walked, file_stamp,
    walk_folder,
};
