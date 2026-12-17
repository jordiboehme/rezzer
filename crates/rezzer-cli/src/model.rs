// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer model`: status, pull, verify, path and remove for the vision model files.

use std::io::{BufRead, IsTerminal};
use std::path::Path;
use std::process::ExitCode;

use pagevision::model::ALL_FILES;
use rezzer_pipeline::Config;
use rezzer_vision::{InstallState, NO_VISION_BUILD, licence_list, models_dir, size_gb};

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
        ModelCommand::Pull { yes } => pull(&dir, has_vision, yes),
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
        InstallState::Outdated => {
            "this Rezzer version needs other model files (run rezzer model pull)"
        }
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

/// What `rezzer model pull` says without a terminal and without `--yes`.
const NEEDS_YES: &str = "rezzer model pull needs your yes to the licences: run it in a terminal, or pass --yes to accept them.";

/// The licence list first, then the question in a terminal, then the download. Without a
/// terminal only `--yes` accepts the licences; nothing connects before that. A build without
/// vision (or without the `pull` feature) refuses before it prints anything.
fn pull(dir: &Path, has_vision: bool, yes: bool) -> Result<ExitCode, String> {
    if !has_vision || !cfg!(feature = "pull") {
        return Err(NO_VISION_BUILD.to_string());
    }
    print(&licence_list(&ALL_FILES))?;
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(NEEDS_YES.to_string());
        }
        print("Accept these licences and download about 3.6 GB? [y/N] ")?;
        let mut answer = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut answer)
            .map_err(|e| format!("cannot read the answer: {e}"))?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Err("Nothing was downloaded: the licences were not accepted.".to_string());
        }
    }
    download(dir)?;
    print("Vision model: installed and verified\n")?;
    Ok(ExitCode::SUCCESS)
}

/// The download of the four files, progress on stdout.
#[cfg(feature = "pull")]
fn download(dir: &Path) -> Result<(), String> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let result = rezzer_vision::download(dir, &ALL_FILES, &pagevision::model::hub_url, &mut out);
    let _ = out.flush();
    result.map_err(|e| e.to_string())
}

#[cfg(not(feature = "pull"))]
fn download(_dir: &Path) -> Result<(), String> {
    Err(NO_VISION_BUILD.to_string())
}
