// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `[vision]` settings and the model folder.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Default for [`VisionConfig::call_timeout_secs`]. A page read runs the layout detector, the
/// text line detector and up to a few model calls on the CPU; 300 s covers a large page on a
/// slow machine and still ends a call that hangs.
pub const DEFAULT_CALL_TIMEOUT_SECS: u64 = 300;

/// The `[vision]` table of the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisionConfig {
    /// The folder of the model files; `None` is the user data folder of [`models_dir_from`].
    pub model_dir: Option<PathBuf>,
    /// How long one vision call may run, in seconds.
    pub call_timeout_secs: u64,
}

impl Default for VisionConfig {
    fn default() -> Self {
        VisionConfig {
            model_dir: None,
            call_timeout_secs: DEFAULT_CALL_TIMEOUT_SECS,
        }
    }
}

/// The folder of the model files from the values of `XDG_DATA_HOME` and `HOME`:
///
/// - macOS: `$HOME/Library/Application Support/rezzer/models`
/// - elsewhere: `$XDG_DATA_HOME/rezzer/models` when that is absolute, else
///   `$HOME/.local/share/rezzer/models`
///
/// `HOME` must be set and absolute; a relative or empty value gives `None`, so the model never
/// lands in the working directory.
pub fn models_dir_from(
    macos: bool,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    let home = absolute(home)?;
    let base = if macos {
        home.join("Library/Application Support")
    } else {
        match absolute(xdg_data_home) {
            Some(xdg) => xdg,
            None => home.join(".local/share"),
        }
    };
    Some(base.join("rezzer").join("models"))
}

fn absolute(value: Option<&OsStr>) -> Option<PathBuf> {
    let path = Path::new(value?);
    path.is_absolute().then(|| path.to_path_buf())
}

/// The model folder: `model_dir` of the config, else the default folder of this system.
pub fn models_dir(cfg: &VisionConfig) -> Option<PathBuf> {
    if let Some(dir) = &cfg.model_dir {
        return Some(dir.clone());
    }
    let xdg = std::env::var_os("XDG_DATA_HOME");
    let mut home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    if home.is_none() && cfg!(windows) {
        home = std::env::var_os("USERPROFILE");
    }
    models_dir_from(cfg!(target_os = "macos"), xdg.as_deref(), home.as_deref())
}
