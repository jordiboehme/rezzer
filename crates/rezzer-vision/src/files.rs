// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The model files: the install marker, verify and remove.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::UNIX_EPOCH;

use pagevision::model::{ALL_FILES, HubFile, file_sha256, hub_url};
use serde::{Deserialize, Serialize};

/// The marker file in the model folder. It says that the four files passed a full SHA-256
/// check, and holds what the cheap check compares later.
pub const MARKER: &str = "verified.json";

/// Whether the model folder holds a verified model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallState {
    /// No usable marker: nothing was verified here.
    Missing,
    /// The marker matches the files and the pins of this build.
    Verified,
    /// There is a marker, but a file differs from it: its size or modification time.
    Changed,
    /// There is a marker, but for other model files than this Rezzer version pins.
    Outdated,
}

/// One file as the marker remembers it. Seconds and nanoseconds are separate numbers so the
/// time survives JSON without rounding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MarkedFile {
    name: String,
    size: u64,
    modified_secs: u64,
    modified_nanos: u32,
}

/// One pinned model file the marker vouches for: its local name, size and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pin {
    name: String,
    size: u64,
    sha256: String,
}

/// The marker holds the pins of the model files only, not pagevision's whole fingerprint: a
/// change of a prompt or a rule makes cached readings stale (their key has the fingerprint),
/// but the files are still the verified ones. A marker without pins (an older form) is
/// outdated.
#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    #[serde(default)]
    pins: Vec<Pin>,
    files: Vec<MarkedFile>,
}

/// The pins of the model files this build uses.
fn pins() -> Vec<Pin> {
    ALL_FILES
        .iter()
        .map(|f| Pin {
            name: f.local.to_string(),
            size: f.size,
            sha256: f.sha256.to_ascii_lowercase(),
        })
        .collect()
}

/// The size and modification time of a file, or `None` when it is missing, not a file or has
/// no time before 1970.
fn mark(dir: &Path, name: &str) -> Option<MarkedFile> {
    let meta = fs::metadata(dir.join(name)).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(MarkedFile {
        name: name.to_string(),
        size: meta.len(),
        modified_secs: modified.as_secs(),
        modified_nanos: modified.subsec_nanos(),
    })
}

/// Whether `dir` holds the verified model. Reads the marker and the metadata of the four
/// files, nothing else.
pub fn install_state(dir: &Path) -> InstallState {
    let Ok(text) = fs::read_to_string(dir.join(MARKER)) else {
        return InstallState::Missing;
    };
    let Ok(marker) = serde_json::from_str::<Marker>(&text) else {
        return InstallState::Missing;
    };
    if marker.pins != pins() {
        return InstallState::Outdated;
    }
    let same = ALL_FILES
        .iter()
        .all(|f| mark(dir, f.local).is_some_and(|now| marker.files.contains(&now)));
    if same {
        InstallState::Verified
    } else {
        InstallState::Changed
    }
}

/// Writes the marker for the four files in `dir`: the pins of this build plus each file's size
/// and modification time. Written to a temporary file, then renamed.
pub fn write_marker(dir: &Path) -> io::Result<()> {
    let files = ALL_FILES
        .iter()
        .map(|f| {
            mark(dir, f.local).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{} is missing or has no modification time", f.local),
                )
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let marker = Marker {
        pins: pins(),
        files,
    };
    let text = serde_json::to_string_pretty(&marker).map_err(io::Error::other)?;
    let temp = dir.join(format!("{MARKER}.tmp"));
    fs::write(&temp, text)?;
    fs::rename(&temp, dir.join(MARKER)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// Why a model file failed the check. The message names the file.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("{name} is missing in the model folder.")]
    Missing { name: String },
    #[error("{name} has the wrong size: expected {expected} bytes, found {actual}.")]
    Size {
        name: String,
        expected: u64,
        actual: u64,
    },
    #[error("{name} does not match its SHA-256. Run `rezzer model pull` again.")]
    Sha { name: String },
    #[error("Cannot check {name}: {source}")]
    Io {
        name: String,
        #[source]
        source: io::Error,
    },
}

/// Checks all four model files in `dir` against the pinned sizes and SHA-256 sums, and writes
/// the marker when they match. Any mismatch removes the marker. Progress goes to `out`.
pub fn verify(dir: &Path, out: &mut dyn Write) -> Result<(), VerifyError> {
    verify_files(dir, &ALL_FILES, out)
}

/// [`verify`] against a given list of pins; the names are those of the four model files.
pub fn verify_files(dir: &Path, files: &[HubFile], out: &mut dyn Write) -> Result<(), VerifyError> {
    let marker = dir.join(MARKER);
    let result = check_files(dir, files, out);
    match result {
        Ok(()) => write_marker(dir).map_err(|source| VerifyError::Io {
            name: MARKER.to_string(),
            source,
        }),
        Err(e) => {
            let _ = fs::remove_file(&marker);
            Err(e)
        }
    }
}

fn check_files(dir: &Path, files: &[HubFile], out: &mut dyn Write) -> Result<(), VerifyError> {
    for f in files {
        let name = f.local.to_string();
        let io_err = |source| VerifyError::Io {
            name: name.clone(),
            source,
        };
        let path = dir.join(f.local);
        let actual = match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta.len(),
            Ok(_) => return Err(VerifyError::Missing { name }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(VerifyError::Missing { name });
            }
            Err(e) => return Err(io_err(e)),
        };
        if actual != f.size {
            return Err(VerifyError::Size {
                name,
                expected: f.size,
                actual,
            });
        }
        // A closed progress stream must not stop the check.
        let _ = writeln!(out, "Checking {} ...", f.local);
        let sha = file_sha256(&path).map_err(io_err)?;
        if !sha.eq_ignore_ascii_case(f.sha256) {
            return Err(VerifyError::Sha { name });
        }
    }
    Ok(())
}

/// Removes the four model files, their `.part` files and the marker from `dir`. Nothing else.
pub fn remove(dir: &Path) -> io::Result<()> {
    let names = ALL_FILES
        .iter()
        .flat_map(|f| [f.local.to_string(), format!("{}.part", f.local)])
        .chain([MARKER.to_string(), format!("{MARKER}.tmp")]);
    for name in names {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Bytes as gigabytes of 10^9, two decimals, as download sizes are shown.
pub fn size_gb(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / 1e9)
}

/// One line per file (local name, size, licence, licensor, source URL), then the total.
pub fn licence_list(files: &[HubFile]) -> String {
    let mut text = String::new();
    for f in files {
        text.push_str(&format!(
            "{}  {}  {}  {}  {}\n",
            f.local,
            size_gb(f.size),
            f.licence,
            f.licensor,
            hub_url(f)
        ));
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    text.push_str(&format!("Total: {}\n", size_gb(total)));
    text
}
