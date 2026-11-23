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
}
