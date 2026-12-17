// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A ZIP quine: an archive `r.zip` whose one member `r.zip` unpacks to the archive itself, built
//! here (no fixture). It follows Russ Cox's LZ77 construction: the deflate stream is a program
//! of 7-byte ops, a literal op (empty fixed Huffman blocks and a stored block header) and a
//! repeat op (fixed Huffman blocks whose bits add up to exactly 56). The CRC-32 is a fixed point
//! of the archive, found by solving the affine map over GF(2).

/// Length codes: (symbol, base, extra bits).
const LEN: [(u32, u32, u32); 29] = [
    (257, 3, 0),
    (258, 4, 0),
    (259, 5, 0),
    (260, 6, 0),
    (261, 7, 0),
    (262, 8, 0),
    (263, 9, 0),
    (264, 10, 0),
    (265, 11, 1),
    (266, 13, 1),
    (267, 15, 1),
    (268, 17, 1),
    (269, 19, 2),
    (270, 23, 2),
    (271, 27, 2),
    (272, 31, 2),
    (273, 35, 3),
    (274, 43, 3),
    (275, 51, 3),
    (276, 59, 3),
    (277, 67, 4),
    (278, 83, 4),
    (279, 99, 4),
    (280, 115, 4),
    (281, 131, 5),
    (282, 163, 5),
    (283, 195, 5),
    (284, 227, 5),
    (285, 258, 0),
];

/// Distance codes: (code, base, extra bits).
const DIST: [(u32, u32, u32); 22] = [
    (0, 1, 0),
    (1, 2, 0),
    (2, 3, 0),
    (3, 4, 0),
    (4, 5, 1),
    (5, 7, 1),
    (6, 9, 2),
    (7, 13, 2),
    (8, 17, 3),
    (9, 25, 3),
    (10, 33, 4),
    (11, 49, 4),
    (12, 65, 5),
    (13, 97, 5),
    (14, 129, 6),
    (15, 193, 6),
    (16, 257, 7),
    (17, 385, 7),
    (18, 513, 8),
    (19, 769, 8),
    (20, 1025, 9),
    (21, 1537, 9),
];

/// The op width in bytes and the extra field lengths of the local and central header: the
/// first fit of the search (op widths 5 to 7, padding 0 or 4 to 399 bytes).
const W: u32 = 7;
const PAD_P: usize = 0;
const PAD_S: usize = 123;
const NAME: &[u8] = b"r.zip";

fn lencode(l: u32) -> (u32, u32, u32) {
    if l == 258 {
        return (285, 258, 0);
    }
    let mut best = (0, 0, 0);
    for &(c, b, e) in &LEN {
        if c != 285 && b <= l && l < b + (1 << e) {
            best = (c, b, e);
        }
    }
    best
}

fn distcode(d: u32) -> (u32, u32, u32) {
    *DIST
        .iter()
        .find(|&&(_, b, e)| b <= d && d < b + (1 << e))
        .unwrap()
}

fn litbits(sym: u32) -> u32 {
    if (256..=279).contains(&sym) { 7 } else { 8 }
}

#[derive(Default)]
struct Bits(Vec<u8>);

impl Bits {
    /// `n` bits of `v`, least significant first.
    fn put(&mut self, v: u32, n: u32) {
        for i in 0..n {
            self.0.push(((v >> i) & 1) as u8);
        }
    }
    /// A Huffman code of `n` bits, most significant first.
    fn huff(&mut self, code: u32, n: u32) {
        for i in (0..n).rev() {
            self.0.push(((code >> i) & 1) as u8);
        }
    }
    /// A fixed Huffman literal or length symbol.
    fn sym(&mut self, sym: u32) {
        match sym {
            0..=143 => self.huff(0x30 + sym, 8),
            144..=255 => self.huff(0x190 + sym - 144, 9),
            256..=279 => self.huff(sym - 256, 7),
            _ => self.huff(0xC0 + sym - 280, 8),
        }
    }
    fn bytes(&self) -> Vec<u8> {
        assert!(self.0.len().is_multiple_of(8));
        self.0
            .chunks(8)
            .map(|c| c.iter().enumerate().fold(0u8, |v, (j, b)| v | (b << j)))
            .collect()
    }
}

fn piecebits(l: u32, d: u32) -> u32 {
    let (c, _, e) = lencode(l);
    let (_, _, de) = distcode(d);
    litbits(c) + e + 5 + de
}

/// (bits, lowest length, highest length) of each length symbol.
fn classes() -> Vec<(u32, u32, u32)> {
    LEN.iter()
        .map(|&(c, base, e)| {
            let hi = match c {
                285 => 258,
                284 => 257,
                _ => base + (1 << e) - 1,
            };
            (litbits(c) + e, base, hi)
        })
        .collect()
}

/// A repeat of `l` bytes at distance `d` in exactly `w` bytes: the empty blocks before it and
/// the lengths of its pieces.
fn find_rep(l: u32, d: u32, w: u32) -> Option<(u32, Vec<u32>)> {
    let cl = classes();
    let (_, _, de) = distcode(d);
    let dbits = 5 + de;
    for e in 0..4u32 {
        for k in 1..=4usize {
            let want = 8 * w as i64 - 10 * (1 + e as i64) - (k as u32 * dbits) as i64;
            let mut combo = vec![0usize; k];
            loop {
                let bits: i64 = combo.iter().map(|&i| cl[i].0 as i64).sum();
                let lo: u32 = combo.iter().map(|&i| cl[i].1).sum();
                let hi: u32 = combo.iter().map(|&i| cl[i].2).sum();
                if bits == want && lo <= l && l <= hi {
                    let mut parts: Vec<u32> = combo.iter().map(|&i| cl[i].1).collect();
                    let mut rem = l - lo;
                    for (j, &i) in combo.iter().enumerate() {
                        let add = rem.min(cl[i].2 - cl[i].1);
                        parts[j] += add;
                        rem -= add;
                    }
                    assert!(
                        parts
                            .iter()
                            .zip(&combo)
                            .all(|(&x, &i)| piecebits(x, d) == cl[i].0 + dbits)
                    );
                    return Some((e, parts));
                }
                // The next combination with repetition, in lexicographic order.
                let Some(pos) = (0..k).rev().find(|&p| combo[p] < cl.len() - 1) else {
                    break;
                };
                let next = combo[pos] + 1;
                for c in &mut combo[pos..] {
                    *c = next;
                }
            }
        }
    }
    None
}

fn empty_blocks(bits: &mut Bits, n: u32) {
    for _ in 0..n {
        bits.put(0, 1);
        bits.put(1, 2);
        bits.sym(256);
    }
}

fn enc_rep(l: u32, d: u32, w: u32, last: bool) -> Vec<u8> {
    let (e, parts) = find_rep(l, d, w).expect("a repeat op fits");
    let mut bits = Bits::default();
    empty_blocks(&mut bits, e);
    bits.put(u32::from(last), 1);
    bits.put(1, 2);
    for x in parts {
        let (c, b, ex) = lencode(x);
        bits.sym(c);
        bits.put(x - b, ex);
        let (dc, db, de) = distcode(d);
        bits.huff(dc, 5);
        bits.put(d - db, de);
    }
    bits.sym(256);
    let r = bits.bytes();
    assert_eq!(r.len() as u32, w);
    r
}

fn enc_lit(n: u32, w: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    empty_blocks(&mut bits, w - 5);
    bits.put(0, 1);
    bits.put(0, 2);
    while !bits.0.len().is_multiple_of(8) {
        bits.0.push(0);
    }
    let mut r = bits.bytes();
    r.extend_from_slice(&(n as u16).to_le_bytes());
    r.extend_from_slice(&((n as u16) ^ 0xffff).to_le_bytes());
    assert_eq!(r.len() as u32, w);
    r
}

fn extra_of(n: usize) -> Vec<u8> {
    if n == 0 {
        return Vec::new();
    }
    let mut e = vec![0xfe, 0xca];
    e.extend_from_slice(&((n - 4) as u16).to_le_bytes());
    e.resize(n, 0);
    e
}

fn le16(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&(x as u16).to_le_bytes());
}

fn le32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn build(crc: u32) -> Vec<u8> {
    let w = W as usize;
    let plen = 30 + NAME.len() + PAD_P;
    let slen = 46 + NAME.len() + PAD_S + 22;
    assert!(plen.is_multiple_of(w) && slen.is_multiple_of(w));
    let (p, s) = (plen / w, slen / w);
    let csize = ((p + s + 30) * w) as u32;
    let usize_ = (plen + csize as usize + slen) as u32;
    let mut local = Vec::new();
    le32(&mut local, 0x0403_4b50);
    for x in [20, 0, 8, 0, 0x21] {
        le16(&mut local, x);
    }
    for x in [crc, csize, usize_] {
        le32(&mut local, x);
    }
    le16(&mut local, NAME.len() as u32);
    le16(&mut local, PAD_P as u32);
    local.extend_from_slice(NAME);
    local.extend(extra_of(PAD_P));
    let mut tail = Vec::new();
    le32(&mut tail, 0x0201_4b50);
    for x in [20, 20, 0, 8, 0, 0x21] {
        le16(&mut tail, x);
    }
    for x in [crc, csize, usize_] {
        le32(&mut tail, x);
    }
    for x in [NAME.len() as u32, PAD_S as u32, 0, 0, 0] {
        le16(&mut tail, x);
    }
    le32(&mut tail, 0);
    le32(&mut tail, 0);
    tail.extend_from_slice(NAME);
    tail.extend(extra_of(PAD_S));
    le32(&mut tail, 0x0605_4b50);
    for x in [0, 0, 1, 1] {
        le16(&mut tail, x);
    }
    le32(&mut tail, (46 + NAME.len() + PAD_S) as u32);
    le32(&mut tail, (plen as u32) + csize);
    le16(&mut tail, 0);
    assert_eq!((local.len(), tail.len()), (plen, slen));
    let unit = |n: usize| (n * w) as u32;
    let lit = |n: usize| enc_lit(unit(n), W);
    let rep = |n: usize, last: bool| enc_rep(unit(n), unit(n), W, last);
    let mut prog: Vec<Vec<u8>> = vec![lit(p + 1)];
    prog.extend(local.chunks(w).map(<[u8]>::to_vec));
    prog.extend([
        lit(p + 1),
        rep(p + 1, false),
        lit(1),
        rep(p + 1, false),
        lit(1),
        lit(1),
        lit(4),
        rep(p + 1, false),
        lit(1),
        lit(1),
        lit(4),
        rep(4, false),
        lit(4),
        rep(4, false),
        lit(4),
        rep(4, false),
        lit(4),
        rep(4, false),
        lit(4),
        rep(4, false),
        lit(0),
        lit(0),
        lit(s + 1),
        rep(4, false),
        lit(0),
        lit(0),
        lit(s + 1),
        rep(s + 1, true),
    ]);
    prog.extend(tail.chunks(w).map(<[u8]>::to_vec));
    prog.push(rep(s + 1, true));
    let data: Vec<u8> = prog.concat();
    assert_eq!(data.len() as u32, csize);
    [local, data, tail].concat()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// The quine `r.zip`.
pub fn quine() -> Vec<u8> {
    // crc(build(x)) is affine in x over GF(2): find x with crc(build(x)) == x.
    let f = |x: u32| crc32(&build(x));
    let b0 = f(0);
    let cols: Vec<u32> = (0..32).map(|i| f(1 << i) ^ b0).collect();
    // Row `bit`: the coefficients of (A ^ I) and the right side bit of b0.
    let mut rows: Vec<(u32, u32)> = (0..32)
        .map(|bit| {
            let r = (0..32).fold(0u32, |r, i| {
                let a = (cols[i] >> bit) & 1;
                let id = u32::from(i == bit);
                if a ^ id == 1 { r | (1 << i) } else { r }
            });
            (r, (b0 >> bit) & 1)
        })
        .collect();
    let mut where_ = [usize::MAX; 32];
    let mut row = 0;
    for (col, slot) in where_.iter_mut().enumerate() {
        let Some(sel) = (row..32).find(|&r| (rows[r].0 >> col) & 1 == 1) else {
            continue;
        };
        rows.swap(row, sel);
        for r in 0..32 {
            if r != row && (rows[r].0 >> col) & 1 == 1 {
                rows[r].0 ^= rows[row].0;
                rows[r].1 ^= rows[row].1;
            }
        }
        *slot = row;
        row += 1;
    }
    let x = where_.iter().enumerate().fold(0u32, |x, (col, &r)| {
        if r != usize::MAX && rows[r].1 == 1 {
            x | (1 << col)
        } else {
            x
        }
    });
    let data = build(x);
    assert_eq!(crc32(&data), x);
    data
}
