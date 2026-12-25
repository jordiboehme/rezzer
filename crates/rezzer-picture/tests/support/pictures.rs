// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures built in the tests, with codes in them: of this crate and, by path, of the crates
//! that read pictures through it.
#![allow(dead_code)] // each of them uses its own part

use barcodes::Symbology;
use barcodes::encode::{self, Options};

pub const URL: &str = "https://example.org/q/7Kd2";

/// The gray pixels of a QR code holding `text`, `px` pixels a module, 4 modules of quiet zone.
pub fn qr_gray(text: &str, px: u32) -> (Vec<u8>, u32, u32) {
    encode::text(Symbology::QrCode, text, &Options::default())
        .expect("encode")
        .gray(px, 4, 0)
}

/// A PNG of the given color type and samples.
pub fn png_of(color: png::ColorType, data: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    let mut writer = e.write_header().expect("header");
    writer.write_image_data(data).expect("data");
    writer.finish().expect("finish");
    out
}

/// A gray PNG of a QR code holding `text`.
pub fn qr_png(text: &str) -> Vec<u8> {
    let (gray, w, h) = qr_gray(text, 4);
    png_of(png::ColorType::Grayscale, &gray, w, h)
}

/// Writes bits most significant first, with the byte stuffing of JPEG entropy data.
#[derive(Default)]
pub struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    pub fn put(&mut self, code: u32, len: u32) {
        for i in (0..len).rev() {
            self.acc = (self.acc << 1) | ((code >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                let b = self.acc as u8;
                self.out.push(b);
                if b == 0xff {
                    self.out.push(0);
                }
                self.acc = 0;
                self.n = 0;
            }
        }
    }

    pub fn flush(&mut self) {
        while self.n != 0 {
            self.put(1, 1);
        }
    }
}

/// A baseline gray JPEG of `gray` (`w` and `h` multiples of 8, each 8 by 8 block flat): every
/// block is its DC value and an end of block, with the standard DC table and a one-code AC
/// table. Exact, so the code in it reads as written.
pub fn jpeg_gray(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    jpeg_gray_eob(gray, w, h, false)
}

/// `jpeg_gray`, and with `long_eob` an AC table whose one-bit code `0` is a coefficient
/// (run 0, size 1) and whose end of block is `10`, as real tables are: data that runs out
/// then reads as coefficients and not as ends of blocks.
pub fn jpeg_gray_eob(gray: &[u8], w: u32, h: u32, long_eob: bool) -> Vec<u8> {
    assert!(w.is_multiple_of(8) && h.is_multiple_of(8));
    let mut v = vec![0xff, 0xd8];
    // Quantization: 8 for DC (a flat block's DC is 8 times its level), 1 for the rest.
    v.extend([0xff, 0xdb, 0, 67, 0, 8]);
    v.extend([1u8; 63]);
    // Frame: 8 bits, height, width, one component, no subsampling, table 0.
    v.extend([0xff, 0xc0, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    // The standard luminance DC table.
    let dc_bits = [0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend(dc_bits);
    v.extend(0u8..12);
    if long_eob {
        v.extend([0xff, 0xc4, 0, 21, 0x10, 1, 1]);
        v.extend([0u8; 14]);
        v.extend([0x01, 0x00]);
    } else {
        // An AC table with one code: end of block, `0`.
        v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
        v.extend([0u8; 15]);
        v.push(0x00);
    }
    // Scan: one component, tables 0 and 0, full spectrum.
    v.extend([0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 63, 0]);
    // The codes of the standard DC table by category.
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    let mut bits = Bits::default();
    let mut prev = 0i32;
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            let level = i32::from(gray[(by * 8 * w + bx * 8) as usize]) - 128;
            let diff = level - prev;
            prev = level;
            let cat = 32 - diff.unsigned_abs().leading_zeros();
            let (code, len) = dc[cat as usize];
            bits.put(code, len);
            if cat > 0 {
                let value = if diff >= 0 {
                    diff as u32
                } else {
                    (diff + (1 << cat) - 1) as u32
                };
                bits.put(value, cat);
            }
            if long_eob {
                bits.put(0b10, 2);
            } else {
                bits.put(0, 1);
            }
        }
    }
    bits.flush();
    v.extend(bits.out);
    v.extend([0xff, 0xd9]);
    v
}

/// A JPEG of a QR code holding `text`, 8 pixels a module so each block is flat.
pub fn qr_jpeg(text: &str) -> Vec<u8> {
    let (gray, w, h) = qr_gray(text, 8);
    jpeg_gray(&gray, w, h)
}

/// A GIF of `w` by `h` with a global colour table of two entries and one frame.
pub fn gif(w: u16, h: u16, shade: u8) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0x80, 0, 0]);
    v.extend([shade, 0, 0, 255, 255, 255]);
    v.push(0x2c);
    v.extend([0, 0, 0, 0]);
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([0, 2, 2, 0x4c, 0x01, 0, 0x3b]);
    v
}

/// A PNG header of `w` by `h` (RGBA, 8 bits) with a correct CRC and no image data.
pub fn png_header_only(w: u32, h: u32) -> Vec<u8> {
    let mut chunk = b"IHDR".to_vec();
    chunk.extend(w.to_be_bytes());
    chunk.extend(h.to_be_bytes());
    chunk.extend([8, 6, 0, 0, 0]);
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(&chunk);
    v.extend(crc32(&chunk).to_be_bytes());
    v
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A PNG of the IHDR fields and the filtered rows `raw` (each row a filter byte and its
/// samples), its data in stored deflate blocks: written by hand, so interlaced pictures can
/// be made too.
pub fn png_raw(w: u32, h: u32, depth: u8, color: u8, interlace: u8, raw: &[u8]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
        out.extend((body.len() as u32).to_be_bytes());
        let mut c = name.to_vec();
        c.extend(body);
        out.extend(&c);
        out.extend(crc32(&c).to_be_bytes());
    }
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color, 0, 0, interlace]);
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut v, b"IHDR", &ihdr);
    chunk(&mut v, b"IDAT", &z);
    chunk(&mut v, b"IEND", &[]);
    v
}

/// The Adam7 passes of an 8-bit gray picture, each row with filter 0.
pub fn adam7_rows(gray: &[u8], w: u32, h: u32) -> Vec<u8> {
    let passes = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let mut out = Vec::new();
    for (x0, y0, dx, dy) in passes {
        if x0 >= w || y0 >= h {
            continue;
        }
        for y in (y0..h).step_by(dy as usize) {
            out.push(0);
            for x in (x0..w).step_by(dx as usize) {
                out.push(gray[(y * w + x) as usize]);
            }
        }
    }
    out
}

/// A JPEG of flat 8 by 8 blocks of one level per component and block, baseline (DC and end
/// of block each), all components interleaved without subsampling, with an Adobe marker of
/// `transform` when given (0: CMYK, 2: YCCK).
pub fn jpeg_planes(planes: &[&[u8]], w: u32, h: u32, adobe: Option<u8>) -> Vec<u8> {
    assert!(w.is_multiple_of(8) && h.is_multiple_of(8));
    let n = planes.len() as u8;
    let mut v = vec![0xff, 0xd8];
    if let Some(t) = adobe {
        v.extend([0xff, 0xee, 0, 14]);
        v.extend(b"Adobe");
        v.extend([0, 100, 0, 0, 0, 0, t]);
    }
    v.extend([0xff, 0xdb, 0, 67, 0, 8]);
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0]);
    v.extend((8 + 3 * u16::from(n)).to_be_bytes());
    v.push(8);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x11, 0]);
    }
    let dc_bits = [0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend(dc_bits);
    v.extend(0u8..12);
    v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    v.extend([0u8; 15]);
    v.push(0x00);
    v.extend([0xff, 0xda]);
    v.extend((6 + 2 * u16::from(n)).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x00]);
    }
    v.extend([0, 63, 0]);
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    let mut bits = Bits::default();
    let mut prev = vec![0i32; planes.len()];
    for by in 0..h / 8 {
        for bx in 0..w / 8 {
            for (c, plane) in planes.iter().enumerate() {
                let level = i32::from(plane[(by * 8 * w + bx * 8) as usize]) - 128;
                let diff = level - prev[c];
                prev[c] = level;
                let cat = 32 - diff.unsigned_abs().leading_zeros();
                let (code, len) = dc[cat as usize];
                bits.put(code, len);
                if cat > 0 {
                    let value = if diff >= 0 {
                        diff as u32
                    } else {
                        (diff + (1 << cat) - 1) as u32
                    };
                    bits.put(value, cat);
                }
                bits.put(0, 1);
            }
        }
    }
    bits.flush();
    v.extend(bits.out);
    v.extend([0xff, 0xd9]);
    v
}

/// A progressive gray JPEG of `w` by `h` with one DC scan whose only code, category 0, is
/// one bit: `data` entropy bytes (the full picture needs one bit a block), then an end
/// marker. The smallest data a whole picture can have.
pub fn jpeg_dc_floor(w: u32, h: u32, data: usize) -> Vec<u8> {
    jpeg_dc_data(w, h, &vec![0u8; data])
}

/// `jpeg_dc_floor` with `data` as the scan's bytes, as written.
pub fn jpeg_dc_data(w: u32, h: u32, data: &[u8]) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc2, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    v.extend([0xff, 0xc4, 0, 20, 0x00, 1]);
    v.extend([0u8; 15]);
    v.push(0);
    v.extend([0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 0, 0]);
    v.extend(data);
    v.extend([0xff, 0xd9]);
    v
}

/// The blocks of a gray picture of `w` by `h`.
pub fn blocks(w: u32, h: u32) -> usize {
    (w.div_ceil(8) * h.div_ceil(8)) as usize
}

/// A baseline YCbCr JPEG whose components come in separate scans, as `cjpeg -scans`
/// writes it: one scan a component, each block DC and end of block.
pub fn jpeg_separate_scans(planes: &[&[u8]], w: u32, h: u32) -> Vec<u8> {
    let n = planes.len() as u8;
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0]);
    v.extend((8 + 3 * u16::from(n)).to_be_bytes());
    v.push(8);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.push(n);
    for c in 0..n {
        v.extend([c + 1, 0x11, 0]);
    }
    v.extend([0xff, 0xc4, 0, 31, 0x00]);
    v.extend([0u8, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u8..12);
    v.extend([0xff, 0xc4, 0, 20, 0x10, 1]);
    v.extend([0u8; 15]);
    v.push(0x00);
    let dc: [(u32, u32); 12] = [
        (0b00, 2),
        (0b010, 3),
        (0b011, 3),
        (0b100, 3),
        (0b101, 3),
        (0b110, 3),
        (0b1110, 4),
        (0b11110, 5),
        (0b111110, 6),
        (0b1111110, 7),
        (0b11111110, 8),
        (0b111111110, 9),
    ];
    for (c, plane) in planes.iter().enumerate() {
        v.extend([0xff, 0xda, 0, 8, 1, c as u8 + 1, 0x00, 0, 63, 0]);
        let mut bits = Bits::default();
        let mut prev = 0i32;
        for by in 0..h / 8 {
            for bx in 0..w / 8 {
                let level = i32::from(plane[(by * 8 * w + bx * 8) as usize]) - 128;
                let diff = level - prev;
                prev = level;
                let cat = 32 - diff.unsigned_abs().leading_zeros();
                let (code, len) = dc[cat as usize];
                bits.put(code, len);
                if cat > 0 {
                    let value = if diff >= 0 {
                        diff as u32
                    } else {
                        (diff + (1 << cat) - 1) as u32
                    };
                    bits.put(value, cat);
                }
                bits.put(0, 1);
            }
        }
        bits.flush();
        v.extend(bits.out);
    }
    v.extend([0xff, 0xd9]);
    v
}

/// A baseline gray JPEG of `w` by `h` whose first scan is empty and whose second scan holds
/// `data` (`second`), or the other way round: one-bit DC and AC codes.
pub fn jpeg_two_scans(w: u32, h: u32, data: usize, second: bool) -> Vec<u8> {
    let mut v = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0, 8];
    v.extend([1u8; 63]);
    v.extend([0xff, 0xc0, 0, 11, 8]);
    v.extend((h as u16).to_be_bytes());
    v.extend((w as u16).to_be_bytes());
    v.extend([1, 1, 0x11, 0]);
    for class in [0x00, 0x10] {
        v.extend([0xff, 0xc4, 0, 20, class, 1]);
        v.extend([0u8; 15]);
        v.push(0);
    }
    let sos = [0xff, 0xda, 0, 8, 1, 1, 0x00, 0, 63, 0];
    v.extend(sos);
    if !second {
        v.extend(vec![0u8; data]);
    }
    v.extend(sos);
    if second {
        v.extend(vec![0u8; data]);
    }
    v.extend([0xff, 0xd9]);
    v
}

/// A frame of a GIF: its corner, its size and its pixels as gray (black under 128, else white).
pub type GifFrame<'a> = ((u16, u16), (u16, u16), &'a [u8]);

/// A GIF with a screen of `screen` and `frames`.
pub fn gif_of(screen: (u16, u16), frames: &[GifFrame<'_>]) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(screen.0.to_le_bytes());
    v.extend(screen.1.to_le_bytes());
    v.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    for (corner, size, gray) in frames {
        v.push(0x2c);
        for n in [corner.0, corner.1, size.0, size.1] {
            v.extend(n.to_le_bytes());
        }
        v.extend([0, 7]);
        // Codes of 8 bits only: a clear code before the table needs a ninth.
        let mut data = Vec::new();
        for run in gray.chunks(120) {
            data.push(0x80);
            data.extend(run.iter().map(|&g| u8::from(g >= 128)));
        }
        data.push(0x81);
        for block in data.chunks(255) {
            v.push(block.len() as u8);
            v.extend(block);
        }
        v.push(0);
    }
    v.push(0x3b);
    v
}

/// A BMP of run lengths of `gray` (black under 128, else white) in 8 bits, or 4 with `four`.
/// White pixels are left out: jumped over, or cut off by an early end of the line or of the
/// file. With `whole` they are written too.
pub fn bmp_runs(gray: &[u8], w: u32, h: u32, four: bool, whole: bool) -> Vec<u8> {
    let colours = if four { 16 } else { 256 };
    let mut rest = vec![0u8; 4 * colours];
    rest[..4].copy_from_slice(&[255, 255, 255, 0]);
    let start = rest.len();
    // The rows from the bottom up.
    for (up, row) in gray.chunks(w as usize).rev().enumerate() {
        for run in row.chunk_by(|a, b| (*a < 128) == (*b < 128)) {
            let dark = run[0] < 128;
            let at = (run.as_ptr() as usize) - (row.as_ptr() as usize);
            if !dark && !whole && at + run.len() == row.len() {
                break;
            }
            for part in run.chunks(255) {
                match (dark, whole) {
                    (true, _) if four => rest.extend([part.len() as u8, 0x11]),
                    (true, _) => rest.extend([part.len() as u8, 1]),
                    (false, true) => rest.extend([part.len() as u8, 0]),
                    (false, false) => rest.extend([0, 2, part.len() as u8, 0]),
                }
            }
        }
        rest.extend(if up + 1 == h as usize { [0, 1] } else { [0, 0] });
    }
    let pixels = rest.len() - start;
    let (bits, compression) = if four { (4, 2) } else { (8, 1) };
    bmp_of((w as i32, h as i32), bits, compression, &rest, pixels)
}

/// A chunk of a WebP.
pub fn webp_part(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = name.to_vec();
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

/// A WebP of `parts`.
pub fn webp_file(parts: &[Vec<u8>]) -> Vec<u8> {
    let body = parts.concat();
    let mut v = b"RIFF".to_vec();
    v.extend((body.len() as u32 + 4).to_le_bytes());
    v.extend(b"WEBP");
    v.extend(body);
    v
}

fn u24(n: u32) -> [u8; 3] {
    [n as u8, (n >> 8) as u8, (n >> 16) as u8]
}

/// The extended header of a WebP: its flags (2 is an animation, 16 is alpha) and its canvas.
pub fn webp_canvas(flags: u8, w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![flags, 0, 0, 0];
    b.extend(u24(w - 1));
    b.extend(u24(h - 1));
    webp_part(b"VP8X", &b)
}

/// The frame of an animated WebP at `corner` (even numbers) of `size` that holds `picture`.
pub fn webp_frame(corner: (u32, u32), size: (u32, u32), picture: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    for n in [corner.0 / 2, corner.1 / 2, size.0 - 1, size.1 - 1, 100] {
        b.extend(u24(n));
    }
    b.push(0);
    b.extend(picture);
    webp_part(b"ANMF", &b)
}

/// The data of a lossy WebP picture that says it is `w` by `h` and has `bytes` bytes, of which
/// only the first ten mean something.
pub fn webp_lossy_head(w: u16, h: u16, bytes: usize) -> Vec<u8> {
    let mut v = vec![0x10, 0, 0, 0x9d, 0x01, 0x2a];
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.resize(bytes, 0);
    v
}

/// A BMP with a header of 40 bytes: `size` (a negative height is top-down), bits a pixel,
/// compression, and `rest` after the header, of which the last `pixels` bytes are the pixels.
pub fn bmp_of(
    size: (i32, i32),
    bits: u16,
    compression: u32,
    rest: &[u8],
    pixels: usize,
) -> Vec<u8> {
    let mut v = b"BM".to_vec();
    let len = 54 + rest.len();
    v.extend((len as u32).to_le_bytes());
    v.extend([0; 4]);
    v.extend(((len - pixels) as u32).to_le_bytes());
    v.extend(40u32.to_le_bytes());
    v.extend(size.0.to_le_bytes());
    v.extend(size.1.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(bits.to_le_bytes());
    v.extend(compression.to_le_bytes());
    v.extend([0; 20]);
    v.extend(rest);
    v
}
