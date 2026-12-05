// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The memory check before the model loads: a clear error instead of swapping.

use pagevision::model::ALL_FILES;

use crate::VisionError;

/// The memory the model needs on top of its four files: the llama context at
/// `pagevision::model::MAX_CONTEXT_TOKENS` and the image buffers. Measured on 2026-12-05 on
/// macOS (Apple Silicon, Metal) with `peak_memory_fits_the_check` in `tests/real.rs`: a peak
/// resident memory of 4861132800 bytes for one read, which is 1304620316 bytes (about 1.2 GiB)
/// above the 3556512484 bytes of the four files. 1.5 GiB keeps a margin of about 300 MB for
/// larger pages and other builds. Run `scripts/vision-model-tests.sh` again after a model or
/// llama.cpp change and move this value with the new peak.
pub const WORK_ROOM_BYTES: u64 = 3 << 29;

/// The memory a load needs: the pinned sizes of the four model files plus [`WORK_ROOM_BYTES`].
pub fn model_need() -> u64 {
    ALL_FILES.iter().map(|f| f.size).sum::<u64>() + WORK_ROOM_BYTES
}

/// Fails when `have` is known and below `need`. An unknown amount passes: a check that cannot
/// measure must not block the model.
pub fn check_memory(have: Option<u64>, need: u64) -> Result<(), VisionError> {
    match have {
        Some(have) if have < need => Err(VisionError::Memory { need, have }),
        _ => Ok(()),
    }
}

/// The memory a load may use: `MemAvailable` on Linux, the installed memory (`hw.memsize`,
/// the total, not the free part) on macOS, `None` elsewhere.
pub fn available_memory() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        mem_available(&text)
    }
    #[cfg(target_os = "macos")]
    {
        mem_size()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// `MemAvailable` of a `/proc/meminfo` text, in bytes.
pub fn mem_available(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let mut words = line.split_whitespace();
    let value: u64 = words.next()?.parse().ok()?;
    match words.next() {
        Some("kB") => value.checked_mul(1024),
        None => Some(value),
        Some(_) => None,
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn mem_size() -> Option<u64> {
    let mut size: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: the name is a NUL-terminated C string; `size` and `len` are valid for writes
    // and `len` holds the size of `size`, as sysctlbyname expects; no new value is set.
    let rc = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut size).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == std::mem::size_of::<u64>() && size > 0).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_available_is_read_in_bytes() {
        let text = "MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    8000000 kB\n";
        assert_eq!(mem_available(text), Some(8_000_000 * 1024));
        assert_eq!(mem_available("MemTotal: 1 kB\n"), None);
        assert_eq!(mem_available("MemAvailable: x kB\n"), None);
    }

    #[test]
    fn work_room_moves_the_need_both_ways() {
        let files: u64 = ALL_FILES.iter().map(|f| f.size).sum();
        let need = model_need();
        assert_eq!(need, files + WORK_ROOM_BYTES);
        // Just enough passes; one byte less fails; without the work room the files alone
        // would pass with less.
        assert!(check_memory(Some(files + WORK_ROOM_BYTES), need).is_ok());
        assert!(check_memory(Some(files + WORK_ROOM_BYTES - 1), need).is_err());
        assert!(check_memory(Some(files), files).is_ok());
        assert!(check_memory(Some(files), need).is_err());
    }

    #[test]
    fn this_machine_reports_some_memory() {
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert!(available_memory().is_some_and(|m| m > 0));
        }
    }
}
