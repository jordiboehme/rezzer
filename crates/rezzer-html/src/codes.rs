// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The barcode scan of one picture the page carries (spec 12.2): a PNG or JPEG is decoded to
//! 8-bit gray and read with the `barcodes` crate; any other kind is not scanned.
//!
//! - The width and height come from the picture's own header and are checked against
//!   [`barcodes::Limits::max_pixels`] before the decoder reads any pixel data or a pixel
//!   buffer is allocated: a picture over it is not decoded
//! - The decode never reads more pixels than the header gives. Data cut short, a header that
//!   does not parse and a JPEG without its end marker are damaged; extra data past what the
//!   header gives is left unread, as the PNG decoder (like libpng) and browsers do
//! - A transparent pixel is read on white, as a browser shows it on a white page
//! - The work is counted in steps of [`BYTES_PER_STEP`] bytes of input and of samples
//!   converted; the decoder's own calls count in [`barcodes::work_steps`]
//!
//! The function is self-contained, so a later shared picture crate can take it over.

use std::io::Cursor;

use rezzer_model::Barcode;

/// How many bytes count as one step of work for decoding and converting, as in the assets.
const BYTES_PER_STEP: u64 = 64;

/// Why a picture was not scanned for codes, or not to the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanStop {
    /// A kind of picture that is not scanned (`GIF`, `SVG`): its name.
    NotScanned(&'static str),
    /// The header gives more pixels than the scan may take.
    TooLarge { pixels: u64, max: u64 },
    /// The picture does not decode: its data is damaged or cut short.
    Damaged,
    /// The decoder's own memory limit stopped it.
    DecoderLimit,
    /// The scan reached its time limit; the codes found until then are kept.
    Time,
    /// The decoder or the barcode reader stopped with an internal error.
    Internal,
    /// The read stopped (`time` or `cancelled`) before this picture was scanned.
    Stopped(&'static str),
}

/// What the scan of one picture gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scanned {
    pub codes: Vec<Barcode>,
    /// The `barcodes` crate gives no sign that a picture looks like a code it could not read,
    /// so this stays false; it is here so the asset takes what the scan reports.
    pub code_unread: bool,
    pub stop: Option<ScanStop>,
}

impl Scanned {
    fn stopped(stop: ScanStop) -> Scanned {
        Scanned {
            stop: Some(stop),
            ..Scanned::default()
        }
    }
}

/// The name of a picture kind that is not scanned for codes; `None` for PNG and JPEG.
pub(crate) fn kind_not_scanned(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" | "image/jpeg" => return None,
        "image/gif" => "GIF",
        "image/webp" => "WebP",
        "image/avif" => "AVIF",
        "image/jxl" => "JPEG XL",
        "image/bmp" => "BMP",
        "image/x-icon" => "ICO",
        "image/svg+xml" => "SVG",
        _ => "other",
    })
}

/// Scans the picture `bytes` of type `mime` (as typed from the bytes) for codes within
/// `limits`. Never panics: a panic of a decoder is an internal stop.
pub fn scan(bytes: &[u8], mime: &str, limits: &barcodes::Limits) -> Scanned {
    if let Some(kind) = kind_not_scanned(mime) {
        return Scanned::stopped(ScanStop::NotScanned(kind));
    }
    let decoded = rezzer_limits::contain(|| match mime {
        "image/png" => png_gray(bytes, limits.max_pixels),
        _ => jpeg_gray(bytes, limits.max_pixels),
    });
    let (gray, width, height) = match decoded {
        Ok(Ok(g)) => g,
        Ok(Err(stop)) => return Scanned::stopped(stop),
        Err(_) => return Scanned::stopped(ScanStop::Internal),
    };
    let picture = barcodes::Picture {
        pixels: barcodes::Pixels::Gray(&gray),
        width,
        height,
    };
    let (found, stop) = match barcodes::decode(&picture, limits) {
        Ok(s) => (s.codes, None),
        Err(barcodes::Stop::Time(s)) => (s.codes, Some(ScanStop::Time)),
        Err(barcodes::Stop::TooLarge { pixels, max }) => {
            return Scanned::stopped(ScanStop::TooLarge { pixels, max });
        }
        Err(barcodes::Stop::BadSize | barcodes::Stop::Internal) => {
            return Scanned::stopped(ScanStop::Internal);
        }
    };
    Scanned {
        codes: found.iter().map(barcode).collect(),
        code_unread: false,
        stop,
    }
}

/// The model's code for `c`: its payload as text, else as base64, else only its size.
fn barcode(c: &barcodes::Code) -> Barcode {
    let (text, base64) = match &c.payload {
        barcodes::Payload::Text(t) => (Some(t.clone()), None),
        barcodes::Payload::Bytes(b) => (None, Some(base64(b))),
        barcodes::Payload::TooLarge(_) => (None, None),
    };
    Barcode {
        symbology: c.symbology.name().to_string(),
        text,
        base64,
        bytes: c.bytes as u64,
        // The box is in points of a page; a picture of a web page has no page, and each
        // place of the picture says where it is.
        bounds: None,
        place: None,
    }
}

/// `bytes` in standard base64 with padding. A payload is at most
/// [`barcodes::Limits::max_payload`] bytes, so this small writer keeps the crate's short list
/// of dependencies.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * k) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The stop for a picture of `w` by `h` pixels when it has no pixel or more than `max`.
fn check_size(w: u64, h: u64, max: u64) -> Result<(), ScanStop> {
    if w == 0 || h == 0 {
        return Err(ScanStop::Damaged);
    }
    let pixels = w.saturating_mul(h);
    if pixels > max {
        return Err(ScanStop::TooLarge { pixels, max });
    }
    Ok(())
}

/// The gray level on white of one pixel of 8-bit samples: gray, gray and alpha, RGB or RGBA.
fn gray_of(px: &[u8]) -> u8 {
    let (g, a) = match *px {
        [g] => (u32::from(g), 255),
        [g, a] => (u32::from(g), u32::from(a)),
        [r, g, b] => (luma(r, g, b), 255),
        [r, g, b, a] => (luma(r, g, b), u32::from(a)),
        _ => (255, 255),
    };
    // Over white: g * a + 255 * (255 - a), rounded.
    ((g * a + 255 * (255 - a) + 127) / 255) as u8
}

/// The ITU-R BT.601 luma of an RGB pixel (weights in 256ths).
fn luma(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29 + 128) >> 8
}

/// Writes the gray levels of the 8-bit samples `row` (`channels` a pixel) to `out`.
fn row_to_gray(row: &[u8], channels: usize, out: &mut [u8]) {
    for (o, px) in out.iter_mut().zip(row.chunks_exact(channels)) {
        *o = gray_of(px);
    }
}

/// A PNG decoded to gray: its first frame, row by row into a buffer of one byte a pixel (an
/// interlaced picture pass by pass), so no buffer of the decoder's samples is held whole.
fn png_gray(bytes: &[u8], max: u64) -> Result<(Vec<u8>, u32, u32), ScanStop> {
    let (w, h) = crate::assets::pixel_size(bytes, "image/png").ok_or(ScanStop::Damaged)?;
    check_size(w, h, max)?;
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(png_stop)?;
    let (width, height) = reader.info().size();
    if (u64::from(width), u64::from(height)) != (w, h) {
        return Err(ScanStop::Damaged);
    }
    let channels = match reader.output_color_type() {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => 1,
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => 2,
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return Err(ScanStop::Damaged),
    };
    crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
    let stride = width as usize;
    let mut gray = vec![255u8; stride * height as usize];
    let mut line = Vec::new();
    let mut y = 0usize;
    while let Some(row) = reader.next_interlaced_row().map_err(png_stop)? {
        let samples = row.data();
        crate::work::add(samples.len() as u64 / BYTES_PER_STEP + 1);
        match row.interlace() {
            png::InterlaceInfo::Null(_) => {
                let Some(out) = gray.get_mut(y * stride..(y + 1) * stride) else {
                    return Err(ScanStop::Damaged);
                };
                row_to_gray(samples, channels, out);
                y += 1;
            }
            png::InterlaceInfo::Adam7(info) => {
                line.clear();
                line.resize(samples.len() / channels, 255);
                row_to_gray(samples, channels, &mut line);
                png::expand_interlaced_row(&mut gray, stride, &line, info, 8);
            }
        }
    }
    Ok((gray, width, height))
}

fn png_stop(e: png::DecodingError) -> ScanStop {
    match e {
        png::DecodingError::LimitsExceeded => ScanStop::DecoderLimit,
        _ => ScanStop::Damaged,
    }
}

/// A JPEG decoded to gray: the luma of a YCbCr or gray picture as it is, other color spaces
/// (CMYK, YCCK) through RGB.
fn jpeg_gray(bytes: &[u8], max: u64) -> Result<(Vec<u8>, u32, u32), ScanStop> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    // The decoder's own size cap (16,384 a side by default) is lifted to what a JPEG can
    // hold: `max` is the one bound.
    let options = DecoderOptions::default()
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX));
    let mut head = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    head.decode_headers().map_err(|_| ScanStop::Damaged)?;
    let (w, h) = head.dimensions().ok_or(ScanStop::Damaged)?;
    check_size(w as u64, h as u64, max)?;
    // A decoder that is not strict fills data cut short with gray and says nothing: the end
    // marker after the scan data is the evidence that the data is whole.
    if !ends_whole(bytes) {
        return Err(ScanStop::Damaged);
    }
    let input = head.input_colorspace().ok_or(ScanStop::Damaged)?;
    let (out, channels) = match input {
        ColorSpace::YCbCr | ColorSpace::Luma => (ColorSpace::Luma, 1),
        _ => (ColorSpace::RGB, 3),
    };
    let mut decoder =
        JpegDecoder::new_with_options(ZCursor::new(bytes), options.jpeg_set_out_colorspace(out));
    crate::work::add(bytes.len() as u64 / BYTES_PER_STEP);
    let pixels = decoder.decode().map_err(|_| ScanStop::Damaged)?;
    let (width, height) = decoder.dimensions().ok_or(ScanStop::Damaged)?;
    if (width, height) != (w, h) || pixels.len() != w * h * channels {
        return Err(ScanStop::Damaged);
    }
    crate::work::add(pixels.len() as u64 / BYTES_PER_STEP);
    let gray = if channels == 1 {
        pixels
    } else {
        let mut g = vec![255u8; w * h];
        row_to_gray(&pixels, channels, &mut g);
        g
    };
    Ok((gray, w as u32, h as u32))
}

/// True when an end of image marker (`FF D9`) follows the first start of scan. The segments
/// before it are walked by their lengths, so an embedded thumbnail (a whole JPEG inside an
/// `APP1` segment) is never taken for the picture's own scan. Inside entropy data every `FF`
/// byte is followed by `00` and the markers are restarts (`FF D0` to `FF D7`), so an `FF D9`
/// there is the end of the image.
fn ends_whole(b: &[u8]) -> bool {
    let mut at = 2usize;
    let sos = loop {
        crate::work::add(1);
        if b.get(at) != Some(&0xff) {
            return false;
        }
        // Fill bytes before a marker.
        while b.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let Some(&m) = b.get(at + 1) else {
            return false;
        };
        if m == 0xda {
            break at;
        }
        // Markers without a length: TEM and the restarts.
        if m == 0x01 || (0xd0..=0xd7).contains(&m) {
            at += 2;
            continue;
        }
        let Some(len) = b.get(at + 2..at + 4) else {
            return false;
        };
        at += 2 + usize::from(u16::from_be_bytes([len[0], len[1]]));
    };
    crate::work::add((b.len() - sos) as u64 / BYTES_PER_STEP);
    b[sos..].windows(2).any(|w| w == [0xff, 0xd9])
}
