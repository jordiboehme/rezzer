// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer model`: status, verify, path and remove for the vision model files.

use std::path::Path;
use std::process::ExitCode;

use pagevision::model::ALL_FILES;
use rezzer_pipeline::Config;
use rezzer_vision::{InstallState, NO_VISION_BUILD, models_dir, size_gb};

use crate::{ModelCommand, print};

pub(crate) fn run(
    command: Option<ModelCommand>,
    config: &Config,
    has_vision: bool,
) -> Result<ExitCode, String> {
    let dir = models_dir(&config.vision).ok_or(
        "There is no folder for the vision model. Set vision.model_dir in the config file.",
    )?;
    match command.unwrap_or(ModelCommand::Status) {
        ModelCommand::Status => status(&dir, has_vision),
        ModelCommand::Path => {
            print(&format!("{}\n", dir.display()))?;
            Ok(ExitCode::SUCCESS)
        }
        ModelCommand::Verify => verify(&dir, has_vision),
        ModelCommand::Remove => {
            rezzer_vision::remove(&dir)
                .map_err(|e| format!("Cannot remove the model files in {}: {e}", dir.display()))?;
            print("The vision model files are removed.\n")?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn status(dir: &Path, has_vision: bool) -> Result<ExitCode, String> {
    let state = match rezzer_vision::install_state(dir) {
        InstallState::Verified => "installed and verified",
        InstallState::Missing => "not installed",
        InstallState::Changed => "files changed since the last check (run rezzer model verify)",
    };
    let total: u64 = ALL_FILES.iter().map(|f| f.size).sum();
    print(&format!(
        "Vision model: {state}\nFolder: {}\nSize: {}\nThis build has vision: {}\n",
        dir.display(),
        size_gb(total),
        if has_vision { "yes" } else { "no" },
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn verify(dir: &Path, has_vision: bool) -> Result<ExitCode, String> {
    if !has_vision {
        return Err(NO_VISION_BUILD.to_string());
    }
    // Progress goes to stderr so stdout stays for the result.
    rezzer_vision::verify(dir, &mut std::io::stderr()).map_err(|e| e.to_string())?;
    print("Vision model: installed and verified\n")?;
    Ok(ExitCode::SUCCESS)
}
