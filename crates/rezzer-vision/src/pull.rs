// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer model pull`: the opt-in download of the model files. Each file goes to
//! `<local>.part`, resumes with a Range request, and becomes `<local>` only after its size and
//! SHA-256 match the pin. The marker comes last.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pagevision::model::{HubFile, file_sha256};
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

use crate::files::{MARKER, licence_list, size_gb, write_marker};

/// Requests per file before `pull` gives up. A dropped connection resumes where it stopped, so
/// a short network hiccup costs one try; a server that keeps failing must not make the command
/// loop. Three gives two resumes after the first request.
pub const PULL_TRIES: u32 = 3;

/// Why `pull` stopped. Every message names the file or folder it is about.
#[derive(Debug, thiserror::Error)]
pub enum PullError {
    #[error("Cannot use the model folder {dir}: {source}")]
    Folder {
        dir: String,
        #[source]
        source: io::Error,
    },
    #[error(
        "The download of {name} failed after {tries} tries: {reason} Run `rezzer model pull` again to resume."
    )]
    Download {
        name: String,
        tries: u32,
        reason: String,
    },
    #[error(
        "{name} does not match its SHA-256. The download is deleted; run `rezzer model pull` again."
    )]
    Sha { name: String },
    #[error("Cannot write {name}: {source}")]
    Io {
        name: String,
        #[source]
        source: io::Error,
    },
    #[error("{0}")]
    NoCertificates(String),
}

/// Prints the licence list of `files` to `out`, then downloads them into `dir` (see
/// [`download`]).
pub fn pull(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    // A closed output stream must not stop the download.
    let _ = out.write_all(licence_list(files).as_bytes());
    download(dir, files, url, out)
}

/// Downloads `files` from `url(file)` into `dir`, one after the other, and writes the marker
/// when all of them match their pins. A file that is already complete and matches is kept.
/// Progress goes to `out`.
pub fn download(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    let folder_err = |source| PullError::Folder {
        dir: dir.display().to_string(),
        source,
    };
    fs::create_dir_all(dir).map_err(folder_err)?;
    // A marker from an earlier install must not vouch for files this run replaces.
    match fs::remove_file(dir.join(MARKER)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(folder_err(e)),
    }
    let urls: Vec<String> = files.iter().map(url).collect();
    let agent = agent(urls.iter().any(|u| u.starts_with("https://")))?;
    for (f, url) in files.iter().zip(&urls) {
        fetch_file(&agent, dir, f, url, out)?;
    }
    write_marker(dir).map_err(|source| PullError::Io {
        name: MARKER.to_string(),
        source,
    })
}

/// The HTTP agent. Status codes come back as answers, not errors, so `fetch_once` can treat
/// 206, 200 and 416 each in its own way. For https the roots are the operating system's.
fn agent(https: bool) -> Result<Agent, PullError> {
    let roots = if https {
        roots(rustls_native_certs::load_native_certs())?
    } else {
        Vec::new()
    };
    // rustls 0.23.48 marks the ring provider deprecated because ring has no post-quantum key
    // exchange. The files are public and pinned by SHA-256, so the download needs integrity,
    // not long-term secrecy; aws-lc-rs would add a large C library for that.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::new_with_certs(&roots))
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    Ok(Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .new_agent())
}

/// The root certificates found in the operating system, or the error that names the missing
/// store. There is no bundled list to fall back to.
fn roots(
    found: rustls_native_certs::CertificateResult,
) -> Result<Vec<Certificate<'static>>, PullError> {
    if found.certs.is_empty() {
        let errors: Vec<String> = found.errors.iter().map(|e| e.to_string()).collect();
        return Err(PullError::NoCertificates(no_store_message(&errors)));
    }
    Ok(found
        .certs
        .iter()
        .map(|c| Certificate::from_der(c.as_ref()).to_owned())
        .collect())
}

/// What `pull` says when the operating system has no root certificates.
fn no_store_message(errors: &[String]) -> String {
    let mut text = String::from(
        "Found no root certificates in the operating system's certificate store, so Rezzer \
         cannot check the download server. On Linux, install the CA certificates (the \
         ca-certificates package, read from /etc/ssl/certs), or point SSL_CERT_FILE or \
         SSL_CERT_DIR at them.",
    );
    for e in errors {
        text.push_str(&format!(" ({e})"));
    }
    text
}

fn part_path(dir: &Path, f: &HubFile) -> PathBuf {
    dir.join(format!("{}.part", f.local))
}

/// Whether `path` is a file with the size and SHA-256 of `f`.
fn is_complete(path: &Path, f: &HubFile) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() == f.size => {
            Ok(file_sha256(path)?.eq_ignore_ascii_case(f.sha256))
        }
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn fetch_file(
    agent: &Agent,
    dir: &Path,
    f: &HubFile,
    url: &str,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    let name = f.local.to_string();
    let io_err = |source| PullError::Io {
        name: name.clone(),
        source,
    };
    let target = dir.join(f.local);
    if is_complete(&target, f).map_err(io_err)? {
        let _ = writeln!(out, "{} is already here.", f.local);
        return Ok(());
    }
    let part = part_path(dir, f);
    let _ = writeln!(out, "Downloading {} ({}) ...", f.local, size_gb(f.size));
    let mut tries = 0;
    loop {
        tries += 1;
        match fetch_once(agent, url, &part, f.size) {
            Ok(()) => break,
            Err(reason) if tries < PULL_TRIES => {
                let _ = writeln!(out, "{}: {reason} Trying again.", f.local);
            }
            Err(reason) => {
                return Err(PullError::Download {
                    name,
                    tries,
                    reason,
                });
            }
        }
    }
    let _ = writeln!(out, "Checking {} ...", f.local);
    let sha = file_sha256(&part).map_err(io_err)?;
    if !sha.eq_ignore_ascii_case(f.sha256) {
        let _ = fs::remove_file(&part);
        return Err(PullError::Sha { name });
    }
    fs::rename(&part, &target).map_err(io_err)?;
    Ok(())
}

/// One request: fetches what is missing from `part` until it holds `size` bytes. A 206 answer
/// is appended, a 200 answer starts the file again at zero. The error is one sentence.
fn fetch_once(agent: &Agent, url: &str, part: &Path, size: u64) -> Result<(), String> {
    let mut have = match fs::metadata(part) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return Err(format!("Cannot read {}: {e}.", part.display())),
    };
    if have > size {
        // Longer than the file can be: nothing in it can be trusted.
        fs::remove_file(part).map_err(|e| format!("Cannot delete {}: {e}.", part.display()))?;
        have = 0;
    }
    if have == size {
        return Ok(());
    }
    let mut request = agent.get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let response = request
        .call()
        .map_err(|e| format!("The request failed: {e}."))?;
    let status = response.status().as_u16();
    let start = match status {
        206 => {
            let content_range = response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if range_start(content_range) != Some(have) {
                // The server sent another part than asked for; start again at zero.
                let _ = fs::remove_file(part);
                return Err(format!(
                    "The server answered with the wrong part ({content_range})."
                ));
            }
            have
        }
        200 => 0,
        416 => {
            // The server does not have the bytes after `have`: the part is wrong.
            let _ = fs::remove_file(part);
            return Err("The server refused to resume; starting again.".to_string());
        }
        _ => return Err(format!("The server answered HTTP {status}.")),
    };
    let file = if start == 0 {
        File::create(part)
    } else {
        OpenOptions::new().append(true).open(part)
    }
    .map_err(|e| format!("Cannot write {}: {e}.", part.display()))?;
    let mut writer = BufWriter::new(file);
    let mut body = response.into_body();
    // More than the pinned size is never written.
    let mut reader = body.with_config().limit(size - start).reader();
    let copied = io::copy(&mut reader, &mut writer);
    // Whatever arrived stays, so the next request resumes after it.
    let flushed = writer.flush();
    copied.map_err(|e| format!("The connection broke: {e}."))?;
    flushed.map_err(|e| format!("Cannot write {}: {e}.", part.display()))?;
    let now = fs::metadata(part)
        .map_err(|e| format!("Cannot read {}: {e}.", part.display()))?
        .len();
    if now != size {
        return Err(format!("The server sent {now} of {size} bytes."));
    }
    Ok(())
}

/// The first byte of a `Content-Range: bytes N-M/T` header.
fn range_start(value: &str) -> Option<u64> {
    value
        .strip_prefix("bytes ")?
        .split_once('-')?
        .0
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_store_is_an_error_that_names_it() {
        let found = rustls_native_certs::CertificateResult::default();
        let Err(PullError::NoCertificates(text)) = roots(found) else {
            panic!("an empty store must fail");
        };
        assert!(text.contains("certificate store"), "{text}");
        assert!(text.contains("ca-certificates"), "{text}");
        assert!(text.contains("SSL_CERT_FILE"), "{text}");
    }

    #[test]
    fn range_start_reads_the_first_byte() {
        assert_eq!(range_start("bytes 32-63/64"), Some(32));
        assert_eq!(range_start("bytes */64"), None);
        assert_eq!(range_start(""), None);
    }
}
