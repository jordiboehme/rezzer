// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Base64 bodies (RFC 2045 section 6.8).
//!
//! RFC 2045 says a decoder ignores every character outside the base64 alphabet (line
//! breaks above all) and stops at the pad character `=`. The `base64` crate is strict: it
//! rejects any such character. So a first walk measures the body (the alphabet characters
//! before the first `=`), the length is checked against the part cap, and only then are the
//! alphabet characters copied out and decoded with the pinned `base64` crate, configured to
//! take the result without padding.
//!
//! Marked as malformed, with the bytes still decoded by the RFC rule: a character that is
//! neither in the alphabet nor white space; an alphabet character after the pad; a single
//! character left over at the end (it cannot hold a byte and is dropped).

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

/// The standard alphabet; the input is already free of padding and of everything else.
const ENGINE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

fn in_alphabet(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/'
}

/// What the first walk found.
pub(crate) struct Measure {
    /// Alphabet characters before the first `=`.
    symbols: u64,
    /// The decoded length.
    pub(crate) len: u64,
    pub(crate) malformed: bool,
}

/// Measures `input` without decoding it.
pub(crate) fn measure(input: &[u8]) -> Measure {
    crate::work::add(input.len() as u64);
    let mut symbols = 0u64;
    let mut padded = false;
    let mut malformed = false;
    for &byte in input {
        if in_alphabet(byte) {
            if padded {
                malformed = true;
            } else {
                symbols += 1;
            }
        } else if byte == b'=' {
            padded = true;
        } else if !matches!(byte, b'\r' | b'\n' | b' ' | b'\t') {
            malformed = true;
        }
    }
    if symbols % 4 == 1 {
        malformed = true;
    }
    let len = symbols / 4 * 3
        + match symbols % 4 {
            2 => 1,
            3 => 2,
            _ => 0,
        };
    Measure {
        symbols,
        len,
        malformed,
    }
}

/// Decodes `input` with the counts of [`measure`]. `None` only if the `base64` crate
/// refuses the cleaned input, which the cleaning should make impossible.
pub(crate) fn decode(input: &[u8], measured: &Measure) -> Option<Vec<u8>> {
    // A lone last character holds no whole byte; it is left out.
    let lone = u64::from(measured.symbols % 4 == 1);
    let usable = usize::try_from(measured.symbols - lone).ok()?;
    let mut clean = Vec::with_capacity(usable);
    for &byte in input {
        if clean.len() == usable || byte == b'=' {
            break;
        }
        if in_alphabet(byte) {
            clean.push(byte);
        }
    }
    let mut out = Vec::with_capacity(usize::try_from(measured.len).ok()?);
    ENGINE.decode_vec(&clean, &mut out).ok()?;
    (out.len() as u64 == measured.len).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::{decode, measure};

    fn b64(input: &[u8]) -> (Option<Vec<u8>>, u64, bool) {
        let measured = measure(input);
        (decode(input, &measured), measured.len, measured.malformed)
    }

    #[test]
    fn plain_and_folded_bodies_decode() {
        assert_eq!(b64(b"aGVsbG8="), (Some(b"hello".to_vec()), 5, false));
        assert_eq!(
            b64(b"aGVs\r\nbG8=\r\n"),
            (Some(b"hello".to_vec()), 5, false)
        );
        assert_eq!(b64(b"aGVsbG8"), (Some(b"hello".to_vec()), 5, false));
        assert_eq!(b64(b""), (Some(Vec::new()), 0, false));
    }

    #[test]
    fn characters_outside_the_alphabet_are_ignored_and_marked() {
        assert_eq!(b64(b"aGVs*bG8="), (Some(b"hello".to_vec()), 5, true));
    }

    #[test]
    fn data_after_the_pad_is_dropped_and_marked() {
        assert_eq!(b64(b"aGk=aGk="), (Some(b"hi".to_vec()), 2, true));
    }

    #[test]
    fn a_lone_last_character_is_dropped_and_marked() {
        assert_eq!(b64(b"aGVsbG8hY"), (Some(b"hello!".to_vec()), 6, true));
    }
}
