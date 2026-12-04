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
use std::time::Duration;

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

/// How long `pull` waits before it gives up on one try. Each timeout ends only the try; the
/// next try resumes with a Range request, within [`PULL_TRIES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullTimeouts {
    /// For the TCP and TLS connection to the server.
    pub connect: Duration,
    /// For each read of the answer: the headers and every piece of the body. Never a limit on
    /// the whole transfer, which takes as long as the line needs for 3.6 GB.
    pub per_read: Duration,
}

/// A server that has not accepted the connection after 30 seconds is down or unreachable; a
/// working one answers within a second or two, also over a slow line.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Sixty seconds without a single byte is a stalled connection: even a very slow line delivers
/// some bytes every few seconds. Short enough that a stall costs a minute, not the evening.
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

impl Default for PullTimeouts {
    fn default() -> Self {
        PullTimeouts {
            connect: CONNECT_TIMEOUT,
            per_read: READ_TIMEOUT,
        }
    }
}

/// Prints the licence list of `files` to `out`, then downloads them into `dir` (see
/// [`download`]).
pub fn pull(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    pull_with(dir, files, url, PullTimeouts::default(), out)
}

/// [`pull`] with given timeouts.
pub fn pull_with(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    timeouts: PullTimeouts,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    // A closed output stream must not stop the download.
    let _ = out.write_all(licence_list(files).as_bytes());
    download_with(dir, files, url, timeouts, out)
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
    download_with(dir, files, url, PullTimeouts::default(), out)
}

/// [`download`] with given timeouts.
pub fn download_with(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    timeouts: PullTimeouts,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    download_from(
        dir,
        files,
        url,
        timeouts,
        &rustls_native_certs::load_native_certs,
        out,
    )
}

/// [`download_with`] with the root certificates from `native`.
fn download_from(
    dir: &Path,
    files: &[HubFile],
    url: &dyn Fn(&HubFile) -> String,
    timeouts: PullTimeouts,
    native: &dyn Fn() -> rustls_native_certs::CertificateResult,
    out: &mut dyn Write,
) -> Result<(), PullError> {
    let folder_err = |source| PullError::Folder {
        dir: dir.display().to_string(),
        source,
    };
    fs::create_dir_all(dir).map_err(folder_err)?;
    let urls: Vec<String> = files.iter().map(url).collect();
    let https = urls.iter().any(|u| u.starts_with("https://"));
    let roots = if https { roots(native())? } else { Vec::new() };
    let agent = agent(https, &roots, timeouts);
    for (f, url) in files.iter().zip(&urls) {
        fetch_file(&agent, dir, f, url, out)?;
    }
    // Every file is here and matches its pin, whether it was kept or fetched.
    write_marker(dir).map_err(|source| PullError::Io {
        name: MARKER.to_string(),
        source,
    })
}

/// The HTTP agent. Status codes come back as answers, not errors, so `fetch_once` can treat
/// 206, 200 and 416 each in its own way. With `https`, `roots` are the operating system's and
/// a redirect to plain http is refused.
fn agent(https: bool, roots: &[Certificate<'static>], timeouts: PullTimeouts) -> Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::new_with_certs(roots))
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    Agent::config_builder()
        .http_status_as_error(false)
        // An https download never follows a redirect to plain http.
        .https_only(https)
        // Per read and for the connection only: a limit on the whole call would cut a slow
        // 3.6 GB transfer that is still moving.
        .timeout_connect(Some(timeouts.connect))
        .timeout_per_read(Some(timeouts.per_read))
        .tls_config(tls)
        .build()
        .new_agent()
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
    // A marker from an earlier install must not vouch for a file this run replaces. It goes
    // only now: a pull that fails before it replaces anything leaves a good install as it was.
    match fs::remove_file(dir.join(MARKER)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PullError::Folder {
                dir: dir.display().to_string(),
                source: e,
            });
        }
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
    use pagevision::model::ALL_FILES;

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
    fn an_https_agent_refuses_plain_http() {
        // What a redirect from https to http meets: the request fails before any connection
        // (port 9 on 127.0.0.1 is never asked).
        let timeouts = PullTimeouts::default();
        let err = agent(true, &[], timeouts)
            .get("http://127.0.0.1:9/model")
            .call()
            .unwrap_err();
        assert!(matches!(err, ureq::Error::RequireHttpsOnly(_)), "{err}");
        assert!(agent(true, &[], timeouts).config().https_only());
        assert!(!agent(false, &[], timeouts).config().https_only());
    }

    #[test]
    fn the_agent_carries_the_timeouts() {
        let timeouts = PullTimeouts {
            connect: Duration::from_secs(7),
            per_read: Duration::from_secs(11),
        };
        let agent = agent(false, &[], timeouts);
        let t = agent.config().timeouts();
        assert_eq!(t.connect, Some(Duration::from_secs(7)));
        assert_eq!(
            agent.config().timeout_per_read(),
            Some(Duration::from_secs(11))
        );
        // Never a limit on the whole transfer.
        assert_eq!(t.global, None);
        assert_eq!(t.recv_body, None);
        assert_eq!(t.per_call, None);
    }

    #[test]
    fn the_default_timeouts_are_the_constants() {
        let t = PullTimeouts::default();
        assert_eq!(t.connect, CONNECT_TIMEOUT);
        assert_eq!(t.per_read, READ_TIMEOUT);
    }

    /// A pull that fails before it replaces a file (here: no root certificates) leaves a
    /// good, verified install as it was.
    #[test]
    fn a_pull_that_fails_early_keeps_a_verified_install() {
        let dir = tempfile::tempdir().unwrap();
        for f in &ALL_FILES {
            fs::write(dir.path().join(f.local), f.local).unwrap();
        }
        crate::write_marker(dir.path()).unwrap();
        assert_eq!(
            crate::install_state(dir.path()),
            crate::InstallState::Verified
        );
        let url = |f: &HubFile| format!("https://127.0.0.1:9/{}", f.local);
        let mut out = Vec::new();
        let err = download_from(
            dir.path(),
            &ALL_FILES,
            &url,
            PullTimeouts::default(),
            &rustls_native_certs::CertificateResult::default,
            &mut out,
        )
        .unwrap_err();
        assert!(matches!(err, PullError::NoCertificates(_)), "{err}");
        assert_eq!(
            crate::install_state(dir.path()),
            crate::InstallState::Verified
        );
    }

    #[test]
    fn range_start_reads_the_first_byte() {
        assert_eq!(range_start("bytes 32-63/64"), Some(32));
        assert_eq!(range_start("bytes */64"), None);
        assert_eq!(range_start(""), None);
    }
}
