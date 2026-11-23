// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The errors of a folder run.

use std::path::PathBuf;

/// Why a run could not start or go on. Later tasks add the rest.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    /// Another run holds the lock of this run folder.
    #[error("another Rezzer run is using {}; wait for it or stop it", run.display())]
    Locked {
        /// The run folder.
        run: PathBuf,
    },
    /// A run file, journal or state folder that cannot be read or written, with the file and
    /// the line.
    #[error("{0}")]
    State(String),
    /// The source cannot be opened or listed.
    #[error("{0}")]
    Source(String),
    /// The source is one file, not a folder (or, from Task 9b, a ZIP archive).
    #[error("{} is one file: read it with rezzer read {} -o <dir>", .0.display(), .0.display())]
    NotAContainer(PathBuf),
    /// The output folder or the run folder cannot have this name.
    #[error("{0}")]
    OutputName(String),
    /// The run folder holds the run of another source.
    #[error(
        "{} holds the converted files of {theirs}; give another output folder for this source",
        run.display()
    )]
    OtherSource {
        /// The run folder.
        run: PathBuf,
        /// The source the run folder belongs to.
        theirs: String,
    },
    /// The output root, the run folder or its state folder cannot be made or written, before
    /// the walk.
    #[error("{0}")]
    Write(String),
}
